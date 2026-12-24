//! Whether a graphics card is switched off, without waking it.

use crate::nvidia::Power;
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Devices::Properties::*;
use windows::Win32::Foundation::DEVPROPKEY;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::core::{PCWSTR, w};

/// The device node of the card, if it is one that switches itself off.
pub struct CardPower(Option<u32>);

impl CardPower {
    /// The place on the PCI bus: domain, bus and device.
    pub fn new((_, bus, _): (u32, u32, u32)) -> Self {
        Self(has_battery().then(|| nvidia_card(bus)).flatten())
    }

    pub fn now(&self) -> Power {
        // Windows remembers the state, so this doesn't reach the card.
        match self.0.and_then(power_state) {
            None => Power::AlwaysOn,
            Some(1) => Power::On, // D0. The others are D1 to D3.
            Some(_) => Power::Off,
        }
    }
}

/// Only laptops switch their card off.
fn has_battery() -> bool {
    const NO_BATTERY: u8 = 128;
    const UNKNOWN: u8 = 255;
    let mut s = SYSTEM_POWER_STATUS::default();
    let known = unsafe { GetSystemPowerStatus(&mut s) }.is_ok() && s.BatteryFlag != UNKNOWN;
    known && s.BatteryFlag & NO_BATTERY == 0
}

fn nvidia_card(bus: u32) -> Option<u32> {
    // Everything Windows calls a display adapter.
    let class = w!("{4d36e968-e325-11ce-bfc1-08002be10318}");
    let flags = CM_GETIDLIST_FILTER_CLASS | CM_GETIDLIST_FILTER_PRESENT;
    let mut names = Vec::new();
    unsafe {
        let mut len = 0;
        if CM_Get_Device_ID_List_SizeW(&mut len, class, flags) != CR_SUCCESS {
            return None;
        }
        names.resize(len as usize, 0u16);
        if CM_Get_Device_ID_ListW(class, &mut names, flags) != CR_SUCCESS {
            return None;
        }
    }
    let nodes = names.split_inclusive(|c| *c == 0).filter_map(|name| {
        let is_nvidia = String::from_utf16_lossy(name).to_uppercase().starts_with("PCI\\VEN_10DE");
        let mut node = 0;
        let name = PCWSTR(name.as_ptr());
        let found = is_nvidia
            && unsafe { CM_Locate_DevNodeW(&mut node, name, CM_LOCATE_DEVNODE_NORMAL) }
                == CR_SUCCESS;
        found.then_some(node)
    });
    nodes.into_iter().find(|n| number(*n, &DEVPKEY_Device_BusNumber, 0) == Some(bus))
}

/// 1 to 4 for D0 to D3.
fn power_state(node: u32) -> Option<u32> {
    // In a `CM_POWER_DATA`, the size comes first and then the last known state.
    number(node, &DEVPKEY_Device_PowerData, 4).filter(|state| *state > 0)
}

/// One number out of a property of a device.
fn number(node: u32, key: &DEVPROPKEY, at: usize) -> Option<u32> {
    let mut answer = [0u8; 128];
    let (mut kind, mut len) = (DEVPROPTYPE::default(), answer.len() as u32);
    let buffer = Some(answer.as_mut_ptr());
    let result = unsafe { CM_Get_DevNode_PropertyW(node, key, &mut kind, buffer, &mut len, 0) };
    let bytes = answer.get(at..at + 4).filter(|_| at + 4 <= len as usize)?;
    (result == CR_SUCCESS).then(|| u32::from_le_bytes(bytes.try_into().unwrap()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_in_use_is_on() {
        // Only says something where there is such a card, which build machines don't have.
        for node in (0..=255).filter_map(nvidia_card) {
            assert!(matches!(power_state(node), Some(1..=4)));
        }
    }
}
