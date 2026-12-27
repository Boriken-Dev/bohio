//! What differs by system: how the lock of the store is seen and how the system is asked to open it, and whether a
//! call is bounded in time.
//!
//! Windows and the macOS Keychain are the plain case; the Secret Service has a bus to ask first.

#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
mod linux;
#[cfg(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
pub(crate) use linux::Native;

#[cfg(not(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
)))]
mod other;
#[cfg(not(all(
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
)))]
pub(crate) use other::Native;
