//! Thin safe wrapper over Windows performance counters (PDH).

use windows::Win32::System::Performance::*;
use windows::core::{HSTRING, PCWSTR};

/// Do not clamp percentages at 100. Missing from the `windows` crate.
const PDH_FMT_NOCAP100: u32 = 0x8000;

pub struct Query {
    handle: PDH_HQUERY,
    /// Reused between reads. `u64` keeps it aligned for the PDH item struct.
    buf: Vec<u64>,
}

#[derive(Clone, Copy)]
pub struct Counter(Option<PDH_HCOUNTER>);

// The handle is only ever used from the sampler thread that owns the `Query`.
unsafe impl Send for Query {}

impl Counter {
    pub const fn missing() -> Self {
        Self(None)
    }
}

impl Query {
    pub fn new() -> Option<Self> {
        let mut handle = PDH_HQUERY::default();
        let rc = unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut handle) };
        (rc == 0).then_some(Self { handle, buf: Vec::new() })
    }

    /// Adds a counter by its English path. A counter missing on this machine reads as empty.
    pub fn add(&mut self, path: &str) -> Counter {
        let mut c = PDH_HCOUNTER::default();
        let rc = unsafe { PdhAddEnglishCounterW(self.handle, &HSTRING::from(path), 0, &mut c) };
        Counter((rc == 0).then_some(c))
    }

    pub fn collect(&mut self) {
        unsafe { PdhCollectQueryData(self.handle) };
    }

    /// Calls `f(instance_name, value)` for every valid instance of a counter.
    pub fn each(&mut self, counter: Counter, mut f: impl FnMut(&str, f64)) {
        let Some(c) = counter.0 else { return };
        let fmt = PDH_FMT(PDH_FMT_DOUBLE.0 | PDH_FMT_NOCAP100);
        // Instances can appear between the sizing call and the read, so allow a few retries.
        for _ in 0..3 {
            let mut bytes = (self.buf.len() * 8) as u32;
            let mut count = 0u32;
            let ptr = self.buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
            let arg = (bytes > 0).then_some(ptr);
            let rc = unsafe { PdhGetFormattedCounterArrayW(c, fmt, &mut bytes, &mut count, arg) };
            if rc == PDH_MORE_DATA {
                self.buf.resize(bytes as usize / 8 + 512, 0);
                continue;
            }
            if rc != 0 || arg.is_none() {
                return;
            }
            let items = unsafe { std::slice::from_raw_parts(ptr, count as usize) };
            let mut name = String::new();
            for it in items {
                // 0 = valid data, 1 = new data; anything else is an error for this instance.
                if it.FmtValue.CStatus > 1 {
                    continue;
                }
                name.clear();
                let wide = unsafe { it.szName.as_wide() };
                name.extend(char::decode_utf16(wide.iter().copied()).map(|c| c.unwrap_or('?')));
                f(&name, unsafe { it.FmtValue.Anonymous.doubleValue });
            }
            return;
        }
    }

    pub fn one(&mut self, counter: Counter) -> f64 {
        let mut out = 0.0;
        self.each(counter, |_, v| out = v);
        out
    }
}

impl Drop for Query {
    fn drop(&mut self) {
        unsafe { PdhCloseQuery(self.handle) };
    }
}
