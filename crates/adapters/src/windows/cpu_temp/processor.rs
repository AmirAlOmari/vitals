//! Asks the processor for its temperature through the PawnIO driver.

use std::arch::x86_64::{__cpuid, __cpuid_count};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::IO::DeviceIoControl;
use windows::core::w;

// PawnIO only accepts these small programs with its author's signature. They run in the kernel and
// limit what can be asked to a fixed list.
const RYZEN: &[u8] = include_bytes!("../../../../../packaging/pawnio/AMDFamily17.bin");
const INTEL: &[u8] = include_bytes!("../../../../../packaging/pawnio/IntelMSR.bin");

const fn code(function: u32) -> u32 {
    (41394 << 16) | (function << 2)
}
const LOAD: u32 = code(0x821);
const EXECUTE: u32 = code(0x841);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// Every Ryzen, with how much too high it reports its temperature to spin fans up earlier.
    Ryzen {
        raised_by: f32,
    },
    Intel,
}

/// `None` for processors nobody taught this module about.
pub fn kind() -> Option<Kind> {
    let id = __cpuid(0);
    let vendor = [id.ebx, id.edx, id.ecx].map(u32::to_le_bytes).concat();
    let eax = __cpuid(1).eax;
    match &vendor[..] {
        b"AuthenticAMD" => ryzen(family(eax), &brand()),
        // Bit 6: has one sensor for the whole package.
        b"GenuineIntel" if id.eax >= 6 && __cpuid_count(6, 0).eax & 1 << 6 != 0 => {
            Some(Kind::Intel)
        }
        _ => None,
    }
}

fn family(eax: u32) -> u32 {
    let base = eax >> 8 & 0xf;
    if base == 0xf { base + (eax >> 20 & 0xff) } else { base }
}

fn brand() -> String {
    if __cpuid(0x8000_0000).eax < 0x8000_0004 {
        return String::new();
    }
    let parts = (0x8000_0002..=0x8000_0004).map(__cpuid);
    let bytes: Vec<u8> =
        parts.flat_map(|r| [r.eax, r.ebx, r.ecx, r.edx].map(u32::to_le_bytes).concat()).collect();
    String::from_utf8_lossy(&bytes).trim_end_matches('\0').trim().to_string()
}

fn ryzen(family: u32, brand: &str) -> Option<Kind> {
    // The same list as in Linux.
    let raised = [
        ("1600X", 20.0),
        ("1700X", 20.0),
        ("1800X", 20.0),
        ("2700X", 10.0),
        ("Threadripper 19", 27.0),
        ("Threadripper 29", 27.0),
    ];
    let raised_by = raised.iter().find(|(name, _)| brand.contains(name)).map_or(0.0, |r| r.1);
    (0x17..=0x1a).contains(&family).then_some(Kind::Ryzen { raised_by })
}

/// An open connection to the driver.
pub struct Processor {
    driver: HANDLE,
    kind: Kind,
    /// Where Intel processors start to slow down. Theirs is given as the distance to it.
    limit: Option<f32>,
}

pub fn driver_present() -> bool {
    open().map(|h| unsafe { CloseHandle(h) }).is_some()
}

fn open() -> Option<HANDLE> {
    let access = FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0;
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
    let path = w!(r"\\?\GLOBALROOT\Device\PawnIO");
    unsafe {
        CreateFileW(path, access, share, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None)
    }
    .ok()
}

impl Processor {
    pub fn open(kind: Kind) -> Option<Self> {
        let mut p = Self { driver: open()?, kind, limit: None };
        let module = if kind == Kind::Intel { INTEL } else { RYZEN };
        let input = Some(module.as_ptr() as *const _);
        unsafe {
            DeviceIoControl(p.driver, LOAD, input, module.len() as u32, None, 0, None, None).ok()?
        };
        if kind == Kind::Intel {
            p.limit = Some(p.ask(c"ioctl_read_msr", 0x1a2).and_then(intel_limit).unwrap_or(100.0));
        }
        Some(p)
    }

    /// The temperature and its limit.
    pub fn read(&self) -> Option<(f32, Option<f32>)> {
        let celsius = match self.kind {
            Kind::Ryzen { raised_by } => {
                ryzen_celsius(self.ask(c"ioctl_read_smn", 0x59800)?) - raised_by
            }
            Kind::Intel => intel_celsius(self.ask(c"ioctl_read_msr", 0x1b1)?, self.limit?)?,
        };
        (1.0..=125.0).contains(&celsius).then_some((celsius, self.limit))
    }

    fn ask(&self, function: &std::ffi::CStr, register: u64) -> Option<u64> {
        let mut input = [0u8; 32 + 8];
        let name = function.to_bytes();
        input[..name.len()].copy_from_slice(name);
        input[32..].copy_from_slice(&register.to_le_bytes());
        let (mut out, mut len) = (0u64, 0);
        unsafe {
            DeviceIoControl(
                self.driver,
                EXECUTE,
                Some(input.as_ptr() as *const _),
                input.len() as u32,
                Some(&mut out as *mut u64 as *mut _),
                8,
                Some(&mut len),
                None,
            )
        }
        .ok()?;
        (len == 8).then_some(out)
    }
}

impl Drop for Processor {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.driver) };
    }
}

fn ryzen_celsius(register: u64) -> f32 {
    let celsius = (register as u32 >> 21) as f32 * 0.125;
    // Either mark means that the scale starts at -49 °C.
    let shifted = register & 0x80000 != 0 || register & 0x30000 == 0x30000;
    if shifted { celsius - 49.0 } else { celsius }
}

fn intel_limit(register: u64) -> Option<f32> {
    let limit = (register >> 16 & 0xff) as f32;
    (60.0..=120.0).contains(&limit).then_some(limit)
}

fn intel_celsius(register: u64, limit: f32) -> Option<f32> {
    let valid = register & 0x8000_0000 != 0;
    valid.then_some(limit - (register >> 16 & 0x7f) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_registers() {
        assert_eq!(ryzen_celsius(488 << 21), 61.0);
        assert_eq!(ryzen_celsius((880 << 21) | 0x80000), 61.0);
        assert_eq!(ryzen_celsius((880 << 21) | 0x30000), 61.0);
        assert_eq!(intel_limit(100 << 16), Some(100.0));
        assert_eq!(intel_limit(0), None);
        assert_eq!(intel_celsius(0x8000_0000 | 38 << 16, 100.0), Some(62.0));
        assert_eq!(intel_celsius(38 << 16, 100.0), None);
    }

    #[test]
    fn knows_processors() {
        let normal = Some(Kind::Ryzen { raised_by: 0.0 });
        assert_eq!(ryzen(0x19, "AMD Ryzen 7 5800X 8-Core Processor"), normal);
        assert_eq!(ryzen(0x17, "AMD Ryzen 7 2700X"), Some(Kind::Ryzen { raised_by: 10.0 }));
        assert_eq!(ryzen(0x15, "AMD FX-8350"), None);
        assert_eq!(family(0x00a2_0f10), 0x19);
        assert_eq!(family(0x000b_0671), 6);
    }
}
