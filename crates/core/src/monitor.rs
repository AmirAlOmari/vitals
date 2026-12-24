//! Takes readings by asking each probe in turn.

use super::model::{GpuUses, Part, Snapshot, Temp};
use super::ports::{GpuProbe, GpuUseProbe, SystemProbe, TemperatureProbe};
use std::time::Instant;

pub struct Monitor {
    system: Box<dyn SystemProbe>,
    /// Asked in order. The first one that answers is shown.
    gpus: Vec<Box<dyn GpuProbe>>,
    gpu_use: Box<dyn GpuUseProbe>,
    temps: Vec<Box<dyn TemperatureProbe>>,
    uses: GpuUses,
    tick: u64,
}

impl Monitor {
    pub fn new(
        system: Box<dyn SystemProbe>,
        gpus: Vec<Box<dyn GpuProbe>>,
        gpu_use: Box<dyn GpuUseProbe>,
        temps: Vec<Box<dyn TemperatureProbe>>,
    ) -> Self {
        let mut m = Self { system, gpus, gpu_use, temps, uses: GpuUses::new(), tick: 0 };
        // Rates need two readings, so take the first one now and discard it.
        m.sample();
        m
    }

    pub fn sample(&mut self) -> Snapshot {
        let start = Instant::now();
        let mut s = Snapshot::default();
        if self.tick.is_multiple_of(self.gpu_use.every()) {
            self.gpu_use.read(&mut self.uses);
        }
        self.system.read(&mut s, &self.uses);
        s.gpu = self.gpus.iter_mut().find_map(|g| g.read());
        // A sleeping card reports 0.
        if let Some(g) = s.gpu.as_ref().filter(|g| g.temp > 0) {
            let (name, celsius) = (g.name.clone(), g.temp as f32);
            s.temps.push(Temp { name, part: Part::Gpu, celsius, limit: None });
        }
        self.temps.iter_mut().for_each(|t| t.read(&mut s.temps));
        number_repeats(&mut s.temps);
        self.tick += 1;
        s.cost_ms = start.elapsed().as_secs_f32() * 1000.0;
        s
    }
}

/// Two drives of one model become "Model" and "Model (2)".
fn number_repeats(temps: &mut [Temp]) {
    for i in 1..temps.len() {
        let (before, rest) = temps.split_at_mut(i);
        let name = &mut rest[0].name;
        let (plain, mut n) = (name.clone(), 1);
        while before.iter().any(|t| t.name == *name) {
            n += 1;
            *name = format!("{plain} ({n})");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Gpu, GpuUse, Proc};

    struct System;
    impl SystemProbe for System {
        fn read(&mut self, out: &mut Snapshot, gpu: &GpuUses) {
            let vram = gpu.get(&7).map_or(0, |g| g.dedicated);
            out.procs.push(Proc { name: "x".into(), vram, ..Default::default() });
        }
    }
    struct Card(Option<&'static str>);
    impl GpuProbe for Card {
        fn read(&mut self) -> Option<Gpu> {
            Some(Gpu { name: self.0?.into(), temp: 50, ..Default::default() })
        }
    }
    struct Uses(u64);
    impl GpuUseProbe for Uses {
        fn read(&mut self, out: &mut GpuUses) {
            self.0 += 1;
            out.insert(7, GpuUse { dedicated: self.0, ..Default::default() });
        }
        fn every(&self) -> u64 {
            2
        }
    }

    struct Drives;
    impl TemperatureProbe for Drives {
        fn read(&mut self, out: &mut Vec<Temp>) {
            out.extend([40.0, 41.0, 42.0].map(|celsius| Temp {
                name: "SSD".into(),
                celsius,
                ..Default::default()
            }));
        }
    }

    #[test]
    fn joins_the_probes_and_picks_the_first_working_card() {
        let cards: Vec<Box<dyn GpuProbe>> = vec![Box::new(Card(None)), Box::new(Card(Some("B")))];
        let mut m =
            Monitor::new(Box::new(System), cards, Box::new(Uses(0)), vec![Box::new(Drives)]);
        let vram: Vec<u64> = (0..4).map(|_| m.sample().procs[0].vram).collect();
        assert_eq!(vram, [1, 2, 2, 3], "slow GPU use is read every other time");
        let s = m.sample();
        assert_eq!(s.gpu.unwrap().name, "B");
        let names: Vec<_> = s.temps.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["B", "SSD", "SSD (2)", "SSD (3)"]);
    }
}
