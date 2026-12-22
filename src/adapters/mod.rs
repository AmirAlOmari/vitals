//! The outside of the onion: each module makes one outside thing fit a port from `core::ports`.

pub mod files;
pub mod lm_studio;
pub mod nvidia;
#[cfg(windows)]
pub mod windows;

/// The adapters for the operating system this was built for.
#[cfg(windows)]
pub use windows as os;
