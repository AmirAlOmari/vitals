//! The few bytes the service shares with everyone who is signed in.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use vitals_core::model::{Part, Temp};
use vitals_core::ports::TemperatureProbe;
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::Foundation::{HLOCAL, INVALID_HANDLE_VALUE, LocalFree};
use windows::Win32::Security::Authorization::*;
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::System::Memory::*;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::core::{HSTRING, PCWSTR};

/// Only services and administrators can create names under `Global`, so nobody can pose as it.
pub const NAME: &str = r"Global\VitalsCpuTemperature";
/// Changes whenever the layout does, because an old service may still run after an update.
const MARK: u32 = u32::from_le_bytes(*b"VCT1");
/// A reading older than this is worthless.
const STALE_S: u32 = 10;

/// Each field is written at once, and it doesn't matter if they are a second apart.
#[repr(C)]
struct Layout {
    mark: AtomicU32,
    /// Seconds since Windows started.
    at: AtomicU32,
    /// `f32`s. 0 for none.
    celsius: AtomicU32,
    limit: AtomicU32,
}

fn now() -> u32 {
    (unsafe { GetTickCount64() } / 1000) as u32
}

struct Memory {
    handle: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
}

impl Memory {
    fn map(handle: HANDLE, access: FILE_MAP) -> Option<Self> {
        let view = unsafe { MapViewOfFile(handle, access, 0, 0, size_of::<Layout>()) };
        let m = Self { handle, view };
        (!m.view.Value.is_null()).then_some(m)
    }

    fn layout(&self) -> &Layout {
        // Always at least a page, aligned to one, and any bytes are valid numbers.
        unsafe { &*(self.view.Value as *const Layout) }
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        unsafe {
            if !self.view.Value.is_null() {
                let _ = UnmapViewOfFile(self.view);
            }
            let _ = CloseHandle(self.handle);
        }
    }
}

/// Calls `f` with access rules written as an SDDL text.
pub fn with_rules<T>(sddl: &str, f: impl FnOnce(&SECURITY_ATTRIBUTES) -> T) -> Option<T> {
    let mut rules = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &HSTRING::from(sddl),
            SDDL_REVISION_1,
            &mut rules,
            None,
        )
        .ok()?;
        let out = f(&SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: rules.0,
            bInheritHandle: false.into(),
        });
        LocalFree(Some(HLOCAL(rules.0)));
        Some(out)
    }
}

/// The service's end.
pub struct Writer(Memory);

impl Writer {
    pub fn new(name: &str) -> Option<Self> {
        // Everything for the system and whoever made it, reading for those who are signed in.
        let sddl = "D:P(A;;GA;;;SY)(A;;GA;;;OW)(A;;GR;;;AU)";
        let name = HSTRING::from(name);
        let size = size_of::<Layout>() as u32;
        let handle = with_rules(sddl, |rules| unsafe {
            let h = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                Some(rules),
                PAGE_READWRITE,
                0,
                size,
                PCWSTR(name.as_ptr()),
            )
            .ok()?;
            // Someone else's memory would have someone else's rules.
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(h);
                return None;
            }
            Some(h)
        })??;
        Memory::map(handle, FILE_MAP_WRITE).map(Self)
    }

    pub fn write(&self, celsius: f32, limit: Option<f32>) {
        let l = self.0.layout();
        l.celsius.store(celsius.to_bits(), Relaxed);
        l.limit.store(limit.unwrap_or(0.0).to_bits(), Relaxed);
        l.at.store(now(), Relaxed);
        l.mark.store(MARK, Relaxed);
    }
}

impl Drop for Writer {
    /// So that the last reading doesn't stay on screen until it is stale.
    fn drop(&mut self) {
        self.0.layout().mark.store(0, Relaxed);
    }
}

/// Vitals' end. Finds nothing as long as the service isn't there.
pub struct Reader {
    name: HSTRING,
    memory: Option<Memory>,
}

impl Default for Reader {
    fn default() -> Self {
        Self::named(NAME)
    }
}

impl Reader {
    fn named(name: &str) -> Self {
        Self { name: name.into(), memory: None }
    }

    fn get(&mut self, now: u32) -> Option<(f32, Option<f32>)> {
        if self.memory.is_none() {
            let name = PCWSTR(self.name.as_ptr());
            let handle = unsafe { OpenFileMappingW(FILE_MAP_READ.0, false, name) }.ok()?;
            self.memory = Memory::map(handle, FILE_MAP_READ);
        }
        let l = self.memory.as_ref()?.layout();
        if l.mark.load(Relaxed) != MARK || now.wrapping_sub(l.at.load(Relaxed)) > STALE_S {
            // Holding on to it would keep a stopped service from making a new one.
            self.memory = None;
            return None;
        }
        let limit = f32::from_bits(l.limit.load(Relaxed));
        Some((f32::from_bits(l.celsius.load(Relaxed)), (limit > 0.0).then_some(limit)))
    }
}

impl TemperatureProbe for Reader {
    fn read(&mut self, out: &mut Vec<Temp>) {
        if let Some((celsius, limit)) = self.get(now()) {
            out.push(Temp { name: "CPU".into(), part: Part::Cpu, celsius, limit });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passes_readings_on_until_they_are_stale() {
        let name = format!(r"Local\VitalsTest{}", std::process::id());
        let mut r = Reader::named(&name);
        assert_eq!(r.get(now()), None, "no service");
        let w = Writer::new(&name).unwrap();
        assert!(Writer::new(&name).is_none(), "taken");
        assert_eq!(r.get(now()), None, "nothing written yet");
        w.write(61.5, None);
        assert_eq!(r.get(now()), Some((61.5, None)));
        w.write(62.0, Some(100.0));
        assert_eq!(r.get(now()), Some((62.0, Some(100.0))));
        assert_eq!(r.get(now() + STALE_S + 2), None);
        assert_eq!(r.get(now()), Some((62.0, Some(100.0))));
        drop(w);
        assert_eq!(r.get(now()), None, "gone at once");
        assert!(Writer::new(&name).is_some(), "so a new service can start");
    }
}
