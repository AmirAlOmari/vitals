//! How numbers, times and scales are written, the same in every user interface.

use crate::now;
use crate::requests::Request;

pub const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

pub fn ratio(a: u64, b: u64) -> f32 {
    if b == 0 { 0.0 } else { (a as f64 / b as f64) as f32 }
}

pub fn pct(a: u64, b: u64) -> f32 {
    ratio(a, b) * 100.0
}

pub fn percent(v: f32) -> String {
    format!("{v:.0}%")
}

pub fn gb_n(b: u64) -> String {
    format!("{:.1}", b as f64 / GIB)
}

pub fn gb(b: u64) -> String {
    format!("{} GB", gb_n(b))
}

pub fn bytes(b: f64) -> String {
    match b {
        b if b >= GIB => format!("{:.1} GB", b / GIB),
        b if b >= 1048576.0 => format!("{:.0} MB", b / 1048576.0),
        b => format!("{:.0} KB", b / 1024.0),
    }
}

pub fn rate(b: f32) -> String {
    let b = b as f64;
    match b {
        b if b >= GIB => format!("{:.2} GB/s", b / GIB),
        b if b >= 1048576.0 => format!("{:.1} MB/s", b / 1048576.0),
        b => format!("{:.0} KB/s", b / 1024.0),
    }
}

pub fn bits(bps: u64) -> String {
    match bps as f64 {
        b if b >= 1e9 => format!("{} Gbps", b / 1e9),
        b => format!("{:.0} Mbps", b / 1e6),
    }
}

/// Speed of a network connection. Linux doesn't know that of Wi-Fi.
pub fn link(bps: u64) -> String {
    if bps > 0 { format!("{} link", bits(bps)) } else { "connected".into() }
}

/// Built-in GPUs have no limit of their own.
pub fn power(watts: f32, limit: f32) -> String {
    if limit > 0.0 { format!("{watts:.0} / {limit:.0} W") } else { format!("{watts:.0} W") }
}

pub fn degrees(t: f32) -> String {
    format!("{t:.0} °C")
}

/// A round number at or just above `v` whose half is round too.
pub fn round_top(v: f32) -> f32 {
    let p = 10f32.powi(v.log10().floor() as i32);
    [1.0, 2.0, 4.0, 6.0, 8.0].into_iter().map(|m| m * p).find(|t| *t >= v).unwrap_or(10.0 * p)
}

pub fn tick(v: f32) -> String {
    let s = format!("{v:.1}");
    s.strip_suffix(".0").map(String::from).unwrap_or(s)
}

pub fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn duration(s: u64) -> String {
    match s {
        s if s >= 86400 => format!("{}d {}h", s / 86400, s / 3600 % 24),
        s if s >= 3600 => format!("{}h {}m", s / 3600, s / 60 % 60),
        s if s >= 60 => format!("{}m", s / 60),
        s => format!("{s}s"),
    }
}

pub fn ago(s: u64) -> String {
    if s < 5 { "now".into() } else { format!("{} ago", duration(s)) }
}

/// How long ago a request finished.
pub fn age(r: &Request) -> String {
    ago((now() - r.at).max(0.0) as u64)
}

/// Powers of two around all lengths, with a whole one in the middle.
pub fn length_range(lengths: impl Iterator<Item = u64> + Clone) -> (u32, u32) {
    let lo = lengths.clone().min().unwrap_or(1).max(1).ilog2();
    let hi = lengths.max().unwrap_or(1).max(1).next_power_of_two().ilog2().max(lo + 2);
    (lo, hi + (hi - lo) % 2)
}

/// Like "512" or "32K", the way context sizes are usually written.
pub fn tokens(n: u64) -> String {
    match n {
        n if n >= 1 << 20 => format!("{}M", n >> 20),
        n if n >= 1024 => format!("{}K", n >> 10),
        n => n.to_string(),
    }
}

/// A chart's vertical scale, from 0 to a round top value.
pub struct Scale {
    pub max: f32,
    /// Top, middle and bottom labels.
    pub ticks: [String; 3],
    /// Characters in the longest label of this kind, so the plot doesn't shift when the scale does.
    pub width: usize,
}

impl Scale {
    pub fn percent() -> Self {
        Self { max: 100.0, ticks: ["100%", "50%", "0%"].map(String::from), width: 4 }
    }

    /// Bytes per second, with all labels in the same unit.
    pub fn rate(v: f32, floor: f32) -> Self {
        let v = v.max(floor);
        let (unit, name) = [(1024.0, "KB/s"), (1048576.0, "MB/s"), (1073741824.0, "GB/s")]
            .into_iter()
            .find(|(unit, _)| v / unit <= 1000.0)
            .unwrap_or((1073741824.0, "GB/s"));
        let top = round_top(v / unit);
        let ticks =
            [format!("{} {name}", tick(top)), format!("{} {name}", tick(top / 2.0)), "0".into()];
        Self { max: top * unit, ticks, width: 9 }
    }

    pub fn bytes(v: f32) -> Self {
        let (unit, name) = if v as f64 >= GIB { (GIB as f32, " GB") } else { (1048576.0, " MB") };
        let scale = Self::with_unit((v / unit).max(1.0), name, 7);
        Self { max: scale.max * unit, ..scale }
    }

    /// `width` is how long labels of this kind usually get.
    pub fn with_unit(v: f32, unit: &str, width: usize) -> Self {
        let max = round_top(v);
        let label = |v: f32| format!("{}{unit}", tick(v));
        Self { max, ticks: [label(max), label(max / 2.0), "0".into()], width }
    }

    pub fn count(v: f32) -> Self {
        let max = round_top(v.max(1.0));
        Self { max, ticks: [tick(max), tick(max / 2.0), "0".into()], width: 3 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(thousands(1234567), "1,234,567");
        assert_eq!(thousands(999), "999");
        assert_eq!(duration(90061), "1d 1h");
        assert_eq!(bits(2_500_000_000), "2.5 Gbps");
        assert_eq!(rate(3.2e6), "3.1 MB/s");
        assert_eq!(pct(1, 0), 0.0);
    }

    #[test]
    fn scales() {
        const MB: f32 = 1048576.0;
        let rate = |v| Scale::rate(v, 102400.0);
        assert_eq!(rate(0.0).ticks, ["100 KB/s", "50 KB/s", "0"]);
        assert_eq!(rate(1010.0 * 1024.0).ticks, ["1 MB/s", "0.5 MB/s", "0"]);
        assert_eq!(rate(3.2 * MB).ticks, ["4 MB/s", "2 MB/s", "0"]);
        assert_eq!(rate(1020.0 * MB).ticks, ["1 GB/s", "0.5 GB/s", "0"]);
        assert_eq!(Scale::count(0.0).ticks, ["1", "0.5", "0"]);
        assert_eq!(Scale::count(69.0).ticks, ["80", "40", "0"]);
        // Nothing may be drawn above the top label.
        for i in 0..4000 {
            let v = 1.013f32.powi(i % 2000) * 100.0;
            if v < 1e12 {
                assert!(rate(v).max >= v * 0.99999, "{v}");
            }
        }
    }

    #[test]
    fn length_axis_covers_everything_evenly() {
        assert_eq!(length_range([1000, 30_000].into_iter()), (9, 15));
        assert_eq!(length_range([1000, 60_000].into_iter()), (9, 17));
        assert_eq!(length_range([4096].into_iter()), (12, 14));
        assert_eq!(length_range([1].into_iter()), (0, 2));
        assert_eq!([512, 32_768, 1 << 20].map(tokens), ["512", "32K", "1M"]);
    }
}
