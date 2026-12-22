//! One reading of the whole computer.

use std::collections::HashMap;

#[derive(Clone, Default, Debug)]
pub struct Snapshot {
    pub cpu: f32,
    pub cores: Vec<f32>,
    pub ghz: f32,
    pub uptime_s: u64,
    pub processes: u32,
    pub threads: u32,
    pub mem_used: u64,
    pub mem_total: u64,
    pub mem_cached: u64,
    /// What programs were promised, in RAM and the page file. Linux promises far more than it has,
    /// so there it is what programs really hold in RAM and swap.
    pub commit: u64,
    pub commit_limit: u64,
    pub disks: Vec<Disk>,
    pub volumes: Vec<Volume>,
    pub nets: Vec<Net>,
    pub gpu: Option<Gpu>,
    /// Every temperature there is, the shown GPU's included.
    pub temps: Vec<Temp>,
    pub procs: Vec<Proc>,
    /// Time spent collecting, for the footer.
    pub cost_ms: f32,
}

#[derive(Clone, Default, Debug)]
pub struct Disk {
    /// How the user would recognise it, like "C:" or "Disk 1".
    pub name: String,
    pub read: f64,
    pub write: f64,
    pub active: f32,
    pub latency_ms: f32,
}

#[derive(Clone, Default, Debug)]
pub struct Volume {
    /// "C:" or "/home".
    pub name: String,
    pub total: u64,
    pub free: u64,
}

#[derive(Clone, Default, Debug)]
pub struct Net {
    pub name: String,
    pub down: f64,
    pub up: f64,
    pub link_bps: u64,
}

#[derive(Clone, Default, Debug)]
pub struct Gpu {
    pub name: String,
    pub util: f32,
    pub vram_used: u64,
    pub vram_total: u64,
    pub temp: u32,
    pub watts: f32,
    pub watts_limit: f32,
    pub core_mhz: u32,
    pub fan: Option<u32>,
    /// Only for GPUs that borrow the computer's RAM (APUs): the part set aside for them at boot.
    /// `vram_used` and `vram_total` then count that part and the borrowed RAM together.
    pub reserved: Option<u64>,
    pub limited_by: Option<&'static str>,
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Part {
    Cpu,
    Gpu,
    /// The hottest spot of a GPU, or its memory. Both run far hotter than the rest of it.
    GpuSpot,
    Drive,
    Ram,
    #[default]
    Other,
}

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Temp {
    /// Different for each one.
    pub name: String,
    pub part: Part,
    pub celsius: f32,
    /// Where its maker starts to warn, if known.
    pub limit: Option<f32>,
}

/// All processes that share an image name, summed.
#[derive(Clone, Default, Debug)]
pub struct Proc {
    pub name: String,
    pub count: u32,
    pub cpu: f32,
    pub mem: u64,
    pub vram: u64,
    pub gpu: f32,
    /// Full working set, which unlike `mem` includes memory-mapped model files.
    pub working_set: u64,
    /// GPU allocations that live in system RAM.
    pub shared_gpu: u64,
    /// Bytes read and written per second. Mostly files, but Windows counts other transfers too.
    pub io: f32,
}

#[derive(Default, Clone, Copy)]
pub struct GpuUse {
    pub dedicated: u64,
    pub shared: u64,
    /// Busiest engine, which is how Task Manager reports per-process GPU.
    pub util: f32,
}

/// By process id.
pub type GpuUses = HashMap<usize, GpuUse>;

/// Memory use inside the Linux systems that run under this one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LinuxGuests {
    /// Memory the Linux side can use at most, and how it is used.
    pub total: u64,
    pub programs: u64,
    pub cache: u64,
    /// Biggest programs first.
    pub procs: Vec<LinuxProc>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LinuxProc {
    pub distro: String,
    pub name: String,
    pub count: u32,
    pub mem: u64,
    /// Percent of the whole CPU. Unknown until the second reading.
    pub cpu: Option<f32>,
}
