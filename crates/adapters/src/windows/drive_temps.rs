//! Drive temperatures. Windows passes them on without admin rights.

use vitals_core::model::{Part, Temp};
use vitals_core::ports::TemperatureProbe;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::*;
use windows::core::HSTRING;

/// Readings between two questions to the drives.
const EVERY: u64 = 10;

#[derive(Default)]
pub struct DriveTemps {
    last: Vec<Temp>,
    round: u64,
}

impl TemperatureProbe for DriveTemps {
    fn read(&mut self, out: &mut Vec<Temp>) {
        // PERF: a pure version would ask every time. But each question interrupts the drive, whose
        // temperature changes slowly, so in between the last answers are repeated.
        if self.round.is_multiple_of(EVERY) {
            // The numbers can have gaps after a drive was removed.
            self.last = (0..16).filter_map(temp_of).collect();
        }
        self.round += 1;
        out.extend_from_slice(&self.last);
    }
}

fn temp_of(n: u32) -> Option<Temp> {
    let drive = Drive::open(n)?;
    let (celsius, limit) = temperature(&drive.ask(StorageDeviceTemperatureProperty)?)?;
    let model = drive.ask(StorageDeviceProperty).and_then(|a| model(&a));
    let name = model.unwrap_or_else(|| format!("Disk {n}"));
    Some(Temp { name, part: Part::Drive, celsius, limit })
}

struct Drive(HANDLE);

impl Drive {
    fn open(n: u32) -> Option<Self> {
        let path = HSTRING::from(format!(r"\\.\PhysicalDrive{n}"));
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
        // Without any access to its contents, which is what makes this work for everyone.
        let flags = FILE_FLAGS_AND_ATTRIBUTES(0);
        unsafe { CreateFileW(&path, 0, share, None, OPEN_EXISTING, flags, None) }.ok().map(Self)
    }

    fn ask(&self, property: STORAGE_PROPERTY_ID) -> Option<Vec<u8>> {
        let query = STORAGE_PROPERTY_QUERY {
            PropertyId: property,
            QueryType: PropertyStandardQuery,
            ..Default::default()
        };
        let mut answer = vec![0u8; 1024];
        let mut len = 0;
        unsafe {
            DeviceIoControl(
                self.0,
                IOCTL_STORAGE_QUERY_PROPERTY,
                Some(&query as *const _ as *const _),
                std::mem::size_of_val(&query) as u32,
                Some(answer.as_mut_ptr() as *mut _),
                answer.len() as u32,
                Some(&mut len),
                None,
            )
        }
        .ok()?;
        answer.truncate(len as usize);
        Some(answer)
    }
}

impl Drop for Drive {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// The main temperature and the one the maker warns at, from a
/// `STORAGE_TEMPERATURE_DATA_DESCRIPTOR`.
fn temperature(answer: &[u8]) -> Option<(f32, Option<f32>)> {
    let short = |at: usize| Some(i16::from_le_bytes(answer.get(at..at + 2)?.try_into().ok()?));
    let (critical, warning, sensors) = (short(8)?, short(10)?, short(12)?);
    // The first sensor is the drive's own summary of the others.
    let celsius = short(24 + 2).filter(|_| sensors > 0)?;
    let limit = [warning, critical].into_iter().find(|v| (40..130).contains(v));
    (1..=125).contains(&celsius).then(|| (celsius.into(), limit.map(f32::from)))
}

/// The product name from a `STORAGE_DEVICE_DESCRIPTOR`.
fn model(answer: &[u8]) -> Option<String> {
    let at = u32::from_le_bytes(answer.get(16..20)?.try_into().ok()?) as usize;
    let text = answer.get(at..).filter(|_| at > 0)?.split(|b| *b == 0).next()?;
    let name = String::from_utf8_lossy(text).trim().to_string();
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_answers() {
        let mut a = vec![0u8; 40];
        a[8..14].copy_from_slice(&[85, 0, 82, 0, 1, 0]);
        a[26] = 41;
        assert_eq!(temperature(&a), Some((41.0, Some(82.0))));
        a[8..12].copy_from_slice(&[0, 0x80, 0, 0x80]);
        assert_eq!(temperature(&a), Some((41.0, None)), "limits the drive doesn't know");
        a[12] = 0;
        assert_eq!(temperature(&a), None, "no sensor");
        assert_eq!(temperature(&a[..20]), None);

        let mut d = vec![0u8; 24];
        d[16] = 24;
        d.extend(b"Fast SSD 2TB   \0junk");
        assert_eq!(model(&d).as_deref(), Some("Fast SSD 2TB"));
        d[16] = 0;
        assert_eq!(model(&d), None);
    }
}
