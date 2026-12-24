//! The charts with their tooltips, and the card that says what was busy at a moment.

use super::Vitals;
use super::chart::{self, Marks, Series};
use super::widgets::*;
use gpui::prelude::*;
use gpui::*;
use vitals_core::timeline::{Chart, Detail, Range, Timeline};

/// The left mouse button went down on a chart, and may be dragged across the time to zoom in on.
pub(super) struct Drag {
    chart: Chart,
    from: usize,
    to: usize,
    start: Pixels,
    /// Whether it moved far enough not to be a click.
    moved: bool,
}

const CLICK: Pixels = px(5.);

impl Vitals {
    pub fn set_range(&mut self, range: Range, cx: &mut Context<Self>) {
        self.change_time(cx, |charts| charts.set_range(range));
    }

    /// Changes which time the charts show.
    pub(super) fn change_time(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Timeline)) {
        f(&mut self.session.charts);
        // Slots now stand for other times.
        self.hover = None;
        self.drag = None;
        cx.notify();
    }

    /// Zooms around the point under the mouse or the chosen moment, if there is one.
    pub(super) fn zoom(&mut self, closer: bool, cx: &mut Context<Self>) {
        let interval = self.session.interval();
        let under = self.hover.map(|h| self.session.charts.time_at(h.1, interval));
        let around = under.or(self.detail.as_ref().map(|d| d.t));
        self.change_time(cx, |charts| charts.zoom(closer, around));
    }

    /// The time the user picked with buttons to move on, in place of the ranges.
    pub(super) fn picked_time(&self, cx: &mut Context<Self>) -> Option<Div> {
        let label = self.session.charts.zoom_label(&*self.session.time)?;
        let tool = |shape: Shape| {
            div()
                .id(("time", shape as usize))
                .flex_none()
                .size(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(0x2b2f38)))
                .child(icon(shape, INK2))
        };
        let step = |shape, forward| {
            tool(shape).on_click(cx.listener(move |this, _, _, cx| {
                this.change_time(cx, |charts| charts.move_by_half(forward));
            }))
        };
        let shown = div()
            .min_w_0()
            .truncate()
            .px(px(9.))
            .py(px(3.))
            .rounded(px(6.))
            .bg(rgb(PICKED))
            .text_size(px(12.))
            .child(label);
        let less = tool(Shape::Less).on_click(cx.listener(|this, _, _, cx| {
            this.change_time(cx, |charts| charts.zoom(false, None));
        }));
        let close = tool(Shape::Close).on_click(cx.listener(|this, _, _, cx| {
            this.change_time(cx, Timeline::unzoom);
        }));
        let row = div().min_w_0().flex().items_center().gap(px(2.));
        let row = row.child(step(Shape::Back, false)).child(shown);
        Some(row.child(step(Shape::Forward, true)).child(less).child(close))
    }

    /// The mouse moved with the button down, maybe out of the chart already.
    fn move_drag(&mut self, chart: Chart, to: Point<Pixels>, area: &chart::Area) {
        let charts = &self.session.charts;
        if let Some(d) = self.drag.as_mut().filter(|d| d.chart == chart && charts.can_zoom()) {
            d.moved |= (to.x - d.start).abs() >= CLICK;
            d.to = chart::nearest_sample(area, to, charts.slots());
        }
    }

    /// The button was let go, on the chart or outside.
    fn drop_drag(&mut self, chart: Chart, cx: &mut Context<Self>) {
        let Some(d) = self.drag.take_if(|d| d.chart == chart) else { return };
        if d.moved {
            self.change_time(cx, |charts| charts.select(d.from, d.to));
        } else {
            self.explain(chart, d.from);
            cx.notify();
        }
    }

    pub(super) fn plot(&mut self, id: Chart, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let interval = self.session.interval();
        let t = &self.session.charts;
        let slots = t.slots();
        let scale = t.scale(id);
        let series = t.metrics(id).into_iter().zip([BLUE, ORANGE]).map(|(metric, color)| {
            let line = t.line(metric);
            Series { values: line.values, peaks: line.peaks, color: rgb(color) }
        });
        let series: Vec<Series> = series.collect();
        let hover = self.hover.filter(|h| h.0 == id).map(|h| h.1);
        let pinned = self.detail.as_ref().and_then(|d| t.back_of(d.t, interval));
        let drag = self.drag.as_ref().filter(|d| d.chart == id && d.moved);
        let alerts = self.session.alerts_in(id).into_iter().map(|a| a.0).collect();
        let marks = Marks { hover, pinned, selected: drag.map(|d| (d.from, d.to)), alerts };
        let tip = hover.and_then(|back| {
            let values = t.reading(id, back, interval, &*self.session.time)?;
            let alerts = self
                .session
                .alerts_at(id, back)
                .into_iter()
                .map(|title| div().text_color(rgb(WARN)).child(title.to_string()));
            Some(div().child(values).children(alerts))
        });

        let area = self.areas.entry(id).or_default().clone();
        let (hit, clicked, left) = (area.clone(), area.clone(), area.clone());
        let plot = div()
            .id(("plot", id as usize))
            .relative()
            .flex_1()
            .min_w_0()
            .cursor_pointer()
            .child(chart::lines(series, slots, scale.max, marks, [GRID, WARN].map(rgb), area))
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                let next = chart::sample_at(&hit, e.position, slots).map(|b| (id, b));
                let mut changed = next != this.hover;
                this.hover = next;
                // Let go where the window didn't notice.
                if !e.dragging() {
                    changed |= this.drag.take().is_some();
                }
                this.move_drag(id, e.position, &hit);
                if changed {
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, _, _| {
                    this.drag = chart::sample_at(&clicked, e.position, slots).map(|at| Drag {
                        chart: id,
                        from: at,
                        to: at,
                        start: e.position.x,
                        moved: false,
                    });
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseUpEvent, _, cx| this.drop_drag(id, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseUpEvent, _, cx| {
                    this.move_drag(id, e.position, &left);
                    this.drop_drag(id, cx);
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

    /// Says what a chart shows instead of its usual lines, and goes back to those.
    pub(super) fn chip(&self, id: Chart, cx: &mut Context<Self>) -> Option<Div> {
        let label = self.session.charts.picked(id)?.label.clone();
        let chip = div()
            .id(("picked", id as usize))
            .min_w_0()
            .cursor_pointer()
            .px(px(8.))
            .py(px(1.))
            .rounded(px(5.))
            .bg(rgb(PICKED))
            .hover(|s| s.bg(rgb(0x3b4a60)))
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(12.))
            .child(div().truncate().child(label))
            .child(icon(Shape::Close, INK2))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.session.charts.reset(id);
                cx.notify();
            }));
        Some(div().min_w_0().flex().child(chip))
    }

    /// A number that a click puts into a chart, or takes out again.
    pub(super) fn number(
        &self,
        chart: Chart,
        key: &str,
        content: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let charts = &self.session.charts;
        if !charts.has(key) {
            return content.into_any_element();
        }
        let on = charts.picked(chart).is_some_and(|m| m.key == key);
        let key = key.to_string();
        div()
            .id(SharedString::from(format!("{chart:?} {key}")))
            .cursor_pointer()
            .rounded(px(4.))
            .when(on, |d| d.bg(rgb(PICKED)))
            .hover(|s| s.bg(rgb(PICKED)))
            .child(content)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.session.charts.toggle(chart, &key);
                this.hover = None;
                cx.notify();
            }))
            .into_any_element()
    }

    /// Small numbers with their names, each with the key of what a click shows.
    pub(super) fn facts<const N: usize>(
        &self,
        chart: Chart,
        items: [(&'static str, String, &'static str); N],
        cx: &mut Context<Self>,
    ) -> Div {
        div().flex().flex_wrap().gap_x(px(14.)).text_size(px(12.)).children(items.map(
            |(name, value, key)| {
                let name = div().text_color(rgb(INK3)).child(name);
                self.number(chart, key, div().flex().gap(px(5.)).child(name).child(value), cx)
            },
        ))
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
        let known = d.group.is_some();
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
