//! Windows: keep the display awake while Fragua is in front (`SetThreadExecutionState`).

#[link(name = "kernel32")]
unsafe extern "system" {
    fn SetThreadExecutionState(flags: u32) -> u32;
}

const ES_CONTINUOUS: u32 = 0x8000_0000;
const ES_DISPLAY_REQUIRED: u32 = 0x0000_0002;

#[derive(Default)]
pub struct StayAwake {
    active: bool,
}

impl StayAwake {
    pub fn set(&mut self, active: bool) {
        if active != self.active {
            let flags = if active { ES_CONTINUOUS | ES_DISPLAY_REQUIRED } else { ES_CONTINUOUS };
            // SAFETY: plain Win32 call; applies to the calling (main) thread.
            unsafe { SetThreadExecutionState(flags) };
            self.active = active;
        }
    }

    #[allow(dead_code)]
    pub fn is_active(&self) -> bool {
        self.active
    }
}

impl Drop for StayAwake {
    fn drop(&mut self) {
        self.set(false);
    }
}
