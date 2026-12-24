//! Local time, written the way the user's system does.

use std::ffi::{CStr, CString};
use vitals_core::ports::LocalTime;

pub struct LinuxTime {
    twelve_hours: bool,
}

impl LinuxTime {
    /// Call before other threads use the C library's language settings.
    pub fn new() -> Self {
        let format = unsafe {
            libc::setlocale(libc::LC_TIME, c"".as_ptr());
            let f = libc::nl_langinfo(libc::T_FMT);
            if f.is_null() { String::new() } else { CStr::from_ptr(f).to_string_lossy().into() }
        };
        Self { twelve_hours: ["%r", "%I", "%l", "%p"].iter().any(|p| format.contains(p)) }
    }
}

fn write(unix: f64, format: &str) -> String {
    let time = unix as libc::time_t;
    let format = CString::new(format).unwrap_or_default();
    let mut buf = [0u8; 80];
    unsafe {
        let mut local = std::mem::zeroed();
        libc::localtime_r(&time, &mut local);
        let n = libc::strftime(buf.as_mut_ptr().cast(), buf.len(), format.as_ptr(), &local);
        String::from_utf8_lossy(&buf[..n]).into()
    }
}

impl LocalTime for LinuxTime {
    fn clock(&self, unix: f64, seconds: bool) -> String {
        write(
            unix,
            match (self.twelve_hours, seconds) {
                (true, true) => "%-I:%M:%S %p",
                (true, false) => "%-I:%M %p",
                (false, true) => "%H:%M:%S",
                (false, false) => "%H:%M",
            },
        )
    }

    fn weekday(&self, unix: f64) -> String {
        write(unix, "%a %-d")
    }

    fn date(&self, unix: f64) -> String {
        write(unix, "%-d %b")
    }
}
