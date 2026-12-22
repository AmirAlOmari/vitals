//! The outside of the onion: each module makes one outside thing fit a port from `core::ports`.

pub mod files;
mod icon;
#[cfg(target_os = "linux")]
pub mod linux;
pub mod lm_studio;
pub mod nvidia;
#[cfg(windows)]
pub mod windows;

/// The adapters for the operating system this was built for.
#[cfg(target_os = "linux")]
pub use linux as os;
#[cfg(windows)]
pub use windows as os;
