//! The processor's temperature, for those who opt in.
//!
//! Windows only lets a kernel driver read it, and only administrators may talk to that driver. So
//! that Vitals itself never needs admin rights, a small service does the reading:
//!
//! ```text
//! Vitals (user) <- shared memory, read-only <- service (system) <- PawnIO driver <- processor
//! ```
//!
//! The service takes no input from anyone, so there is nothing to attack it with. [`setup`] adds
//! and removes it, which is the only moment Windows asks for admin rights.

mod processor;
mod service;
mod setup;
mod shared;

pub use setup::Helper;
pub use shared::Reader;

/// Handles the ways Vitals starts itself with admin rights. `None` for a normal start.
pub fn run_as_helper() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).take(2).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [service::ARG] => Some(service::run()),
        [setup::ARG, "add"] => Some(setup::add() as i32),
        [setup::ARG, "remove"] => Some(setup::remove() as i32),
        _ => None,
    }
}
