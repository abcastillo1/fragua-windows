//! Windows file / app icons as PNG (what Explorer shows), for the launcher.

use std::path::Path;

use windows_sys::Win32::Graphics::Gdi::{BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDIBits};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
use windows_sys::Win32::UI::Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW};
use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, ICONINFO};

/// Large (32 px) shell icon of `path` encoded as PNG.
pub fn icon_png(path: &Path) -> Option<Vec<u8>> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    // SAFETY: Win32 GDI calls on handles we own; every handle is released before returning.
    unsafe {
        let mut info: SHFILEINFOW = std::mem::zeroed();
        let ok = SHGetFileInfoW(wide.as_ptr(), FILE_ATTRIBUTE_NORMAL, &mut info, std::mem::size_of::<SHFILEINFOW>() as u32, SHGFI_ICON | SHGFI_LARGEICON);
        if ok == 0 || info.hIcon.is_null() {
            return None;
        }
        let mut ii: ICONINFO = std::mem::zeroed();
        if GetIconInfo(info.hIcon, &mut ii) == 0 {
            DestroyIcon(info.hIcon);
            return None;
        }
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        // Ask for the color bitmap as top-down 32-bit BGRA; first call fills in the size.
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        let mut out = None;
        if GetDIBits(dc, ii.hbmColor, 0, 0, std::ptr::null_mut(), &mut bmi, DIB_RGB_COLORS) != 0 {
            let (w, h) = (bmi.bmiHeader.biWidth, bmi.bmiHeader.biHeight.abs());
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = BI_RGB;
            bmi.bmiHeader.biHeight = -h;
            let mut px = vec![0u8; (w * h * 4) as usize];
            if w > 0 && h > 0 && GetDIBits(dc, ii.hbmColor, 0, h as u32, px.as_mut_ptr().cast(), &mut bmi, DIB_RGB_COLORS) == h {
                // BGRA → RGBA. Icons without alpha (all zero) are opaque.
                let has_alpha = px.chunks_exact(4).any(|p| p[3] != 0);
                for p in px.chunks_exact_mut(4) {
                    p.swap(0, 2);
                    if !has_alpha {
                        p[3] = 255;
                    }
                }
                if let Some(img) = image::RgbaImage::from_raw(w as u32, h as u32, px) {
                    let mut buf = std::io::Cursor::new(Vec::new());
                    if img.write_to(&mut buf, image::ImageFormat::Png).is_ok() {
                        out = Some(buf.into_inner());
                    }
                }
            }
        }
        DeleteDC(dc);
        if !ii.hbmColor.is_null() {
            DeleteObject(ii.hbmColor);
        }
        if !ii.hbmMask.is_null() {
            DeleteObject(ii.hbmMask);
        }
        DestroyIcon(info.hIcon);
        out
    }
}

/// Start-menu shortcuts (all users + current user), name → .lnk path. These are what Windows
/// lists as installed apps; uninstallers and help links are left out.
pub fn start_menu_apps() -> Vec<std::path::PathBuf> {
    let mut roots = Vec::new();
    if let Some(p) = std::env::var_os("ProgramData") {
        roots.push(Path::new(&p).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    roots.push(platform::data_dir().join(r"Microsoft\Windows\Start Menu\Programs"));
    let mut out = Vec::new();
    fn walk(dir: &Path, depth: usize, out: &mut Vec<std::path::PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                if depth < 3 {
                    walk(&p, depth + 1, out);
                }
                continue;
            }
            let is_link = p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk") || x.eq_ignore_ascii_case("url"));
            let name = p.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
            let noise = ["uninstall", "desinstalar", "readme", "help", "ayuda", "documentation", "license"].iter().any(|w| name.contains(w));
            if is_link && !noise {
                out.push(p);
            }
        }
    }
    for r in &roots {
        walk(r, 0, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notepad_icon_is_a_png() {
        let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
        let png = icon_png(&Path::new(&windir).join("notepad.exe")).expect("icon");
        assert!(png.starts_with(b"\x89PNG"));
        assert!(imagesize::blob_size(&png).unwrap().width >= 16);
    }

    #[test]
    fn finds_start_menu_shortcuts() {
        // Every Windows install has some shortcuts in the all-users Start menu.
        assert!(!start_menu_apps().is_empty());
    }
}
