//! OS-specific helpers behind one API, so the other crates don't need `cfg(unix)` /
//! `cfg(windows)` scattered through their code.
//!
//! * Unix (macOS, Linux): exactly what the crates did before (process groups, `killpg`, `kill(pid, 0)`,
//!   `0o600` files).
//! * Windows: new process group + no console window, `taskkill /T` for the process tree,
//!   `OpenProcess` for liveness, default ACLs (the user's profile is already private).

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;
use std::process::Command;

/// `Command::new(program)` for a helper process (`git`, `yt-dlp`, `curl`, a language server…).
/// On Windows it never opens a console window: Fragua is a GUI app there, and every console
/// program it starts would otherwise get a window of its own. Unix: plain `Command::new`.
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Run the child in its own process group, so [`kill_tree`] stops it together with anything it
/// spawned (wrappers like `node` → native binary). On Windows it also gets no console window.
pub fn new_process_group(cmd: &mut Command) -> &mut Command {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0)
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW)
    }
}

/// Ask the process tree started with [`new_process_group`] to stop (SIGTERM / plain `taskkill /T`).
pub fn terminate_tree(pid: u32) {
    #[cfg(unix)]
    // SAFETY: signalling the process group we created for this child.
    unsafe {
        libc::killpg(pid as i32, libc::SIGTERM);
    }
    #[cfg(windows)]
    taskkill(pid, false);
}

/// Forcefully stop the process tree started with [`new_process_group`] (SIGKILL / `taskkill /T /F`).
pub fn kill_tree(pid: u32) {
    #[cfg(unix)]
    // SAFETY: signalling the process group we created for this child.
    unsafe {
        libc::killpg(pid as i32, libc::SIGKILL);
    }
    #[cfg(windows)]
    taskkill(pid, true);
}

#[cfg(windows)]
fn taskkill(pid: u32, force: bool) {
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = Command::new("taskkill");
    cmd.args(["/T", "/PID", &pid.to_string()]);
    if force {
        cmd.arg("/F");
    }
    let _ = cmd.creation_flags(CREATE_NO_WINDOW).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
}

/// Ask one process to stop (SIGTERM / `taskkill`). Errors when the process can't be signalled.
pub fn terminate(pid: u32) -> io::Result<()> {
    #[cfg(unix)]
    // SAFETY: plain kill(2) on a pid.
    unsafe {
        if libc::kill(pid as i32, libc::SIGTERM) != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        if !process_alive(pid) {
            return Err(io::Error::new(io::ErrorKind::NotFound, format!("no process {pid}")));
        }
        taskkill_one(pid, false);
        Ok(())
    }
}

/// Forcefully stop one process (SIGKILL / `taskkill /F`).
pub fn kill(pid: u32) {
    #[cfg(unix)]
    // SAFETY: plain kill(2) on a pid.
    unsafe {
        libc::kill(pid as i32, libc::SIGKILL);
    }
    #[cfg(windows)]
    taskkill_one(pid, true);
}

#[cfg(windows)]
fn taskkill_one(pid: u32, force: bool) {
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = Command::new("taskkill");
    cmd.args(["/PID", &pid.to_string()]);
    if force {
        cmd.arg("/F");
    }
    let _ = cmd.creation_flags(CREATE_NO_WINDOW).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
}

/// Broken-down local time of a Unix timestamp (seconds).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalTime {
    pub year: i32,
    /// 1-12
    pub month: u32,
    /// 1-31
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    /// Local minus UTC in seconds at that instant (DST included).
    pub utc_offset: i64,
}

/// Local time (system time zone) of `unix_secs`.
pub fn local_time(unix_secs: i64) -> LocalTime {
    #[cfg(unix)]
    // SAFETY: localtime_r only writes into the struct we pass.
    unsafe {
        let t = unix_secs as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        LocalTime {
            year: tm.tm_year + 1900,
            month: (tm.tm_mon + 1) as u32,
            day: tm.tm_mday as u32,
            hour: tm.tm_hour as u32,
            minute: tm.tm_min as u32,
            second: tm.tm_sec as u32,
            utc_offset: tm.tm_gmtoff as i64,
        }
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
        use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
        // 100 ns ticks since 1601-01-01.
        let ticks = (unix_secs + 11_644_473_600).max(0) as u64 * 10_000_000;
        let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
        // SAFETY: plain conversions into structs we own.
        let local = unsafe {
            let mut utc: SYSTEMTIME = std::mem::zeroed();
            let mut local: SYSTEMTIME = std::mem::zeroed();
            if FileTimeToSystemTime(&ft, &mut utc) == 0 || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0 {
                local = utc;
            }
            local
        };
        let (y, m, d) = (local.wYear as i64, local.wMonth as i64, local.wDay as i64);
        let local_secs = days_from_civil(y, m, d) * 86_400 + local.wHour as i64 * 3600 + local.wMinute as i64 * 60 + local.wSecond as i64;
        LocalTime {
            year: y as i32,
            month: m as u32,
            day: d as u32,
            hour: local.wHour as u32,
            minute: local.wMinute as u32,
            second: local.wSecond as u32,
            utc_offset: local_secs - unix_secs,
        }
    }
}

/// Current Unix time in seconds.
pub fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's algorithm).
#[cfg(windows)]
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// True while a process with this pid exists.
pub fn process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        // SAFETY: signal 0 only checks existence/permission. EPERM means it exists (other user).
        unsafe { libc::kill(pid as i32, 0) == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) }
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
        use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
        // SAFETY: plain Win32 calls; the handle is closed before returning.
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                // Access denied still means the process exists.
                return io::Error::last_os_error().raw_os_error() == Some(5);
            }
            let mut code = 0u32;
            let ok = GetExitCodeProcess(h, &mut code) != 0;
            CloseHandle(h);
            ok && code == STILL_ACTIVE as u32
        }
    }
}

/// Every process as (pid, parent pid, exe file name), from a Toolhelp snapshot.
#[cfg(windows)]
pub fn processes() -> Vec<(u32, u32, String)> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};

    let mut procs = Vec::new();
    // SAFETY: snapshot handle checked and closed; entry has dwSize set as the API requires.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return procs;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut e) != 0;
        while ok {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            procs.push((e.th32ProcessID, e.th32ParentProcessID, String::from_utf16_lossy(&e.szExeFile[..len])));
            ok = Process32NextW(snap, &mut e) != 0;
        }
        CloseHandle(snap);
    }
    procs
}

/// TCP sockets in LISTEN state as (owning pid, port, local address), IPv4 and IPv6.
/// Uses the IP Helper API (netstat's output is localised, so it can't be parsed reliably).
#[cfg(windows)]
pub fn tcp_listeners() -> Vec<(u32, u16, String)> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID};
    const AF_INET: u32 = 2;
    const AF_INET6: u32 = 23;
    const TCP_TABLE_OWNER_PID_LISTENER: i32 = 3;

    // Returns the raw table (u32 count followed by rows), growing the buffer as asked.
    fn table(family: u32) -> Option<Vec<u32>> {
        let mut size = 0u32;
        for _ in 0..4 {
            let mut buf = vec![0u32; (size as usize).div_ceil(4).max(1)];
            // SAFETY: buf holds `size` bytes (rounded up to u32s).
            let r = unsafe { GetExtendedTcpTable(buf.as_mut_ptr().cast(), &mut size, 0, family, TCP_TABLE_OWNER_PID_LISTENER, 0) };
            match r {
                0 => return Some(buf),
                122 => continue, // ERROR_INSUFFICIENT_BUFFER: size now holds what's needed
                _ => return None,
            }
        }
        None
    }

    let mut out = Vec::new();
    if let Some(buf) = table(AF_INET) {
        let n = buf[0] as usize;
        // SAFETY: rows follow the count, and the API wrote exactly n of them.
        let rows = unsafe { std::slice::from_raw_parts(buf.as_ptr().add(1) as *const MIB_TCPROW_OWNER_PID, n) };
        for r in rows {
            let addr = std::net::Ipv4Addr::from(r.dwLocalAddr.to_ne_bytes());
            out.push((r.dwOwningPid, u16::from_be(r.dwLocalPort as u16), addr.to_string()));
        }
    }
    if let Some(buf) = table(AF_INET6) {
        let n = buf[0] as usize;
        // SAFETY: as above.
        let rows = unsafe { std::slice::from_raw_parts(buf.as_ptr().add(1) as *const MIB_TCP6ROW_OWNER_PID, n) };
        for r in rows {
            let addr = std::net::Ipv6Addr::from(r.ucLocalAddr);
            out.push((r.dwOwningPid, u16::from_be(r.dwLocalPort as u16), format!("[{addr}]")));
        }
    }
    out
}

/// Windows has no "foreground process group" for a console: the closest equivalent is the
/// most deeply nested descendant of the shell (`powershell` → `node` → `claude`), newest first
/// on ties. Console hosts (`conhost`, `OpenConsole`) are skipped. Returns its pid and exe path.
#[cfg(windows)]
pub fn deepest_descendant(root: u32) -> Option<(u32, std::path::PathBuf)> {
    let procs = processes(); // (pid, parent, exe name)
    let host = |name: &str| name.eq_ignore_ascii_case("conhost.exe") || name.eq_ignore_ascii_case("OpenConsole.exe");
    // Breadth-first walk; the last pid reached at the greatest depth wins (pids grow over time
    // only loosely on Windows, so "last seen in the snapshot" is the tie-break).
    let mut best: Option<(usize, u32)> = None;
    let mut level = vec![root];
    let mut depth = 0;
    while !level.is_empty() && depth < 32 {
        let mut next = Vec::new();
        for &(pid, parent, ref name) in &procs {
            // Parent pids are reused on Windows: a child must not be its own ancestor.
            if pid != root && level.contains(&parent) && !host(name) {
                next.push(pid);
                best = Some((depth + 1, pid));
            }
        }
        level = next;
        depth += 1;
    }
    let pid = best.map(|(_, p)| p)?;
    process_exe(pid).map(|exe| (pid, exe))
}

/// Whether any descendant of `root` (not only the deepest: `claude` with an MCP server
/// child has that child deeper) has an exe name `matches` accepts.
#[cfg(windows)]
pub fn has_descendant(root: u32, matches: impl Fn(&str) -> bool) -> bool {
    let procs = processes(); // (pid, parent, exe name)
    let mut level = vec![root];
    let mut depth = 0;
    while !level.is_empty() && depth < 32 {
        let mut next = Vec::new();
        for (pid, parent, name) in &procs {
            if *pid != root && level.contains(parent) {
                if matches(name) {
                    return true;
                }
                next.push(*pid);
            }
        }
        level = next;
        depth += 1;
    }
    false
}

/// Full path of a process's executable.
#[cfg(windows)]
pub fn process_exe(pid: u32) -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    // SAFETY: handle checked and closed; buffer length passed in characters.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) != 0;
        CloseHandle(h);
        ok.then(|| std::ffi::OsString::from_wide(&buf[..len as usize]).into())
    }
}

/// Open a file, folder or URL with its default app (Finder/Explorer for folders, the browser
/// for links). Fire-and-forget.
pub fn open(target: impl AsRef<std::ffi::OsStr>) {
    let target = target.as_ref();
    #[cfg(target_os = "macos")]
    let _ = Command::new("/usr/bin/open").arg(target).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = Command::new("xdg-open").arg(target).spawn();
    #[cfg(windows)]
    shell_execute("open", target);
}

/// Open a text file in a plain text editor (TextEdit / Notepad).
pub fn open_text(path: &Path) {
    #[cfg(target_os = "macos")]
    let _ = Command::new("/usr/bin/open").arg("-e").arg(path).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = Command::new("xdg-open").arg(path).spawn();
    #[cfg(windows)]
    let _ = Command::new("notepad.exe").arg(path).spawn();
}

/// Show a file selected in its folder (Finder / Explorer).
pub fn reveal(path: &Path) {
    #[cfg(target_os = "macos")]
    let _ = Command::new("/usr/bin/open").arg("-R").arg(path).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = Command::new("xdg-open").arg(path.parent().unwrap_or(path)).spawn();
    #[cfg(windows)]
    {
        // explorer parses its own command line: `/select,"C:\a b\c.txt"` must be one raw arg.
        use std::os::windows::process::CommandExt;
        let mut arg = std::ffi::OsString::from("/select,\"");
        arg.push(path.as_os_str());
        arg.push("\"");
        let _ = Command::new("explorer.exe").raw_arg(arg).spawn();
    }
}

#[cfg(windows)]
fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn shell_execute(verb: &str, target: &std::ffi::OsStr) {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let (verb, target) = (wide(verb.as_ref()), wide(target));
    // SAFETY: NUL-terminated wide strings that outlive the call.
    unsafe {
        ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), target.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL);
    }
}

/// Put the file itself on the clipboard (pastes as a file in Finder / Explorer, mail, chats).
pub fn copy_file_to_clipboard(path: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        let p = path.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
        Command::new("/usr/bin/osascript").args(["-e", &format!("set the clipboard to (POSIX file \"{p}\")")]).status().is_ok_and(|s| s.success())
    }
    #[cfg(not(target_os = "macos"))]
    copy_files_to_clipboard(&[path])
}

/// Put several files on the clipboard (Windows: one CF_HDROP list).
#[cfg(not(target_os = "macos"))]
pub fn copy_files_to_clipboard(paths: &[&Path]) -> bool {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = paths;
        false
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
        use windows_sys::Win32::Foundation::GlobalFree;
        use windows_sys::Win32::System::Memory::{GHND, GlobalAlloc, GlobalLock, GlobalUnlock};
        use windows_sys::Win32::UI::Shell::DROPFILES;
        const CF_HDROP: u32 = 15;
        // NUL-separated absolute paths, ending with an empty string.
        let mut list: Vec<u16> = Vec::new();
        for p in paths {
            let Ok(abs) = std::path::absolute(p) else { return false };
            list.extend(wide(abs.as_os_str()));
        }
        if list.is_empty() {
            return false;
        }
        list.push(0);
        let header = std::mem::size_of::<DROPFILES>();
        let bytes = header + list.len() * 2;
        // SAFETY: the global block is sized for header + list; ownership passes to the
        // clipboard on success, otherwise it is freed here.
        unsafe {
            let h = GlobalAlloc(GHND, bytes);
            if h.is_null() {
                return false;
            }
            let p = GlobalLock(h) as *mut u8;
            if p.is_null() {
                GlobalFree(h);
                return false;
            }
            let df = p as *mut DROPFILES;
            (*df).pFiles = header as u32;
            (*df).fWide = 1;
            std::ptr::copy_nonoverlapping(list.as_ptr() as *const u8, p.add(header), list.len() * 2);
            GlobalUnlock(h);
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                GlobalFree(h);
                return false;
            }
            EmptyClipboard();
            let ok = !SetClipboardData(CF_HDROP, h as _).is_null();
            CloseClipboard();
            if !ok {
                GlobalFree(h);
            }
            ok
        }
    }
}

/// Move a file or folder to the Trash / Recycle Bin (recoverable).
pub fn trash(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        let out = if Path::new("/usr/bin/trash").exists() {
            Command::new("/usr/bin/trash").arg(path).output()?
        } else {
            let p = path.display().to_string().replace('\\', "\\\\").replace('"', "\\\"");
            Command::new("/usr/bin/osascript").args(["-e", &format!("tell application \"Finder\" to delete POSIX file \"{p}\"")]).output()?
        };
        if out.status.success() { Ok(()) } else { Err(io::Error::other(String::from_utf8_lossy(&out.stderr).trim().to_string())) }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let out = Command::new("gio").arg("trash").arg(path).output()?;
        if out.status.success() { Ok(()) } else { Err(io::Error::other(String::from_utf8_lossy(&out.stderr).trim().to_string())) }
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::{FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, SHFILEOPSTRUCTW, SHFileOperationW};
        if !path.exists() {
            return Err(io::Error::new(io::ErrorKind::NotFound, format!("{} not found", path.display())));
        }
        // SHFileOperation wants an absolute path, double-NUL terminated.
        let abs = std::path::absolute(path)?;
        let mut from = wide(abs.as_os_str());
        from.push(0);
        // SAFETY: struct zero-initialised, pFrom valid for the call.
        let r = unsafe {
            let mut op: SHFILEOPSTRUCTW = std::mem::zeroed();
            op.wFunc = FO_DELETE;
            op.pFrom = from.as_ptr();
            op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI) as u16;
            let r = SHFileOperationW(&mut op);
            if r == 0 && op.fAnyOperationsAborted != 0 { -1 } else { r }
        };
        if r == 0 { Ok(()) } else { Err(io::Error::other(format!("Recycle Bin operation failed ({r:#x})"))) }
    }
}

/// Empty the Trash / Recycle Bin. On Windows only the bin of the drive holding `drive` (every
/// drive's when `None`); macOS and Linux have one Trash per user and empty it whole.
pub fn empty_trash(drive: Option<&Path>) -> io::Result<()> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::{SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND, SHEmptyRecycleBinW};
        let root = drive.map(|d| wide(d.as_os_str()));
        // SAFETY: NUL-terminated path or null (all drives); no owner window.
        let hr = unsafe { SHEmptyRecycleBinW(std::ptr::null_mut(), root.as_ref().map_or(std::ptr::null(), |r| r.as_ptr()), SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND) };
        // S_OK, or E_UNEXPECTED when the bin was already empty.
        if hr == 0 || hr == 0x8000FFFFu32 as i32 { Ok(()) } else { Err(io::Error::other(format!("Emptying the Recycle Bin failed ({hr:#x})"))) }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = drive;
        let out = Command::new("/usr/bin/osascript").args(["-e", "tell application \"Finder\" to empty trash"]).output()?;
        if out.status.success() { Ok(()) } else { Err(io::Error::other(String::from_utf8_lossy(&out.stderr).trim().to_string())) }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = drive;
        let out = Command::new("gio").args(["trash", "--empty"]).output()?;
        if out.status.success() { Ok(()) } else { Err(io::Error::other(String::from_utf8_lossy(&out.stderr).trim().to_string())) }
    }
}

/// Store a secret in the OS credential store (macOS Keychain / Windows Credential Manager),
/// under `service` + `account`. `label` is what the user sees in Keychain Access.
pub fn secret_set(service: &str, account: &str, label: &str, value: &str) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::process::Stdio;
        let out = Command::new("/usr/bin/security")
            .args(["add-generic-password", "-U", "-s", service, "-a", account, "-l", label, "-w", value])
            .stdin(Stdio::null())
            .output()?;
        if out.status.success() { Ok(()) } else { Err(io::Error::other(String::from_utf8_lossy(&out.stderr).trim().to_string())) }
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Security::Credentials::{CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredWriteW};
        let target = wide(format!("{service}:{account}").as_ref());
        let user = wide(account.as_ref());
        let comment = wide(label.as_ref());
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
            // Per user (Credential Manager is per-user), kept across logons, not roamed.
            c.Persist = CRED_PERSIST_LOCAL_MACHINE;
            CredWriteW(&c, 0) != 0
        };
        if ok { Ok(()) } else { Err(io::Error::last_os_error()) }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = (service, account, label, value);
        Err(io::Error::new(io::ErrorKind::Unsupported, "no credential store on this OS yet"))
    }
}

/// Read a secret stored with [`secret_set`].
pub fn secret_get(service: &str, account: &str) -> Option<String> {
    #[cfg(target_os = "macos")]
    {
        use std::process::Stdio;
        let out = Command::new("/usr/bin/security").args(["find-generic-password", "-s", service, "-a", account, "-w"]).stdin(Stdio::null()).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string()).filter(|s| !s.is_empty())
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Security::Credentials::{CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW};
        let target = wide(format!("{service}:{account}").as_ref());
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
        use std::process::Stdio;
        let _ = Command::new("/usr/bin/security").args(["delete-generic-password", "-s", service, "-a", account]).stdin(Stdio::null()).output();
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Security::Credentials::{CRED_TYPE_GENERIC, CredDeleteW};
        let target = wide(format!("{service}:{account}").as_ref());
        // SAFETY: NUL-terminated wide string.
        unsafe {
            CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0);
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = (service, account);
}

/// Free and total bytes of the volume holding `path` (`None` if it can't be read).
pub fn volume_space(path: &Path) -> Option<(u64, u64)> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let p = wide(path.as_os_str());
        let (mut free, mut total) = (0u64, 0u64);
        // SAFETY: NUL-terminated path; out pointers valid for the call.
        let ok = unsafe { GetDiskFreeSpaceExW(p.as_ptr(), &mut free, &mut total, std::ptr::null_mut()) };
        (ok != 0).then_some((free, total))
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
        // SAFETY: zeroed out struct, valid C string.
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
            return None;
        }
        Some((s.f_bavail as u64 * s.f_frsize as u64, s.f_blocks as u64 * s.f_frsize as u64))
    }
}

/// Mounted volumes worth showing: drive roots `C:\`, `D:\`… on Windows, `/` elsewhere.
pub fn volumes() -> Vec<std::path::PathBuf> {
    #[cfg(windows)]
    {
        (b'A'..=b'Z').map(|l| std::path::PathBuf::from(format!("{}:\\", l as char))).filter(|p| volume_space(p).is_some_and(|(_, t)| t > 0)).collect()
    }
    #[cfg(unix)]
    {
        vec![std::path::PathBuf::from("/")]
    }
}

/// Physical memory as (total, available) bytes.
pub fn memory_status() -> Option<(u64, u64)> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        // SAFETY: dwLength set as the API requires; struct owned here.
        let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        (unsafe { GlobalMemoryStatusEx(&mut m) } != 0).then_some((m.ullTotalPhys, m.ullAvailPhys))
    }
    #[cfg(target_os = "macos")]
    {
        let sysctl = |k: &str| Command::new("/usr/sbin/sysctl").args(["-n", k]).output().ok().and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<u64>().ok());
        let total = sysctl("hw.memsize")?;
        let page = sysctl("hw.pagesize").unwrap_or(16384);
        let vm = Command::new("/usr/bin/vm_stat").output().ok()?;
        let pages = |label: &str| String::from_utf8_lossy(&vm.stdout).lines().find(|l| l.starts_with(label)).and_then(|l| l.rsplit(':').next()).and_then(|v| v.trim().trim_end_matches('.').parse::<u64>().ok()).unwrap_or(0);
        Some((total, (pages("Pages free") + pages("Pages inactive") + pages("Pages purgeable")) * page))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let info = std::fs::read_to_string("/proc/meminfo").ok()?;
        let kb = |label: &str| info.lines().find(|l| l.starts_with(label)).and_then(|l| l.split_whitespace().nth(1)).and_then(|v| v.parse::<u64>().ok());
        Some((kb("MemTotal:")? * 1024, kb("MemAvailable:")? * 1024))
    }
}

/// Every process the user can see as (pid, exe name, resident memory in bytes).
pub fn process_memory() -> Vec<(u32, String, u64)> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ};
        processes()
            .into_iter()
            .filter_map(|(pid, _, name)| {
                // SAFETY: handle checked and closed; counters sized as the API requires.
                unsafe {
                    let mut h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, 0, pid);
                    if h.is_null() {
                        h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                    }
                    if h.is_null() {
                        return None;
                    }
                    let mut c: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
                    c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
                    let ok = K32GetProcessMemoryInfo(h, &mut c, c.cb) != 0;
                    CloseHandle(h);
                    ok.then_some((pid, name, c.WorkingSetSize as u64))
                }
            })
            .collect()
    }
    #[cfg(unix)]
    {
        let Ok(out) = Command::new("/bin/ps").args(["-axo", "pid=,rss=,comm="]).output() else { return Vec::new() };
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| {
                let mut it = l.split_whitespace();
                let pid = it.next()?.parse().ok()?;
                let rss: u64 = it.next()?.parse().ok()?;
                let comm = it.collect::<Vec<_>>().join(" ");
                let name = comm.rsplit('/').next().unwrap_or(&comm).to_string();
                Some((pid, name, rss * 1024))
            })
            .collect()
    }
}

/// A registry value, as far as the callers need it.
#[cfg(windows)]
#[derive(Clone, Debug, PartialEq)]
pub enum RegValue {
    Str(String),
    Dword(u32),
    Binary(Vec<u8>),
    Other,
}

/// Registry hives the callers read.
#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hive {
    CurrentUser,
    LocalMachine,
}

#[cfg(windows)]
mod registry {
    use super::{Hive, RegValue, wide};
    use windows_sys::Win32::Foundation::{ERROR_SUCCESS, ERROR_NO_MORE_ITEMS};
    use windows_sys::Win32::System::Registry::*;

    struct Key(HKEY);

    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: opened by RegOpenKeyExW / RegCreateKeyExW below.
            unsafe { RegCloseKey(self.0) };
        }
    }

    fn root(h: Hive) -> HKEY {
        match h {
            Hive::CurrentUser => HKEY_CURRENT_USER,
            Hive::LocalMachine => HKEY_LOCAL_MACHINE,
        }
    }

    fn open(h: Hive, path: &str, access: u32) -> Option<Key> {
        let p = wide(std::ffi::OsStr::new(path));
        let mut k: HKEY = std::ptr::null_mut();
        // SAFETY: NUL-terminated path; out handle owned by Key.
        (unsafe { RegOpenKeyExW(root(h), p.as_ptr(), 0, access | KEY_WOW64_64KEY, &mut k) } == ERROR_SUCCESS).then_some(Key(k))
    }

    pub fn subkeys(h: Hive, path: &str) -> Vec<String> {
        let Some(k) = open(h, path, KEY_READ) else { return Vec::new() };
        let mut out = Vec::new();
        let mut buf = [0u16; 512];
        for i in 0.. {
            let mut len = buf.len() as u32;
            // SAFETY: buffer and length valid for the call.
            let r = unsafe { RegEnumKeyExW(k.0, i, buf.as_mut_ptr(), &mut len, std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) };
            if r == ERROR_NO_MORE_ITEMS {
                break;
            }
            if r == ERROR_SUCCESS {
                out.push(String::from_utf16_lossy(&buf[..len as usize]));
            }
        }
        out
    }

    pub fn values(h: Hive, path: &str) -> Vec<(String, RegValue)> {
        let Some(k) = open(h, path, KEY_READ) else { return Vec::new() };
        let mut out = Vec::new();
        let mut name = [0u16; 16384];
        let mut data = vec![0u8; 64 * 1024];
        for i in 0.. {
            let (mut nlen, mut dlen, mut ty) = (name.len() as u32, data.len() as u32, 0u32);
            // SAFETY: buffers and lengths valid for the call.
            let r = unsafe { RegEnumValueW(k.0, i, name.as_mut_ptr(), &mut nlen, std::ptr::null(), &mut ty, data.as_mut_ptr(), &mut dlen) };
            if r == ERROR_NO_MORE_ITEMS {
                break;
            }
            if r != ERROR_SUCCESS {
                continue; // value bigger than 64 KiB: not one of ours
            }
            let d = &data[..dlen as usize];
            let v = match ty {
                REG_SZ | REG_EXPAND_SZ => {
                    let w: Vec<u16> = d.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
                    RegValue::Str(String::from_utf16_lossy(&w).trim_end_matches('\0').to_string())
                }
                REG_DWORD if d.len() >= 4 => RegValue::Dword(u32::from_le_bytes([d[0], d[1], d[2], d[3]])),
                REG_BINARY => RegValue::Binary(d.to_vec()),
                _ => RegValue::Other,
            };
            out.push((String::from_utf16_lossy(&name[..nlen as usize]), v));
        }
        out
    }

    pub fn set_binary(h: Hive, path: &str, name: &str, bytes: &[u8]) -> std::io::Result<()> {
        let p = wide(std::ffi::OsStr::new(path));
        let n = wide(std::ffi::OsStr::new(name));
        let mut k: HKEY = std::ptr::null_mut();
        // SAFETY: NUL-terminated strings; handle closed by Key.
        let r = unsafe { RegCreateKeyExW(root(h), p.as_ptr(), 0, std::ptr::null(), 0, KEY_SET_VALUE | KEY_WOW64_64KEY, std::ptr::null(), &mut k, std::ptr::null_mut()) };
        if r != ERROR_SUCCESS {
            return Err(std::io::Error::from_raw_os_error(r as i32));
        }
        let k = Key(k);
        // SAFETY: data pointer and length valid for the call.
        let r = unsafe { RegSetValueExW(k.0, n.as_ptr(), 0, REG_BINARY, bytes.as_ptr(), bytes.len() as u32) };
        if r == ERROR_SUCCESS { Ok(()) } else { Err(std::io::Error::from_raw_os_error(r as i32)) }
    }
}

/// Names of the subkeys of `path` (64-bit view).
#[cfg(windows)]
pub fn registry_subkeys(hive: Hive, path: &str) -> Vec<String> {
    registry::subkeys(hive, path)
}

/// Values of `path` (64-bit view); empty if the key doesn't exist or can't be read.
#[cfg(windows)]
pub fn registry_values(hive: Hive, path: &str) -> Vec<(String, RegValue)> {
    registry::values(hive, path)
}

/// Write a binary value, creating the key if needed. Writing under `LocalMachine` needs admin.
#[cfg(windows)]
pub fn registry_set_binary(hive: Hive, path: &str, name: &str, bytes: &[u8]) -> io::Result<()> {
    registry::set_binary(hive, path, name, bytes)
}

/// The user's home folder (`$HOME` on Unix, the profile folder on Windows, where `HOME` is
/// usually unset when the app is opened from Explorer).
pub fn home_dir() -> std::path::PathBuf {
    #[allow(deprecated)] // Correct on every platform since Rust 1.86.
    std::env::home_dir().unwrap_or_default()
}

/// Make `link` a folder that points at `target`. Unix: a symlink. Windows: a directory
/// junction (`mklink /J`), which unlike a symlink needs neither admin rights nor Developer Mode.
pub fn link_dir(target: &Path, link: &Path) -> io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Stdio;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let out = Command::new("cmd")
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(link)
            .arg(target)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .output()?;
        if out.status.success() {
            Ok(())
        } else {
            Err(io::Error::other(format!("mklink /J {}: {}", link.display(), String::from_utf8_lossy(&out.stderr).trim())))
        }
    }
}

/// Make `link` a file that is `target`. Unix: a symlink. Windows: a hard link (file symlinks
/// need admin rights or Developer Mode); a program that replaces `target` instead of writing
/// it in place splits the two again.
pub fn link_file(target: &Path, link: &Path) -> io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    return std::fs::hard_link(target, link);
}

/// Per-user application data folder: `~/Library/Application Support` (macOS), `%APPDATA%`
/// (Windows), `$XDG_DATA_HOME` or `~/.local/share` (other Unix).
pub fn data_dir() -> std::path::PathBuf {
    #[cfg(target_os = "macos")]
    return home_dir().join("Library/Application Support");
    #[cfg(windows)]
    return std::env::var_os("APPDATA").map(std::path::PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home_dir().join("AppData").join("Roaming"));
    #[cfg(all(unix, not(target_os = "macos")))]
    return std::env::var_os("XDG_DATA_HOME").map(std::path::PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home_dir().join(".local/share"));
}

/// Fill `buf` from the OS CSPRNG. Fails instead of leaving zeros (tokens must never be guessable).
pub fn random_bytes(buf: &mut [u8]) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Read;
        File::open("/dev/urandom")?.read_exact(buf)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
        // SAFETY: buf is valid for buf.len() bytes; no algorithm handle with the system RNG flag.
        let status = unsafe { BCryptGenRandom(std::ptr::null_mut(), buf.as_mut_ptr(), buf.len() as u32, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
        if status == 0 { Ok(()) } else { Err(io::Error::other(format!("BCryptGenRandom failed: {status:#x}"))) }
    }
}

/// Create/truncate a file only the current user can read (`0o600` on Unix; on Windows the
/// user's profile folders already restrict access to the user).
pub fn create_private_file(path: &Path) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_process_is_alive() {
        assert!(process_alive(std::process::id()));
    }

    #[test]
    fn random_bytes_are_not_zero() {
        let mut b = [0u8; 32];
        random_bytes(&mut b).unwrap();
        assert_ne!(b, [0u8; 32]);
    }

    #[test]
    fn home_dir_exists() {
        assert!(home_dir().is_dir());
    }

    #[test]
    fn pid_zero_is_not_alive() {
        assert!(!process_alive(0));
    }

    #[test]
    fn killed_tree_is_not_alive() {
        #[cfg(unix)]
        let mut cmd = Command::new("sleep");
        #[cfg(unix)]
        cmd.arg("30");
        #[cfg(windows)]
        let mut cmd = Command::new("ping");
        #[cfg(windows)]
        cmd.args(["-n", "30", "127.0.0.1"]);
        let mut child = new_process_group(&mut cmd).stdout(std::process::Stdio::null()).spawn().unwrap();
        let pid = child.id();
        assert!(process_alive(pid));
        kill_tree(pid);
        let _ = child.wait();
        assert!(!process_alive(pid));
    }

    #[test]
    #[cfg(windows)]
    fn finds_deepest_descendant() {
        // cmd → ping: ping is the deepest descendant of cmd.
        let mut cmd = Command::new("cmd");
        cmd.args(["/c", "ping -n 30 127.0.0.1 >NUL"]);
        let mut child = new_process_group(&mut cmd).spawn().unwrap();
        let pid = child.id();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let found = loop {
            if let Some((_, exe)) = deepest_descendant(pid) {
                break Some(exe);
            }
            if std::time::Instant::now() > deadline {
                break None;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        };
        kill_tree(pid);
        let _ = child.wait();
        let exe = found.expect("no descendant found");
        assert!(exe.to_string_lossy().to_ascii_lowercase().ends_with("ping.exe"), "{}", exe.display());
    }

    #[test]
    fn local_time_is_sane() {
        let t = local_time(now_secs());
        assert!(t.year >= 2024 && (1..=12).contains(&t.month) && (1..=31).contains(&t.day));
        assert!(t.utc_offset.abs() <= 14 * 3600);
        // 2000-03-01T00:00:00Z: date is Feb 29 or Mar 1 depending on the zone.
        let t = local_time(951_868_800);
        assert!((t.month, t.day) == (2, 29) || (t.month, t.day) == (3, 1), "{t:?}");
    }

    #[test]
    fn terminate_stops_process() {
        #[cfg(unix)]
        let mut cmd = Command::new("sleep");
        #[cfg(unix)]
        cmd.arg("30");
        #[cfg(windows)]
        let mut cmd = Command::new("ping");
        #[cfg(windows)]
        cmd.args(["-n", "30", "127.0.0.1"]);
        let mut child = cmd.stdout(std::process::Stdio::null()).spawn().unwrap();
        let pid = child.id();
        terminate(pid).unwrap();
        kill(pid);
        let _ = child.wait();
        assert!(!process_alive(pid));
    }

    #[test]
    #[cfg(any(windows, target_os = "macos"))]
    fn secret_roundtrip() {
        let account = format!("test-{}", std::process::id());
        let service = "dev.fragua.platform-test";
        secret_set(service, &account, "Fragua test", "s3cr3t é").unwrap();
        assert_eq!(secret_get(service, &account).as_deref(), Some("s3cr3t é"));
        secret_set(service, &account, "Fragua test", "other").unwrap();
        assert_eq!(secret_get(service, &account).as_deref(), Some("other"));
        secret_delete(service, &account);
        assert_eq!(secret_get(service, &account), None);
    }

    #[test]
    #[cfg(windows)]
    fn finds_own_listener() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let found = tcp_listeners();
        assert!(found.iter().any(|(pid, p, a)| *pid == std::process::id() && *p == port && a == "127.0.0.1"), "{port} not in {found:?}");
        let me = processes().into_iter().find(|p| p.0 == std::process::id()).expect("own process listed");
        assert!(me.2.to_ascii_lowercase().ends_with(".exe"));
    }

    #[test]
    fn memory_and_processes_are_readable() {
        let (total, avail) = memory_status().expect("memory");
        assert!(total > 0 && avail <= total);
        let me = std::process::id();
        assert!(process_memory().iter().any(|(pid, _, bytes)| *pid == me && *bytes > 0));
    }

    #[test]
    #[cfg(windows)]
    fn registry_reads_uninstall_and_run_keys() {
        // The Uninstall key exists on every Windows install; reading must not fail or panic.
        let keys = registry_subkeys(Hive::LocalMachine, r"Software\Microsoft\Windows\CurrentVersion\Uninstall");
        assert!(!keys.is_empty());
        let _ = registry_values(Hive::CurrentUser, r"Software\Microsoft\Windows\CurrentVersion\Run");
    }

    #[test]
    fn volume_space_reads_the_temp_volume() {
        let (free, total) = volume_space(&std::env::temp_dir()).expect("temp volume");
        assert!(total > 0 && free <= total);
        assert!(volumes().iter().any(|v| std::env::temp_dir().starts_with(v)));
    }

    #[test]
    #[cfg(windows)]
    fn trash_moves_file_away() {
        let dir = std::env::temp_dir().join(format!("platform-trash-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("doomed file.txt");
        std::fs::write(&f, b"x").unwrap();
        trash(&f).unwrap();
        assert!(!f.exists());
        assert!(trash(&f).is_err(), "missing file is an error");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn private_file_is_writable() {
        let dir = std::env::temp_dir().join(format!("platform-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("secret");
        std::io::Write::write_all(&mut create_private_file(&p).unwrap(), b"x").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"x");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
