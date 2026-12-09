//! OS integration: monitors, windows, capture exclusion, clipboard, remote-viewer detection.
//! Each OS module exposes the same functions; the rest of the app only talks to `platform::`.

#[cfg(windows)]
#[path = "win.rs"]
mod imp;

#[cfg(target_os = "macos")]
#[path = "mac.rs"]
mod imp;

pub use imp::*;
