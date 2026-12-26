#![cfg(any(target_os = "linux", target_os = "freebsd"))]
mod linux;

pub use linux::{current_platform, linux_platform};

/// Hubert patch: the xkb keycode of the key event being dispatched (0 if
/// none yet). Keycodes name physical key positions; evdev scancode =
/// keycode - 8. Read it while handling the key event.
pub fn last_key_code() -> u32 {
    linux::LAST_KEY_CODE.load(std::sync::atomic::Ordering::Relaxed)
}
