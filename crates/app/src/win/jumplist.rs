//! The taskbar icon's right-click menu (jump list): a "Nueva ventana" task, like VS Code's
//! "New Window". It starts `fragua.exe --new-window`, which hands the request to the running
//! Fragua (win/instance.rs).

use windows::Win32::Storage::EnhancedStorage::PKEY_Title;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Shell::Common::{IObjectArray, IObjectCollection};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{DestinationList, EnumerableObjectCollection, ICustomDestinationList, IShellLinkW, ShellLink};
use windows::core::{HSTRING, Interface, w};

/// Publish the task list (run on its own thread: COM apartment of its own).
pub fn set_tasks() {
    // SAFETY: plain COM calls on this thread, initialized and uninitialized here.
    unsafe {
        if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
            return;
        }
        if let Err(e) = publish() {
            crate::startup_log(&format!("jump list: {e}"));
        }
        CoUninitialize();
    }
}

unsafe fn publish() -> windows::core::Result<()> {
    let exe = std::env::current_exe().map_err(|e| windows::core::Error::new(windows::core::HRESULT(-1), e.to_string()))?;
    let exe = HSTRING::from(exe.as_os_str());
    unsafe {
        let list: ICustomDestinationList = CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER)?;
        let mut slots = 0u32;
        let _removed: IObjectArray = list.BeginList(&mut slots)?;
        let tasks: IObjectCollection = CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER)?;
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&exe)?;
        link.SetArguments(w!("--new-window"))?;
        link.SetIconLocation(&exe, 0)?;
        link.SetDescription(w!("Abrir otra ventana de Fragua"))?;
        let props: IPropertyStore = link.cast()?;
        props.SetValue(&PKEY_Title, &PROPVARIANT::from("Nueva ventana"))?;
        props.Commit()?;
        tasks.AddObject(&link)?;
        list.AddUserTasks(&tasks.cast::<IObjectArray>()?)?;
        list.CommitList()?;
    }
    Ok(())
}
