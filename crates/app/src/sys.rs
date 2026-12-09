//! Small process helpers that differ per OS (signals on Unix, Win32 process handles on Windows).

/// Whether process `pid` still exists.
pub fn pid_alive(pid: i32) -> bool {
    #[cfg(unix)]
    {
        // SAFETY: signal 0 only checks for existence.
        unsafe { libc::kill(pid, 0) == 0 }
    }
    #[cfg(windows)]
    {
        win::alive(pid as u32)
    }
}

/// Ask `pid` to stop (SIGTERM). On Windows there is no polite signal: it is terminated.
pub fn terminate(pid: i32) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        // SAFETY: plain kill(2).
        if unsafe { libc::kill(pid, libc::SIGTERM) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        win::terminate(pid as u32)
    }
}

/// Stop `pid` right away (SIGKILL / TerminateProcess).
pub fn force_kill(pid: i32) {
    #[cfg(unix)]
    {
        // SAFETY: plain kill(2).
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    #[cfg(windows)]
    {
        let _ = win::terminate(pid as u32);
    }
}

/// `Command` that doesn't flash a console window on Windows (no-op elsewhere).
pub fn hide_console(cmd: &mut std::process::Command) -> &mut std::process::Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    type Handle = *mut c_void;
    const PROCESS_TERMINATE: u32 = 0x0001;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const STILL_ACTIVE: u32 = 259;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
        fn TerminateProcess(h: Handle, code: u32) -> i32;
        fn GetExitCodeProcess(h: Handle, code: *mut u32) -> i32;
        fn CloseHandle(h: Handle) -> i32;
    }

    pub fn alive(pid: u32) -> bool {
        // SAFETY: handle checked and closed.
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return false;
            }
            let mut code = 0u32;
            let ok = GetExitCodeProcess(h, &mut code) != 0;
            CloseHandle(h);
            ok && code == STILL_ACTIVE
        }
    }

    pub fn terminate(pid: u32) -> std::io::Result<()> {
        // SAFETY: handle checked and closed.
        unsafe {
            let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
            if h.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            let ok = TerminateProcess(h, 1) != 0;
            CloseHandle(h);
            if ok { Ok(()) } else { Err(std::io::Error::last_os_error()) }
        }
    }
}

/// Open a file, folder or URL with its default app (`open` / `start`).
pub fn open(target: impl AsRef<std::ffi::OsStr>) {
    #[cfg(target_os = "macos")]
    let _ = crate::sys::command("/usr/bin/open").arg(target).spawn();
    #[cfg(windows)]
    {
        let _ = command("explorer.exe").arg(target).spawn();
    }
}

/// Show a file selected in Finder / Explorer.
pub fn reveal(path: &std::path::Path) {
    #[cfg(target_os = "macos")]
    let _ = crate::sys::command("/usr/bin/open").arg("-R").arg(path).spawn();
    #[cfg(windows)]
    {
        let mut arg = std::ffi::OsString::from("/select,");
        arg.push(path.as_os_str());
        let _ = crate::sys::command("explorer.exe").arg(arg).spawn();
    }
}

/// `Command::new` that never flashes a console window on Windows.
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    let mut c = std::process::Command::new(program);
    hide_console(&mut c);
    c
}

// --- OS secret store (macOS Keychain / Windows Credential Manager) for SSH passwords. ---

#[cfg(windows)]
fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// Store a secret under `service` + `account`. `label` is what the user sees in Keychain Access.
pub fn secret_set(service: &str, account: &str, label: &str, value: &str) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        let out = command("/usr/bin/security")
            .args(["add-generic-password", "-U", "-s", service, "-a", account, "-l", label, "-w", value])
            .stdin(std::process::Stdio::null())
            .output()?;
        if out.status.success() { Ok(()) } else { Err(std::io::Error::other(String::from_utf8_lossy(&out.stderr).trim().to_string())) }
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Security::Credentials::{CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredWriteW};
        let target = wide(std::ffi::OsStr::new(&format!("{service}:{account}")));
        let user = wide(std::ffi::OsStr::new(account));
        let comment = wide(std::ffi::OsStr::new(label));
        let blob = value.as_bytes();
        // SAFETY: every pointer refers to a local buffer alive for the call.
        let ok = unsafe {
            let mut c: CREDENTIALW = std::mem::zeroed();
            c.Type = CRED_TYPE_GENERIC;
            c.TargetName = target.as_ptr() as *mut u16;
            c.UserName = user.as_ptr() as *mut u16;
            c.Comment = comment.as_ptr() as *mut u16;
            c.CredentialBlobSize = blob.len() as u32;
            c.CredentialBlob = blob.as_ptr() as *mut u8;
            c.Persist = CRED_PERSIST_LOCAL_MACHINE;
            CredWriteW(&c, 0) != 0
        };
        if ok { Ok(()) } else { Err(std::io::Error::last_os_error()) }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = (service, account, label, value);
        Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "no credential store on this OS yet"))
    }
}

/// Read a secret stored with [`secret_set`].
pub fn secret_get(service: &str, account: &str) -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        let out = command("/usr/bin/security").args(["find-generic-password", "-s", service, "-a", account, "-w"]).stdin(std::process::Stdio::null()).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string()).filter(|s| !s.is_empty())
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Security::Credentials::{CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW};
        let target = wide(std::ffi::OsStr::new(&format!("{service}:{account}")));
        // SAFETY: CredReadW allocates the struct; read its blob, then free it.
        unsafe {
            let mut c: *mut CREDENTIALW = std::ptr::null_mut();
            if CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut c) == 0 || c.is_null() {
                return None;
            }
            let blob = std::slice::from_raw_parts((*c).CredentialBlob, (*c).CredentialBlobSize as usize);
            let v = String::from_utf8(blob.to_vec()).ok();
            CredFree(c as *const std::ffi::c_void);
            v.filter(|s| !s.is_empty())
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = (service, account);
        None
    }
}

/// Delete a secret stored with [`secret_set`] (no error if it isn't there).
pub fn secret_delete(service: &str, account: &str) {
    #[cfg(target_os = "macos")]
    {
        let _ = command("/usr/bin/security").args(["delete-generic-password", "-s", service, "-a", account]).stdin(std::process::Stdio::null()).output();
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Security::Credentials::{CRED_TYPE_GENERIC, CredDeleteW};
        let target = wide(std::ffi::OsStr::new(&format!("{service}:{account}")));
        // SAFETY: NUL-terminated wide string.
        unsafe {
            CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0);
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = (service, account);
}

#[cfg(test)]
mod tests {
    #[test]
    fn windows_key_mapping() {
        assert_eq!(crate::win_keys("cmd-c", false), "ctrl-c");
        assert_eq!(crate::win_keys("cmd-c", true), "ctrl-shift-c");
        assert_eq!(crate::win_keys("cmd-shift-p", false), "shift-ctrl-p");
        assert_eq!(crate::win_keys("alt-cmd-w", false), "alt-ctrl-w");
        assert_eq!(crate::win_keys("cmd--", false), "ctrl--");
        assert_eq!(crate::win_keys("ctrl-tab", true), "ctrl-tab");
        assert_eq!(crate::win_keys("cmd-k cmd-s", false), "ctrl-k ctrl-s");
    }
}
