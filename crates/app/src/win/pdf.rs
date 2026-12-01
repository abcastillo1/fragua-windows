//! PDF rendering on Windows with the built-in WinRT `Windows.Data.Pdf` (Windows 10+): pages
//! rasterized to PNG. Read-only: no annotations or page edits (those use PDFKit on macOS).

use std::path::Path;

use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
use windows::Storage::StorageFile;
use windows::Storage::Streams::{DataReader, InMemoryRandomAccessStream};
use windows::core::{HSTRING, Interface};
use windows_future::IAsyncOperation;

/// WinRT needs an apartment on the calling thread (idempotent; MTA works for these APIs).
pub fn init_apartment() {
    use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
    // SAFETY: plain call; "already initialized" results are fine.
    let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
}

pub struct Doc {
    doc: PdfDocument,
}

impl Doc {
    pub fn open(path: &Path) -> Result<Doc, String> {
        init_apartment();
        let abs = std::path::absolute(path).map_err(|e| e.to_string())?;
        let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(abs.as_os_str())).and_then(|op| op.get()).map_err(|e| e.message().to_string())?;
        let doc = PdfDocument::LoadFromFileAsync(&file).and_then(|op| op.get()).map_err(|e| {
            let m = e.message().to_string();
            if m.is_empty() { format!("Couldn't open this PDF (password-protected or damaged?) [{:#x}]", e.code().0) } else { m }
        })?;
        Ok(Doc { doc })
    }

    pub fn page_count(&self) -> u32 {
        self.doc.PageCount().unwrap_or(0)
    }

    /// Page size in device-independent pixels (96 per inch), as (width, height).
    pub fn page_size(&self, index: u32) -> Option<(f32, f32)> {
        let s = self.doc.GetPage(index).ok()?.Size().ok()?;
        Some((s.Width, s.Height))
    }

    /// Page `index` rendered `width` px wide, as PNG bytes.
    pub fn render_png(&self, index: u32, width: u32) -> Result<Vec<u8>, String> {
        init_apartment();
        let err = |e: windows::core::Error| e.message().to_string();
        let page = self.doc.GetPage(index).map_err(err)?;
        let opts = PdfPageRenderOptions::new().map_err(err)?;
        opts.SetDestinationWidth(width.max(1)).map_err(err)?;
        let stream = InMemoryRandomAccessStream::new().map_err(err)?;
        page.RenderWithOptionsToStreamAsync(&stream, &opts).and_then(|a| a.get()).map_err(err)?;
        let size = stream.Size().map_err(err)? as u32;
        let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0).map_err(err)?).map_err(err)?;
        let load: IAsyncOperation<u32> = reader.LoadAsync(size).map_err(err)?.cast().map_err(err)?;
        let n = load.get().map_err(err)?;
        let mut buf = vec![0u8; n as usize];
        reader.ReadBytes(&mut buf).map_err(err)?;
        Ok(buf)
    }
}

// The WinRT objects are agile (usable from any thread), so a Doc can move to a worker thread.
unsafe impl Send for Doc {}

#[cfg(test)]
mod tests {
    use super::*;

    /// A valid one-page PDF (US Letter) with a correct xref table.
    fn tiny_pdf() -> Vec<u8> {
        let objs = ["<</Type/Catalog/Pages 2 0 R>>", "<</Type/Pages/Kids[3 0 R]/Count 1>>", "<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Resources<<>>>>"];
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objs.iter().enumerate() {
            offsets.push(out.len());
            out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).bytes());
        }
        let xref = out.len();
        out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).bytes());
        for off in offsets {
            out.extend(format!("{off:010} 00000 n \n").bytes());
        }
        out.extend(format!("trailer\n<</Size {}/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).bytes());
        out
    }

    #[test]
    fn renders_a_page_to_png() {
        let p = std::env::temp_dir().join(format!("jt-pdf-{}.pdf", std::process::id()));
        std::fs::write(&p, tiny_pdf()).unwrap();
        let doc = Doc::open(&p).unwrap();
        assert_eq!(doc.page_count(), 1);
        let (w, h) = doc.page_size(0).unwrap();
        // DIPs (96 per inch): 612 × 792 pt → 816 × 1056.
        assert!((w - 816.).abs() < 1. && (h - 1056.).abs() < 1., "{w}x{h}");
        let png = doc.render_png(0, 300).unwrap();
        assert!(png.starts_with(b"\x89PNG"));
        assert_eq!(imagesize::blob_size(&png).unwrap().width, 300);
        drop(doc);
        let _ = std::fs::remove_file(&p);
    }
}
