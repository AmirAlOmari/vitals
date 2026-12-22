//! Local time, written the way the user's Windows does.

use vitals_core::ports::LocalTime;
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::Globalization::*;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::core::w;

pub struct WindowsTime;

impl LocalTime for WindowsTime {
    fn clock(&self, unix: f64, seconds: bool) -> String {
        clock(unix, seconds)
    }

    fn weekday(&self, unix: f64) -> String {
        weekday(unix)
    }
}

fn local(unix: f64) -> SYSTEMTIME {
    // Windows counts 100 ns steps from 1601.
    let ticks = (unix.max(0.0) * 1e7) as u64 + 116_444_736_000_000_000;
    let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut out) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        let _ = FileTimeToSystemTime(&ft, &mut utc);
        let _ = SystemTimeToTzSpecificLocalTime(None, &utc, &mut out);
    }
    out
}

fn clock(unix: f64, seconds: bool) -> String {
    let flags = if seconds { TIME_FORMAT_FLAGS(0) } else { TIME_NOSECONDS };
    let mut buf = [0u16; 40];
    let n = unsafe { GetTimeFormatEx(None, flags, Some(&local(unix)), None, Some(&mut buf)) };
    String::from_utf16_lossy(&buf[..(n as usize).saturating_sub(1)])
}

/// Like "Tue 22".
fn weekday(unix: f64) -> String {
    let mut buf = [0u16; 40];
    let (time, format) = (local(unix), w!("ddd d"));
    let n = unsafe {
        GetDateFormatEx(None, ENUM_DATE_FORMATS_FLAGS(0), Some(&time), format, Some(&mut buf), None)
    };
    String::from_utf16_lossy(&buf[..(n as usize).saturating_sub(1)])
}
