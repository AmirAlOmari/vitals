//! The inside of the onion: what Vitals knows and decides.
//!
//! Nothing in here touches an operating system, a GPU driver, LM Studio, a file or a user
//! interface. The first four are reached through the traits in [`ports`], which the crate
//! `vitals-adapters` implements. User interfaces are crates of their own that drive a
//! [`session::Session`]. Each one's `main` connects the parts.
//!
//! Where speed and purity pull apart, speed wins, and the spot is marked with a "PERF" comment that
//! says what a purist would have done instead.

pub mod alerts;
pub mod format;
pub mod history;
pub mod insight;
pub mod lm;
pub mod metrics;
pub mod model;
pub mod monitor;
pub mod ports;
pub mod requests;
pub mod sampler;
pub mod session;
pub mod settings;
pub mod timeline;
pub mod updates;

/// The number of the release on GitHub, which its workflow passes in when it builds one.
pub const VERSION: &str = match option_env!("VITALS_VERSION") {
    Some(number) => number,
    None => concat!(env!("CARGO_PKG_VERSION"), "-local"),
};

/// Unix time in seconds.
pub fn now() -> f64 {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    t.map_or(0.0, |d| d.as_secs_f64())
}
