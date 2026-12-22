//! The charts with their tooltips, and the card that says what was busy at a moment.

use super::Vitals;
use super::chart::{self, Marks, Series};
use super::widgets::*;
use gpui::prelude::*;
use gpui::*;
use vitals_core::format::Scale;
use vitals_core::timeline::{Chart, Detail, Range};

impl Vitals {
    pub fn set_range(&mut self, range: Range, cx: &mut Context<Self>) {
        self.session.charts.set_range(range);
        self.hover = None;
        cx.notify();
    }

    pub(super) fn plot(
        &mut self,
        id: Chart,
        // Names and colours, in the order of the chart's metrics.
        lines: &[(&'static str, u32)],
        scale: Scale,
        format: fn(f32) -> String,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let interval = self.session.interval();
        let t = &self.session.charts;
        let slots = t.slots();
        let series = id.metrics().iter().zip(lines).map(|(&metric, &(_, color))| {
            let line = t.line(metric);
            Series { values: line.values, peaks: line.peaks, color: rgb(color) }
        });
        let series: Vec<Series> = series.collect();
        let hover = self.hover.filter(|h| h.0 == id).map(|h| h.1);
        let pinned = self.detail.as_ref().and_then(|d| t.back_of(d.t, interval));
        let names: Vec<_> = lines.iter().zip(id.metrics()).map(|(l, &m)| (l.0, m)).collect();
        let time = &*self.session.time;
        let tip = hover.and_then(|back| t.reading(&names, back, format, interval, time));

        let area = self.areas.entry(id).or_default().clone();
        let (hit, clicked) = (area.clone(), area.clone());
        let plot = div()
            .id(("plot", id as usize))
            .relative()
            .flex_1()
            .min_w_0()
            .cursor_pointer()
            .child(chart::lines(series, slots, scale.max, Marks { hover, pinned }, rgb(GRID), area))
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                let next = chart::sample_at(&hit, e.position, slots).map(|b| (id, b));
                if next != this.hover {
                    this.hover = next;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    if let Some(back) = chart::sample_at(&clicked, e.position, slots) {
                        this.explain(id, back);
                        cx.notify();
                    }
                }),
            )
            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                if !inside && this.hover.take().is_some() {
                    cx.notify();
                }
            }))
            .when_some(tip, |d, tip| {
                d.child(
                    div()
                        .absolute()
                        .top(px(4.))
                        .left(px(4.))
                        .px(px(7.))
                        .py(px(2.))
                        .rounded(px(5.))
                        .bg(rgb(0x2b2f38))
                        .text_size(px(11.))
                        .text_color(rgb(INK))
                        .whitespace_nowrap()
                        .child(tip),
                )
            });
        let ticks = self.session.charts.time_ticks(interval, &*self.session.time);
        let width = label_width(&scale);
        div()
            .flex_1()
            .min_h(px(66.))
            .pt(px(4.))
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().flex().child(labels(&scale)).child(plot))
            .child(
                div()
                    .h(px(14.))
                    .flex_none()
                    .ml(width)
                    .pt(px(2.))
                    .flex()
                    .justify_between()
                    .text_size(px(10.))
                    .line_height(px(12.))
                    .text_color(rgb(INK2))
                    .children(ticks),
            )
    }

    /// Opens or closes the list of what was busy at a point on a chart.
    fn explain(&mut self, chart: Chart, back: usize) {
        let interval = self.session.interval();
        let charts = &mut self.session.charts;
        let same = |d: &Detail| d.chart == chart && charts.back_of(d.t, interval) == Some(back);
        self.detail = match self.detail.take() {
            Some(d) if same(&d) => None,
            _ => charts.explain(chart, back),
        };
    }

    /// Takes the place of the process list while a moment is selected.
    pub fn busy_card(&self, d: &Detail, cx: &mut Context<Self>) -> Div {
        let back = button("Back to live", false).id("back-to-live").on_click(cx.listener(
            |this, _, _, cx| {
                this.detail = None;
                cx.notify();
            },
        ));
        let known = d.chart.group().is_some();
        let blocks =
            self.session.charts.busiest(d).into_iter().enumerate().map(|(i, (title, rows))| {
                let own = known && i == 0;
                let rows: Vec<_> =
                    rows.into_iter().map(|(name, value)| row_ink(name, value)).collect();
                let none = rows.is_empty();
                div()
                    .w(px(170.))
                    .flex_grow(1.)
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_color(rgb(if own { INK } else { INK3 }))
                            .when(own, |d| d.font_weight(FontWeight::SEMIBOLD))
                            .child(title),
                    )
                    .children(rows)
                    .when(none, |d| d.child(div().text_color(rgb(INK3)).child("Nothing notable")))
            });
        let note = d.note().map(|n| div().text_size(px(12.)).text_color(rgb(INK2)).child(n));
        card("Busiest programs", Some(div().child(back)))
            .child(div().child(d.title(&*self.session.time)))
            .children(note)
            .child(
                div()
                    .id("busy-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_wrap()
                    .content_start()
                    .gap_x(px(22.))
                    .gap_y(px(12.))
                    .text_size(px(12.))
                    .children(blocks)
                    // Empty columns keep the last row lined up with the ones above.
                    .children((0..3).map(|_| div().w(px(170.)).flex_grow(1.))),
            )
    }
}

fn row_ink(label: String, value: String) -> Div {
    div()
        .flex()
        .justify_between()
        .gap(px(8.))
        .child(div().min_w_0().truncate().child(label))
        .child(div().flex_none().text_color(rgb(INK2)).child(value))
}
