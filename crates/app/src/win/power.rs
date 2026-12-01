//! Windows version of `power.rs`: keep the display (and so the system) awake while the app
//! is frontmost, with `SetThreadExecutionState`. The request belongs to the calling thread, so
//! it must be set and cleared from the same one (the UI thread).

use windows_sys::Win32::System::Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState};

#[derive(Default)]
pub struct StayAwake {
    active: bool,
}

impl StayAwake {
    pub fn set(&mut self, active: bool) {
        if active == self.active {
            return;
        }
        let flags = if active { ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS };
        // SAFETY: plain Win32 call; returns 0 on failure.
        if unsafe { SetThreadExecutionState(flags) } != 0 {
            self.active = active;
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_active(&self) -> bool {
        self.active
    }
}

impl Drop for StayAwake {
    fn drop(&mut self) {
        self.set(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggles() {
        let mut s = StayAwake::default();
        s.set(true);
        assert!(s.is_active());
        s.set(false);
        assert!(!s.is_active());
    }
}
