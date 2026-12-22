//! Child processes that stay out of the way.

use std::os::unix::process::CommandExt;
use std::process::{Child, Command};

/// Makes the child end when the thread that started it does, however that happens.
///
/// Callers either wait for the child or start it from a thread that lives as long as Vitals.
pub fn quiet(c: &mut Command) -> &mut Command {
    let parent = std::process::id();
    // Only calls that are allowed between fork and exec.
    unsafe {
        c.pre_exec(move || {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            // Vitals may have ended before the line above.
            if libc::getppid() as u32 != parent {
                return Err(std::io::ErrorKind::BrokenPipe.into());
            }
            Ok(())
        })
    }
}

/// LM Studio's command line tool, where its installer puts it.
pub fn lms() -> std::path::PathBuf {
    let bundled = super::home().join(".lmstudio/bin/lms");
    if bundled.exists() { bundled } else { "lms".into() }
}

/// On Linux [`quiet`] already takes care of this.
pub struct KillOnExit;

impl KillOnExit {
    pub fn new() -> Option<Self> {
        Some(Self)
    }

    pub fn adopt(&self, _: &Child) {}
}
