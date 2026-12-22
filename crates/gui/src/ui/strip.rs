//! The compact strip: the main numbers in a small window that stays on top.

use super::Vitals;
use super::chart::{self, Marks, Series};
use super::widgets::*;
use gpui::prelude::*;
use gpui::*;
use vitals_core::format::{pct, percent, rate};
use vitals_core::lm::Phase;
use vitals_core::timeline::{CPU, DOWN, GPU, POINTS, UP};

const HEIGHT: f32 = 38.;

pub struct Strip {
    vitals: Entity<Vitals>,
    areas: [chart::Area; 2],
}

impl Vitals {
    /// Swaps the main window for the strip.
    pub fn open_strip(&mut self, cx: &mut Context<Self>) {
        self.waiting_in_tray = false;
        self.put_away(cx);
        self.settings_open = false;
        self.session.settings.compact = true;
        if self.strip.is_some() {
            return;
        }
        let width = if self.session.snap.gpu.is_some() || self.session.snap.cores.is_empty() {
            650.
        } else {
            420.
        };
        let area = size(px(width), px(HEIGHT));
        let options = move |kind| WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(0.), px(0.)), area))),
            titlebar: None,
            focus: false,
            show: false,
            kind,
            app_id: Some("vitals".into()),
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        };
        let vitals = cx.entity();
        let place = self.session.settings.strip_at;
        let desktop = self.desktop.clone();
        let build = move |window: &mut Window, cx: &mut App| {
            cx.new(|cx| {
                cx.observe(&vitals, |_, _, cx| cx.notify()).detach();
                cx.observe_window_bounds(window, |this: &mut Strip, window, cx| {
                    this.vitals.update(cx, |v, _| {
                        let at = v.desktop.corner(window);
                        v.session.settings.strip_at = at.or(v.session.settings.strip_at);
                    });
                })
                .detach();
                Strip { vitals, areas: Default::default() }
            })
        };
        cx.spawn(async move |this, cx| {
            let mut handle = Err(anyhow::anyhow!("no kind of window to try"));
            for kind in desktop.strip_kinds() {
                let build = build.clone();
                handle = cx.update(|cx| cx.open_window(options(kind), build)).await;
                if handle.is_ok() {
                    break;
                }
            }
            if let Ok(h) = &handle {
                let size = [width, HEIGHT];
                if let Ok(put) = h.update(cx, |_, w, _| desktop.strip_placer(w, place, size)) {
                    put();
                }
            }
            let _ = this.update(cx, |v, cx| match handle {
                Ok(h) => {
                    v.strip = Some(h.into());
                    // It may have been closed again while it was opening.
                    if !v.session.settings.compact {
                        v.close_strip(cx);
                    }
                }
                Err(_) => {
                    v.session.settings.compact = false;
                    v.show_main(cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Takes the strip away. The main window stays as it is.
    pub fn close_strip(&mut self, cx: &mut Context<Self>) {
        self.session.settings.compact = false;
        if let Some(h) = self.strip.take() {
            // Deferred, because this may be running inside one of that window's own events.
            cx.defer(move |cx| {
                let _ = h.update(cx, |_, window, _| window.remove_window());
            });
        }
        cx.notify();
    }
}

impl Strip {
    fn leave(&self, show_main: bool, cx: &mut Context<Self>) {
        let vitals = self.vitals.clone();
        cx.defer(move |cx| {
            vitals.update(cx, |v, cx| {
                v.close_strip(cx);
                // Without a tray icon the main window is the only way back.
                if show_main || !v.has_icon() {
                    v.show_main(cx);
                }
                v.session.save_settings();
            });
        });
    }
}

fn item(label: &'static str, width: f32) -> Div {
    div()
        .w(px(width))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.))
        .child(div().text_size(px(11.)).text_color(rgb(INK3)).child(label))
}

fn level(value: f32, warn: f32) -> Div {
    div()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(if value >= warn { WARN } else { INK }))
        .child(percent(value))
}

impl Render for Strip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let v = self.vitals.read(cx);
        let s = &v.session.snap;
        let spark = |metric: usize, area: &chart::Area| {
            let values = v.session.charts.recent(metric, POINTS / 2);
            let series = vec![Series { values, peaks: Vec::new(), color: rgb(BLUE) }];
            let marks = Marks { hover: None, pinned: None };
            div().w(px(44.)).h(px(20.)).ml_auto().mr(px(14.)).child(chart::lines(
                series,
                POINTS / 2,
                100.0,
                marks,
                rgba(0),
                area.clone(),
            ))
        };
        let memory = pct(s.mem_used, s.mem_total);
        let mut items = vec![
            item("CPU", 122.).child(level(s.cpu, 95.)).child(spark(CPU, &self.areas[0])),
            item("Memory", 98.).child(level(memory, 90.)),
        ];
        if let Some(g) = &s.gpu {
            items.push(
                item("GPU", 152.)
                    .child(level(g.util, 101.))
                    .child(
                        div()
                            .text_color(rgb(if g.temp >= 85 { WARN } else { INK2 }))
                            .child(format!("{}°", g.temp)),
                    )
                    .child(spark(GPU, &self.areas[1])),
            );
            items.push(item("VRAM", 88.).child(level(pct(g.vram_used, g.vram_total), 95.)));
        }
        // The last place goes to replies while there are any, otherwise to the network.
        let busy = v.session.lm.models.iter().any(|m| m.phase != Phase::Idle);
        items.push(match v.session.lm.live.tps.filter(|_| busy) {
            Some(t) => item("Reply", 118.).child(format!("{t:.1} tok/s")),
            None if busy => {
                item("Reply", 118.).child(div().text_color(rgb(INK2)).child("reading…"))
            }
            None => item("Net", 118.)
                .child(rate(v.session.charts.last(DOWN).max(v.session.charts.last(UP)))),
        });
        let glyph = |id: &'static str, shape: Shape, main: bool| {
            div()
                .id(id)
                .size(px(24.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(5.))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(0x2b2f38)))
                .child(icon(shape, INK2))
                .on_click(cx.listener(move |this, _, _, cx| this.leave(main, cx)))
        };
        div()
            .size_full()
            .flex()
            .items_center()
            .bg(rgb(CARD))
            .border_1()
            .border_color(rgb(0x363b45))
            .text_color(rgb(INK))
            .font_family(v.desktop.font())
            .text_size(px(12.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .pl(px(12.))
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .window_control_area(WindowControlArea::Drag)
                    .when(!v.desktop.can_hide(), |d| {
                        d.on_mouse_down(MouseButton::Left, |_, window, _| {
                            window.start_window_move()
                        })
                    })
                    .children(items),
            )
            .child(glyph("strip-open", Shape::Expand, true))
            .child(div().pr(px(6.)).child(glyph("strip-close", Shape::Close, false)))
    }
}
