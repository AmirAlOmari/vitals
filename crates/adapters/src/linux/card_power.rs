//! Whether a graphics card is switched off, without waking it.

use crate::nvidia::Power;
use std::path::{Path, PathBuf};

pub struct CardPower(PathBuf);

impl CardPower {
    /// The place on the PCI bus: domain, bus and device.
    pub fn new(place: (u32, u32, u32)) -> Self {
        Self::under(Path::new("/sys"), place)
    }

    fn under(sys: &Path, (domain, bus, device): (u32, u32, u32)) -> Self {
        let name = format!("{domain:04x}:{bus:02x}:{device:02x}.0");
        Self(sys.join("bus/pci/devices").join(name).join("power"))
    }

    pub fn now(&self) -> Power {
        let text = |file| std::fs::read_to_string(self.0.join(file)).unwrap_or_default();
        // Desktops say "on", which means that it never sleeps.
        if text("control").trim() != "auto" {
            Power::AlwaysOn
        } else if text("runtime_status").trim() == "suspended" {
            Power::Off
        } else {
            Power::On
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_kernel_says() {
        let sys = std::env::temp_dir().join(format!("vitals-card-power-{}", std::process::id()));
        let folder = sys.join("bus/pci/devices/0000:c1:00.0/power");
        let card = CardPower::under(&sys, (0, 0xc1, 0));
        assert_eq!(card.now(), Power::AlwaysOn);
        std::fs::create_dir_all(&folder).unwrap();
        for (control, status, expected) in [
            ("on\n", "active\n", Power::AlwaysOn),
            ("auto\n", "active\n", Power::On),
            ("auto\n", "suspended\n", Power::Off),
        ] {
            std::fs::write(folder.join("control"), control).unwrap();
            std::fs::write(folder.join("runtime_status"), status).unwrap();
            assert_eq!(card.now(), expected);
        }
        std::fs::remove_dir_all(sys).unwrap();
    }
}
