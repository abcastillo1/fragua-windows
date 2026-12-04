//! Touch ID (or the Mac's password / Apple Watch when there's no finger reader at hand) before
//! filling, showing, copying or editing a password: `LAContext` with
//! `LAPolicyDeviceOwnerAuthentication`. Asked every time, no grace period.

#![allow(unexpected_cfgs)] // objc 0.2 macros

use std::sync::mpsc;
use std::time::Duration;

use objc::runtime::{BOOL, NO, Object};
use objc::{class, msg_send, sel, sel_impl};

#[link(name = "LocalAuthentication", kind = "framework")]
unsafe extern "C" {}

/// Biometrics, falling back to the account password.
const POLICY_DEVICE_OWNER: isize = 2;

/// Blocks until the user authenticates or cancels (call it off the main thread). `reason`
/// completes "Fragua quiere …" in the system dialog.
pub fn authenticate(reason: &str) -> bool {
    let (tx, rx) = mpsc::channel::<bool>();
    let started = objc::rc::autoreleasepool(|| unsafe {
        let ctx: *mut Object = msg_send![class!(LAContext), new];
        if ctx.is_null() {
            return false;
        }
        let mut err: *mut Object = std::ptr::null_mut();
        let can: BOOL = msg_send![ctx, canEvaluatePolicy: POLICY_DEVICE_OWNER error: &mut err];
        if can == NO {
            let _: () = msg_send![ctx, release];
            return false;
        }
        let reason = std::ffi::CString::new(reason.replace('\0', "")).unwrap_or_default();
        let ns: *mut Object = msg_send![class!(NSString), stringWithUTF8String: reason.as_ptr()];
        let tx = std::sync::Mutex::new(Some(tx));
        let reply = block::ConcreteBlock::new(move |ok: BOOL, _err: *mut Object| {
            if let Some(tx) = tx.lock().ok().and_then(|mut t| t.take()) {
                let _ = tx.send(ok != NO);
            }
        })
        .copy();
        let _: () = msg_send![ctx, evaluatePolicy: POLICY_DEVICE_OWNER localizedReason: ns reply: &*reply];
        // The context must outlive the prompt; one small leak per prompt.
        std::mem::forget(reply);
        true
    });
    started && rx.recv_timeout(Duration::from_secs(120)).unwrap_or(false)
}
