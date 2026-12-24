//! Colours and small building blocks shared by all cards.

use gpui::prelude::*;
use gpui::*;
use vitals_core::format::Scale;
use vitals_core::insight::Tone;

pub const PAGE: u32 = 0x0e0f12;
pub const CARD: u32 = 0x16181d;
pub const EDGE: u32 = 0x24272e;
pub const GRID: u32 = 0x23262d;
pub const TRACK: u32 = 0x262a32;
/// Behind a number that is in a chart, or under the pointer.
pub const PICKED: u32 = 0x2f3b4d;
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

pub fn tone(t: Tone) -> u32 {
    match t {
        Tone::Quiet => INK3,
        Tone::Busy => BLUE,
        Tone::Good => GOOD,
        Tone::Warn => WARN,
        Tone::Bad => CRIT,
    }
}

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

pub fn headline(value: String, unit: &'static str, aside: impl IntoElement) -> Div {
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

pub fn row(label: String, value: impl IntoElement) -> Div {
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

pub fn button(label: impl Into<SharedString>, on: bool) -> Div {
    div()
        .px(px(9.))
        .py(px(3.))
        .rounded(px(6.))
        .text_size(px(12.))
        .cursor_pointer()
        .text_color(rgb(if on { INK } else { INK2 }))
        .when(on, |d| d.bg(rgb(0x2b2f38)))
        .hover(|s| s.bg(rgb(0x2b2f38)).text_color(rgb(INK)))
        .child(label.into())
}

/// Small window buttons, drawn because icon fonts differ between systems.
#[derive(Clone, Copy, PartialEq)]
pub enum Shape {
    Minimize,
    Maximize,
    Restore,
    Close,
    Expand,
    Back,
    Forward,
    Less,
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
        Shape::Back => &[&[(7., 0.5), (2.5, 5.), (7., 9.5)]],
        Shape::Forward => &[&[(3., 0.5), (7.5, 5.), (3., 9.5)]],
        Shape::Less => &[&[(1., 5.), (9., 5.)]],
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

/// The labels of a chart's scale, each centred on its grid line.
pub fn labels(scale: &Scale) -> Div {
    div().w(label_width(scale)).flex_none().relative().child(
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
            .children(scale.ticks.clone().map(|t| div().whitespace_nowrap().child(t))),
    )
}

pub fn label_width(scale: &Scale) -> Pixels {
    px(match scale.width {
        ..=3 => 30.,
        4 => 34.,
        5..=7 => 48.,
        _ => 60.,
    })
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
