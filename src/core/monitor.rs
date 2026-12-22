//! Takes readings by asking each probe in turn.

use super::model::{GpuUses, Snapshot};
use super::ports::{GpuProbe, GpuUseProbe, SystemProbe};
use std::time::Instant;

pub struct Monitor {
    system: Box<dyn SystemProbe>,
    /// Asked in order. The first one that answers is shown.
    gpus: Vec<Box<dyn GpuProbe>>,
    gpu_use: Box<dyn GpuUseProbe>,
    uses: GpuUses,
    tick: u64,
}

impl Monitor {
    pub fn new(
        system: Box<dyn SystemProbe>,
        gpus: Vec<Box<dyn GpuProbe>>,
        gpu_use: Box<dyn GpuUseProbe>,
    ) -> Self {
        let mut m = Self { system, gpus, gpu_use, uses: GpuUses::new(), tick: 0 };
        // Rates need two readings, so take the first one now and discard it.
        m.sample();
        m
    }

    pub fn sample(&mut self) -> Snapshot {
        let start = Instant::now();
        let mut s = Snapshot::default();
        if self.tick % self.gpu_use.every() == 0 {
            self.gpu_use.read(&mut self.uses);
        }
        self.system.read(&mut s, &self.uses);
        s.gpu = self.gpus.iter_mut().find_map(|g| g.read());
        self.tick += 1;
        s.cost_ms = start.elapsed().as_secs_f32() * 1000.0;
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::{Gpu, GpuUse, Proc};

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
            Some(Gpu { name: self.0?.into(), ..Default::default() })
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

    #[test]
    fn joins_the_probes_and_picks_the_first_working_card() {
        let cards: Vec<Box<dyn GpuProbe>> = vec![Box::new(Card(None)), Box::new(Card(Some("B")))];
        let mut m = Monitor::new(Box::new(System), cards, Box::new(Uses(0)));
        let vram: Vec<u64> = (0..4).map(|_| m.sample().procs[0].vram).collect();
        assert_eq!(vram, [1, 2, 2, 3], "slow GPU use is read every other time");
        assert_eq!(m.sample().gpu.unwrap().name, "B");
    }
}
