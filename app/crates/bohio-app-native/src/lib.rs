//! The one native file the app ships. It exports the C surfaces of guatiao and of its forms, which the app's Dart
//! packages call, and offers the core as a provider.

#[cfg(target_os = "android")]
mod android;

// Named so that its C surface is in the file.
use guatiao_intake as _;

guatiao::providers!(batey_core::CoreProvider);
