//! The settings pop-over.

use super::Vitals;
use super::widgets::*;
use crate::core::alerts::{RULES, Rule};
use crate::core::ports::Extra;
use gpui::prelude::*;
use gpui::*;
use std::sync::atomic::Ordering;

/// An alert limit being typed.
pub struct LimitEdit {
    rule: usize,
    text: String,
    /// Nothing typed yet, so the first digit replaces the old value.
    fresh: bool,
}

impl Vitals {
    pub fn toggle_settings(&mut self, cx: &mut Context<Self>) {
        self.finish_edit();
        self.settings_open = !self.settings_open;
        if self.settings_open {
            // Can also be changed in Task Manager, so look again each time.
            self.starts_with_windows = self.os.autostart.enabled();
        }
        cx.notify();
    }

    pub fn toggle_token_stats(&mut self, cx: &mut Context<Self>) {
        let was = self.control.token_stats.fetch_xor(true, Ordering::Relaxed);
        self.settings.token_stats = !was;
        cx.notify();
    }

    /// Applies a typed limit, if there is a usable one.
    pub fn finish_edit(&mut self) {
        if let Some(e) = self.editing.take()
            && let Ok(at) = e.text.parse::<f64>()
        {
            self.settings.limits.0[e.rule].at = RULES[e.rule].clamp(at);
        }
    }

    /// Handles a key while a limit is being typed. Returns `false` when none is.
    pub fn edit_key(&mut self, key: &str) -> bool {
        let Some(e) = &mut self.editing else { return false };
        match key {
            "enter" | "tab" => self.finish_edit(),
            "escape" => self.editing = None,
            "backspace" | "delete" => {
                if std::mem::take(&mut e.fresh) {
                    e.text.clear()
                } else {
                    _ = e.text.pop()
                }
            }
            "." | "," if e.fresh || !e.text.contains('.') => {
                if std::mem::take(&mut e.fresh) {
                    e.text.clear();
                }
                e.text.push('.');
            }
            d if d.len() == 1 && d.as_bytes()[0].is_ascii_digit() => {
                if std::mem::take(&mut e.fresh) {
                    e.text.clear();
                }
                if e.text.len() < 5 {
                    e.text.push_str(d);
                }
            }
            _ => {}
        }
        true
    }

    fn limit_row(&self, i: usize, cx: &mut Context<Self>) -> Div {
        let (info, limit) = (&RULES[i], self.settings.limits.0[i]);
        let step = |glyph: &'static str, by: f64| {
            button(glyph, false).px(px(7.)).id((glyph, i)).on_click(cx.listener(
                move |this, _, _, cx| {
                    let l = &mut this.settings.limits.0[i];
                    // Lands on whole steps even after an odd typed value.
                    let steps = l.at / info.step;
                    let next =
                        if by > 0.0 { (steps + 0.01).floor() } else { (steps - 0.01).ceil() };
                    l.at = info.clamp((next + by) * info.step);
                    cx.notify();
                },
            ))
        };
        let edit = self.editing.as_ref().filter(|e| e.rule == i);
        let shown = match edit {
            Some(e) => e.text.clone(),
            None => format!("{}{}", limit.at, info.unit),
        };
        let value = div()
            .id(("limit", i))
            .w(px(62.))
            .h(px(22.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(5.))
            .border_1()
            .border_color(rgb(if edit.is_some() { BLUE } else { 0x363b45 }))
            .text_size(px(12.))
            .cursor_text()
            .child(div().when(edit.is_some_and(|e| e.fresh), |d| d.bg(rgb(0x2f5f9e))).child(shown))
            .when(edit.is_some_and(|e| !e.fresh), |d| {
                d.child(div().w(px(1.)).h(px(13.)).bg(rgb(INK)))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                let text = this.settings.limits.0[i].at.to_string();
                this.editing = Some(LimitEdit { rule: i, text, fresh: true });
                cx.notify();
            }));
        div()
            .h(px(24.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(px(12.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(if limit.on { INK } else { INK3 }))
                    .child(match info.rule {
                        Rule::Commit => self.os.words.commit_over,
                        _ => info.title,
                    }),
            )
            .when(limit.on, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .child(step("−", -1.0))
                        .child(value)
                        .child(step("+", 1.0)),
                )
            })
            .child(switch(limit.on).id(("limit-on", i)).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.settings.limits.0[i].on ^= true;
                    cx.notify();
                },
            )))
    }

    pub fn settings_panel(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let s = &self.settings;
        let speeds = [(500, "0.5s"), (1000, "1s"), (2000, "2s")].map(|(ms, label)| {
            button(label, s.interval_ms == ms)
                .id(label)
                .on_click(cx.listener(move |this, _, _, cx| this.set_interval(ms, cx)))
        });
        let test = button("Test", false).id("test-alert").on_click(cx.listener(|this, _, _, _| {
            if let Some(t) = &this.tray {
                t.notify("Alerts are working", "Vitals will use a notification like this one.");
            }
        }));
        let panel = div()
            .id("settings")
            .occlude()
            .absolute()
            .top(px(40.))
            .right(px(12.))
            .w(px(380.))
            .max_h(window.viewport_size().height - px(56.))
            .overflow_y_scroll()
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .rounded(px(10.))
            .bg(rgb(0x1c1f26))
            .border_1()
            .border_color(rgb(0x363b45))
            .shadow_lg()
            .child(line("Update every", None).child(div().flex().gap(px(2.)).children(speeds)))
            .when(self.os.desktop.can_pin(), |d| {
                d.child(
                    line("Keep on top", None).child(
                        switch(s.pinned)
                            .id("s-pin")
                            .on_click(cx.listener(|this, _, w, cx| this.toggle_pin(w, cx))),
                    ),
                )
            })
            .child(
                line(
                    "Alerts",
                    Some("Notifications when a limit is passed. Click a number to type one."),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .when(s.alerts, |d| d.child(test))
                        .child(switch(s.alerts).id("s-alerts").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.settings.alerts ^= true;
                                cx.notify();
                            },
                        ))),
                ),
            )
            .when(s.alerts, |d| {
                let rows = (0..RULES.len())
                    // Not for parts that don't say how warm they are.
                    .filter(|&i| match RULES[i].rule {
                        Rule::Heat(part) => self.snap.temps.iter().any(|t| t.part == part),
                        _ => true,
                    })
                    .map(|i| self.limit_row(i, cx));
                d.child(
                    div()
                        .flex_none()
                        .pl(px(12.))
                        .border_l_1()
                        .border_color(rgb(0x363b45))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .children(rows),
                )
            })
            .when_some(self.os.cpu_temp.as_ref().map(|x| x.state()), |d, state| {
                let on = matches!(state, Extra::On(_));
                d.child(
                    line("CPU temperature", Some(cpu_temp_note(state))).child(
                        switch(on)
                            .id("s-cpu-temp")
                            .when(state == Extra::Waiting, |d| d.opacity(0.4))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(x) = &this.os.cpu_temp {
                                    x.set(!on);
                                }
                                cx.notify();
                            })),
                    ),
                )
            })
            .child(
                line("Keep running when closed", Some("Stays in the tray, next to the clock"))
                    .child(switch(s.close_to_tray).id("s-tray").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.settings.close_to_tray ^= true;
                            cx.notify();
                        },
                    ))),
            )
            .child(
                line(self.os.words.start_at_login, Some("Opens in the tray when you sign in"))
                    .child(switch(self.starts_with_windows).id("s-startup").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.os.autostart.set(!this.starts_with_windows);
                            this.starts_with_windows = this.os.autostart.enabled();
                            cx.notify();
                        },
                    ))),
            )
            .child(
                line("LM Studio token stats", Some("Uses about 210 MB while a model is loaded"))
                    .child(
                        switch(s.token_stats)
                            .id("s-tokens")
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_token_stats(cx))),
                    ),
            );
        // Covers the window, so a click anywhere else closes the panel.
        div()
            .id("settings-backdrop")
            .absolute()
            .top(px(40.))
            .left_0()
            .right_0()
            .bottom_0()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.finish_edit();
                    this.settings_open = false;
                    cx.notify();
                }),
            )
            .child(panel.top(px(4.)).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.finish_edit();
                    cx.notify();
                    cx.stop_propagation();
                }),
            ))
    }
}

/// What the switch for the CPU's temperature says about itself.
fn cpu_temp_note(state: Extra) -> &'static str {
    match state {
        Extra::Off(None) => {
            "Optional. Windows asks for admin rights once, to add the PawnIO driver and a small helper service. Vitals itself stays without them."
        }
        Extra::On(None) => {
            "Read by a helper service. Turning this off removes it, for which Windows asks again. The PawnIO driver stays, and can be uninstalled in Windows' settings."
        }
        Extra::Waiting => "Waiting for Windows…",
        Extra::Off(Some(problem)) | Extra::On(Some(problem)) => problem,
    }
}

fn line(title: &'static str, note: Option<&'static str>) -> Div {
    div().flex_none().flex().items_center().justify_between().gap(px(12.)).child(
        div()
            .flex_1()
            .min_w_0()
            .child(title)
            .children(note.map(|n| div().text_size(px(11.)).text_color(rgb(INK2)).child(n))),
    )
}

fn switch(on: bool) -> Div {
    div()
        .w(px(34.))
        .h(px(18.))
        .flex_none()
        .p(px(2.))
        .flex()
        .when(on, |d| d.justify_end())
        .rounded(px(9.))
        .bg(rgb(if on { BLUE } else { 0x3a3f4a }))
        .cursor_pointer()
        .child(div().size(px(14.)).rounded_full().bg(rgb(if on { 0xffffff } else { 0xc3c8d1 })))
}
