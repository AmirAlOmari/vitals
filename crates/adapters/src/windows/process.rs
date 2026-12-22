//! Child processes that stay out of the way.

use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::JobObjects::*;

/// Runs a console program without a console window.
pub fn quiet(c: &mut Command) -> &mut Command {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    c.creation_flags(CREATE_NO_WINDOW)
}

/// LM Studio's command line tool, where its installer puts it.
pub fn lms() -> std::path::PathBuf {
    let home = std::env::var("USERPROFILE").unwrap_or_default();
    let bundled = std::path::Path::new(&home).join(r".lmstudio\bin\lms.exe");
    if bundled.exists() { bundled } else { "lms.exe".into() }
}

/// Kills its children if this process dies for any reason.
pub struct KillOnExit(HANDLE);
unsafe impl Send for KillOnExit {}

impl KillOnExit {
    pub fn new() -> Option<Self> {
        unsafe {
            let job = CreateJobObjectW(None, None).ok()?;
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const _,
                std::mem::size_of_val(&info) as u32,
            )
            .ok()?;
            Some(Self(job))
        }
    }

    pub fn adopt(&self, child: &Child) {
        let _ = unsafe { AssignProcessToJobObject(self.0, HANDLE(child.as_raw_handle())) };
    }
}
