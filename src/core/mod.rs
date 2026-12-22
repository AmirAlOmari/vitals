//! The inside of the onion: what Vitals knows and decides.
//!
//! Nothing in here touches an operating system, a GPU driver, LM Studio, a file or GPUI. All of
//! those are reached through the traits in [`ports`], implemented in `adapters`, and connected in
//! `main`.
//!
//! Where speed and purity pull apart, speed wins, and the spot is marked with a "PERF" comment that
//! says what a purist would have done instead.

pub mod alerts;
pub mod history;
pub mod lm;
pub mod model;
pub mod monitor;
pub mod ports;
pub mod requests;
pub mod settings;

/// Unix time in seconds.
pub fn now() -> f64 {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    t.map_or(0.0, |d| d.as_secs_f64())
}
