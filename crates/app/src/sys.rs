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
