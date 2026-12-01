//! Non-macOS stand-in for `power.rs` (IOKit power assertion). TODO Windows: SetThreadExecutionState.

#[derive(Default)]
pub struct StayAwake;

impl StayAwake {
    pub fn set(&mut self, _active: bool) {}
}
