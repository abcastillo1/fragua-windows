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

/// Windows has no "foreground process group" for a console: the closest equivalent is the
/// most deeply nested descendant of the shell (`powershell` → `node` → `claude`), newest first
/// on ties. Console hosts (`conhost`, `OpenConsole`) are skipped. Returns its pid and exe path.
#[cfg(windows)]
pub fn deepest_descendant(root: u32) -> Option<(u32, std::path::PathBuf)> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};

    let mut procs: Vec<(u32, u32, String)> = Vec::new(); // (pid, parent, exe name)
    // SAFETY: snapshot handle checked and closed; entry has dwSize set as the API requires.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return None;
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

/// The user's home folder (`$HOME` on Unix, the profile folder on Windows, where `HOME` is
/// usually unset when the app is opened from Explorer).
pub fn home_dir() -> std::path::PathBuf {
    #[allow(deprecated)] // Correct on every platform since Rust 1.86.
    std::env::home_dir().unwrap_or_default()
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
