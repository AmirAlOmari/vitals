//! Colours, small building blocks and number formatting shared by all cards.

use gpui::prelude::*;
use gpui::*;

pub const PAGE: u32 = 0x0e0f12;
pub const CARD: u32 = 0x16181d;
pub const EDGE: u32 = 0x24272e;
pub const GRID: u32 = 0x23262d;
pub const TRACK: u32 = 0x262a32;
pub const INK: u32 = 0xeceef2;
pub const INK2: u32 = 0x9aa0ab;
pub const INK3: u32 = 0x7b818c;
// Series colours, checked for colour-blind separation and contrast on CARD.
pub const BLUE: u32 = 0x3987e5;
pub const ORANGE: u32 = 0xd95926;
// Status colours. Always shown next to words, never alone.
pub const GOOD: u32 = 0x0aac23;
pub const WARN: u32 = 0xfbb315;
pub const CRIT: u32 = 0xdc3c3d;

pub fn card(title: &'static str, right: Option<Div>) -> Div {
    div()
        .min_w_0()
        .p(px(14.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .overflow_hidden()
        .rounded(px(10.))
        .bg(rgb(CARD))
        .border_1()
        .border_color(rgb(EDGE))
        .child(
            div()
                .h(px(22.))
                .flex_none()
                .flex()
                .items_center()
                .justify_between()
                .child(div().text_color(rgb(INK2)).font_weight(FontWeight::MEDIUM).child(title))
                .children(right),
        )
}

pub fn headline(value: String, unit: &'static str, aside: String) -> Div {
    div()
        .flex()
        .items_end()
        .justify_between()
        .gap(px(8.))
        .line_height(relative(1.1))
        .child(
            div()
                .flex_none()
                .flex()
                .items_end()
                .gap(px(2.))
                .child(div().text_size(px(30.)).font_weight(FontWeight::SEMIBOLD).child(value))
                .child(div().pb(px(3.)).text_size(px(15.)).text_color(rgb(INK2)).child(unit)),
        )
        .child(div().min_w_0().truncate().pb(px(3.)).text_color(rgb(INK2)).child(aside))
}

pub fn stat(label: &'static str, value: String, unit: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .child(div().text_size(px(12.)).text_color(rgb(INK3)).child(label))
        .child(
            div()
                .flex()
                .items_end()
                .gap(px(4.))
                .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child(value))
                .child(div().pb(px(3.)).text_size(px(12.)).text_color(rgb(INK2)).child(unit)),
        )
}

pub fn facts<const N: usize>(items: [(&'static str, String); N]) -> Div {
    div().flex().flex_wrap().gap_x(px(14.)).text_size(px(12.)).children(items.map(|(k, v)| {
        div().flex().gap(px(5.)).child(div().text_color(rgb(INK3)).child(k)).child(v)
    }))
}

pub fn row(label: String, value: String) -> Div {
    div()
        .flex()
        .justify_between()
        .gap(px(8.))
        .child(div().text_color(rgb(INK3)).truncate().child(label))
        .child(div().flex_none().child(value))
}

pub fn key(color: u32, label: &'static str, value: String) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .child(dot(color))
        .child(div().text_color(rgb(INK2)).child(label))
        .child(value)
}

pub fn dot(color: u32) -> Div {
    div().size(px(8.)).flex_none().rounded_full().bg(rgb(color))
}

pub fn pill(color: u32, label: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .px(px(8.))
        .py(px(1.))
        .rounded(px(9.))
        .bg(rgb(TRACK))
        .text_size(px(12.))
        .child(dot(color))
        .child(label.into())
}

pub fn meter(fraction: f32, color: u32) -> Div {
    div()
        .h(px(5.))
        .w_full()
        .rounded(px(3.))
        .bg(rgb(TRACK))
        .child(div().h_full().rounded(px(3.)).bg(rgb(color)).w(relative(fraction.clamp(0.0, 1.0))))
}

pub fn button(label: &'static str, on: bool) -> Div {
    div()
        .px(px(9.))
        .py(px(3.))
        .rounded(px(6.))
        .text_size(px(12.))
        .cursor_pointer()
        .text_color(rgb(if on { INK } else { INK2 }))
        .when(on, |d| d.bg(rgb(0x2b2f38)))
        .hover(|s| s.bg(rgb(0x2b2f38)).text_color(rgb(INK)))
        .child(label)
}

/// Small window buttons, drawn because icon fonts differ between systems.
#[derive(Clone, Copy, PartialEq)]
pub enum Shape {
    Minimize,
    Maximize,
    Restore,
    Close,
    Expand,
}

pub fn icon(shape: Shape, color: u32) -> impl IntoElement {
    // Strokes on a 10 by 10 grid.
    let lines: &'static [&'static [(f32, f32)]] = match shape {
        Shape::Minimize => &[&[(0., 5.), (10., 5.)]],
        Shape::Maximize => &[&[(0.5, 0.5), (9.5, 0.5), (9.5, 9.5), (0.5, 9.5), (0.5, 0.5)]],
        Shape::Restore => &[
            &[(0.5, 2.5), (7.5, 2.5), (7.5, 9.5), (0.5, 9.5), (0.5, 2.5)],
            &[(2.5, 2.5), (2.5, 0.5), (9.5, 0.5), (9.5, 7.5), (7.5, 7.5)],
        ],
        Shape::Close => &[&[(0.5, 0.5), (9.5, 9.5)], &[(9.5, 0.5), (0.5, 9.5)]],
        Shape::Expand => &[
            &[(5.5, 0.5), (9.5, 0.5), (9.5, 4.5)],
            &[(9.5, 0.5), (0.5, 9.5)],
            &[(0.5, 5.5), (0.5, 9.5), (4.5, 9.5)],
        ],
    };
    canvas(
        |_, _, _| (),
        move |b, _, window, _| {
            for line in lines {
                let mut p = PathBuilder::stroke(px(1.));
                for (i, &(x, y)) in line.iter().enumerate() {
                    let q = b.origin + point(px(x), px(y));
                    if i == 0 { p.move_to(q) } else { p.line_to(q) }
                }
                if let Ok(p) = p.build() {
                    window.paint_path(p, rgb(color));
                }
            }
        },
    )
    .size(px(10.))
}

pub fn empty(text: impl Into<SharedString>) -> Div {
    div()
        .flex_1()
        .flex()
        .items_center()
        .justify_center()
        .text_center()
        .text_color(rgb(INK3))
        .child(text.into())
}

/// A chart's vertical scale, from 0 to a round top value.
pub struct Scale {
    pub max: f32,
    /// Top, middle and bottom labels.
    pub ticks: [String; 3],
    /// Fixed, so the plot doesn't shift sideways when the scale changes.
    pub width: Pixels,
}

impl Scale {
    pub fn percent() -> Self {
        Self { max: 100.0, ticks: ["100%", "50%", "0%"].map(String::from), width: px(34.) }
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
        Self { max: top * unit, ticks, width: px(60.) }
    }

    pub fn count(v: f32) -> Self {
        let max = round_top(v.max(1.0));
        Self { max, ticks: [tick(max), tick(max / 2.0), "0".into()], width: px(30.) }
    }

    /// The labels, each centred on its grid line.
    pub fn labels(&self) -> Div {
        div().w(self.width).flex_none().relative().child(
            div()
                .absolute()
                .top(px(-6.))
                .bottom(px(-6.))
                .right(px(7.))
                .flex()
                .flex_col()
                .items_end()
                .justify_between()
                .text_size(px(10.))
                .line_height(px(12.))
                .text_color(rgb(INK2))
                .children(self.ticks.clone().map(|t| div().whitespace_nowrap().child(t))),
        )
    }
}

pub fn table_row() -> Div {
    div().h(px(24.)).flex_none().flex().items_center().text_size(px(12.))
}

pub fn name_cell() -> Div {
    div().flex_1().min_w_0()
}

pub fn cell() -> Div {
    div().w(px(76.)).flex_none().flex().justify_end()
}

// ---- formatting ----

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
        if i > 0 && (s.len() - i) % 3 == 0 {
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

#[cfg(test)]
mod tests {
    // Not `super::*`: that would pull in GPUI's own `test` macro.
    use super::{Scale, bits, duration, pct, rate, thousands};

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
}
