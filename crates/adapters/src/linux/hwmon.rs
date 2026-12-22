//! Temperatures from every sensor the kernel knows, under `/sys/class/hwmon`.
//!
//! Each chip has its own idea of names and usefulness, so [`describe`] knows the common ones. Bare
//! motherboard chips are the worst: inputs that aren't connected still report something.

use std::fs;
use std::path::{Path, PathBuf};
use vitals_core::model::{Part, Temp};
use vitals_core::ports::TemperatureProbe;

/// Readings between two looks for new sensors, such as an external drive.
const SEARCH_EVERY: u64 = 60;
/// Readings between two questions to a drive.
const DRIVES_EVERY: u64 = 10;

pub struct Hwmon {
    root: PathBuf,
    /// The PCI address of the AMD card whose main temperature is already shown with the GPU.
    shown_card: Option<String>,
    sensors: Vec<Sensor>,
    round: u64,
}

struct Sensor {
    input: PathBuf,
    /// Says whether an AMD card is asleep, which asking for its temperature would end.
    sleep: Option<PathBuf>,
    temp: Temp,
}

impl Hwmon {
    /// `sys` is `/sys`, except in tests.
    pub fn new(sys: &Path, shown_card: Option<String>) -> Self {
        let root = sys.join("class/hwmon");
        Self { root, shown_card, sensors: Vec::new(), round: 0 }
    }

    fn search(&mut self) {
        self.sensors.clear();
        let mut chips: Vec<PathBuf> =
            fs::read_dir(&self.root).into_iter().flatten().flatten().map(|e| e.path()).collect();
        chips.sort();
        let mut modules = 0;
        for chip in chips {
            let driver = text(&chip.join("name")).unwrap_or_default();
            if matches!(driver.as_str(), "jc42" | "spd5118") {
                modules += 1;
            }
            let own_card = driver == "amdgpu" && self.is_shown(&chip);
            let mut inputs: Vec<(u32, String)> = (1..=32)
                .filter(|n| chip.join(format!("temp{n}_input")).exists())
                .map(|n| (n, text(&chip.join(format!("temp{n}_label"))).unwrap_or_default()))
                .collect();
            // Some Ryzens report a raised value for the fans as well as the true one.
            if inputs.iter().any(|(_, l)| l == "Tdie") {
                inputs.retain(|(_, l)| l != "Tctl");
            }
            let several = inputs.len() > 1;
            for (n, label) in inputs {
                let Some((part, mut name)) = describe(&driver, &label, own_card) else { continue };
                match part {
                    Part::Drive => {
                        let Some(model) = drive(&chip) else { continue };
                        name = model;
                    }
                    Part::Ram => name = format!("{name} {modules}"),
                    Part::Other if label.is_empty() && several => name = format!("{name} {n}"),
                    _ => {}
                }
                // "max" is where the maker starts to warn. "crit" is where damage or a shutdown
                // threatens. Unset ones hold nonsense such as 0 or 65261.
                let limit = ["max", "crit"].iter().find_map(|kind| {
                    let v = degrees(&chip.join(format!("temp{n}_{kind}")))?;
                    (40.0..130.0).contains(&v).then_some(v)
                });
                self.sensors.push(Sensor {
                    input: chip.join(format!("temp{n}_input")),
                    sleep: (driver == "amdgpu").then(|| chip.join("device/power/runtime_status")),
                    temp: Temp { name, part, celsius: 0.0, limit },
                });
            }
        }
    }

    fn is_shown(&self, chip: &Path) -> bool {
        let device = fs::canonicalize(chip.join("device")).ok();
        let address = device.as_ref().and_then(|d| d.file_name()).map(|n| n.to_string_lossy());
        address.is_some() && address.as_deref() == self.shown_card.as_deref()
    }
}

impl TemperatureProbe for Hwmon {
    fn read(&mut self, out: &mut Vec<Temp>) {
        let searched = self.round % SEARCH_EVERY == 0;
        if searched {
            self.search();
        }
        // PERF: a pure version would treat all sensors alike. But a drive is interrupted for each
        // question and changes temperature slowly, so it is asked less often and its last answer
        // repeated. The others are only a register away.
        let ask_drives = searched || self.round % DRIVES_EVERY == 0;
        for s in &mut self.sensors {
            if s.sleep.as_ref().and_then(|p| text(p)).as_deref() == Some("suspended") {
                continue;
            }
            if s.temp.part != Part::Drive || ask_drives {
                s.temp.celsius = degrees(&s.input).unwrap_or(0.0);
            }
            // Inputs without a sensor report 0, or values far beyond what the chip survives.
            if (1.0..=125.0).contains(&s.temp.celsius) {
                out.push(s.temp.clone());
            }
        }
        self.round += 1;
    }
}

fn text(path: &Path) -> Option<String> {
    Some(fs::read_to_string(path).ok()?.trim().to_string())
}

fn degrees(path: &Path) -> Option<f32> {
    Some(text(path)?.parse::<f32>().ok()? / 1000.0)
}

/// What a sensor belongs to and what to call it. `None` for those that only repeat others or mean
/// nothing without the board's plans.
fn describe(driver: &str, label: &str, shown_card: bool) -> Option<(Part, String)> {
    let named = |part, name: &str| Some((part, name.to_string()));
    let is = |prefixes: &[&str]| prefixes.iter().any(|p| driver.starts_with(p));
    match driver {
        "k10temp" | "zenpower" => match label {
            "" | "Tctl" | "Tdie" => named(Part::Cpu, "CPU"),
            _ => {
                let chiplet = label.strip_prefix("Tccd")?;
                Some((Part::Cpu, format!("CPU chiplet {chiplet}")))
            }
        },
        // The single cores follow, but the package is what the limits are about.
        "coretemp" if label.starts_with("Package") => named(Part::Cpu, "CPU"),
        "coretemp" => None,
        "cpu_thermal" => named(Part::Cpu, "CPU"),
        "nvme" if !matches!(label, "" | "Composite") => None,
        "nvme" | "drivetemp" => named(Part::Drive, ""),
        "amdgpu" => match (label, shown_card) {
            ("" | "edge", true) => None,
            ("" | "edge", false) => named(Part::Gpu, "AMD GPU"),
            ("junction", true) => named(Part::GpuSpot, "GPU hot spot"),
            ("mem", true) => named(Part::GpuSpot, "GPU memory"),
            ("junction", false) => named(Part::GpuSpot, "AMD GPU hot spot"),
            ("mem", false) => named(Part::GpuSpot, "AMD GPU memory"),
            _ => None,
        },
        "jc42" | "spd5118" => named(Part::Ram, "RAM module"),
        "acpitz" => named(Part::Other, "Motherboard (ACPI)"),
        // Boards by many makers. The other inputs depend on how each one is wired.
        _ if is(&["nct6", "nct7"]) => {
            (label == "SYSTIN").then(|| (Part::Other, "Motherboard".into()))
        }
        _ if is(&["it8", "gigabyte_wmi", "asus", "f718"]) => match label {
            "" => named(Part::Other, "Motherboard"),
            _ => named(Part::Other, label),
        },
        _ if is(&["iwlwifi", "mt76", "mt79", "ath1", "rtw"]) => named(Part::Other, "Wi-Fi"),
        _ if is(&["r8169", "igc", "ixgbe", "atlantic", "bnxt"]) => {
            named(Part::Other, "Network card")
        }
        _ if label.is_empty() => named(Part::Other, driver),
        _ => Some((Part::Other, format!("{driver} {label}"))),
    }
}

/// The model of the drive a chip belongs to.
fn drive(chip: &Path) -> Option<String> {
    let device = chip.join("device");
    // SATA drives list their disk under "block". An NVMe controller holds it directly.
    let folder = Some(device.join("block")).filter(|b| b.exists()).unwrap_or(device.clone());
    let disk = fs::read_dir(folder).ok()?.flatten().find_map(|e| {
        let name = e.file_name().into_string().ok()?;
        // Not the hidden paths of drives with several, like "nvme0c0n1".
        let is_disk = name.starts_with("sd")
            || name.strip_prefix("nvme").is_some_and(|n| n.contains('n') && !n.contains('c'));
        is_disk.then_some(name)
    })?;
    let model = text(&device.join("model")).filter(|m| !m.is_empty());
    Some(model.unwrap_or(disk))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tree(PathBuf);
    impl Tree {
        fn put(&self, path: &str, content: &str) {
            let p = self.0.join("class/hwmon").join(path);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, content).unwrap();
        }
    }
    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn names_common_chips_and_drops_dead_inputs() {
        let t = Tree(std::env::temp_dir().join(format!("vitals-hwmon-{}", std::process::id())));
        let chip = |n: u32, name: &str, inputs: &[(u32, &str, &str)]| {
            t.put(&format!("hwmon{n}/name"), name);
            for (i, label, value) in inputs {
                t.put(&format!("hwmon{n}/temp{i}_input"), value);
                if !label.is_empty() {
                    t.put(&format!("hwmon{n}/temp{i}_label"), label);
                }
            }
        };
        chip(0, "k10temp", &[(1, "Tctl", "71000"), (2, "Tdie", "61000"), (3, "Tccd1", "60500")]);
        chip(1, "nvme", &[(1, "Composite", "41850"), (2, "Sensor 1", "50000")]);
        t.put("hwmon1/temp1_max", "81850");
        t.put("hwmon1/device/model", "Fast SSD 2TB  ");
        t.put("hwmon1/device/nvme0c0n1/size", "1");
        t.put("hwmon1/device/nvme0n1/size", "1");
        chip(2, "nct6798", &[(1, "SYSTIN", "33000"), (2, "AUXTIN0", "90000")]);
        chip(3, "gigabyte_wmi", &[(1, "", "30000"), (2, "", "0"), (3, "", "-55000")]);
        chip(4, "spd5118", &[(1, "", "44000")]);
        chip(5, "spd5118", &[(1, "", "45000")]);
        chip(6, "amdgpu", &[(1, "edge", "50000"), (2, "junction", "58000")]);
        chip(7, "drivetemp", &[(1, "", "36000")]);
        t.put("hwmon7/temp1_max", "0");
        t.put("hwmon7/device/block/sda/size", "1");

        let mut probe = Hwmon::new(&t.0, None);
        let mut out = Vec::new();
        probe.read(&mut out);
        let got: Vec<_> = out.iter().map(|t| (t.name.as_str(), t.celsius)).collect();
        assert_eq!(
            got,
            [
                ("CPU", 61.0),
                ("CPU chiplet 1", 60.5),
                ("Fast SSD 2TB", 41.85),
                ("Motherboard", 33.0),
                ("Motherboard 1", 30.0),
                ("RAM module 1", 44.0),
                ("RAM module 2", 45.0),
                ("AMD GPU", 50.0),
                ("AMD GPU hot spot", 58.0),
                ("sda", 36.0),
            ]
        );
        assert_eq!(out[2].limit, Some(81.85));
        assert_eq!(out[9].limit, None);

        // Drives keep their last answer for a while.
        t.put("hwmon0/temp2_input", "70000");
        t.put("hwmon1/temp1_input", "60000");
        out.clear();
        probe.read(&mut out);
        assert_eq!((out[0].celsius, out[2].celsius), (70.0, 41.85));
        for _ in 0..9 {
            out.clear();
            probe.read(&mut out);
        }
        assert_eq!(out[2].celsius, 60.0);
        t.put("hwmon6/device/power/runtime_status", "suspended");
        out.clear();
        probe.read(&mut out);
        assert!(out.iter().all(|t| t.part != Part::Gpu && t.part != Part::GpuSpot));
    }
}
