//! The settings pop-over.

use super::Vitals;
use super::widgets::*;
use crate::win;
use gpui::prelude::*;
use gpui::*;
use std::sync::atomic::Ordering;

impl Vitals {
    pub fn toggle_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_open = !self.settings_open;
        if self.settings_open {
            // Can also be changed in Task Manager, so look again each time.
            self.starts_with_windows = win::starts_with_windows();
        }
        cx.notify();
    }

    pub fn toggle_token_stats(&mut self, cx: &mut Context<Self>) {
        let was = self.control.token_stats.fetch_xor(true, Ordering::Relaxed);
        self.settings.token_stats = !was;
        cx.notify();
    }

    pub fn settings_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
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
            .w(px(330.))
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .rounded(px(10.))
            .bg(rgb(0x1c1f26))
            .border_1()
            .border_color(rgb(0x363b45))
            .shadow_lg()
            .child(
                line("Update every", None).child(div().flex().gap(px(2.)).children(speeds)),
            )
            .child(line("Keep on top", None).child(switch(s.pinned).id("s-pin").on_click(
                cx.listener(|this, _, w, cx| this.toggle_pin(w, cx)),
            )))
            .child(
                line(
                    "Alerts",
                    Some("Memory nearly used up, a model that doesn't fit in VRAM, a GPU at 85 °C, or a drive with under 20 GB free"),
                )
                .child(div().flex().items_center().gap(px(6.)).when(s.alerts, |d| d.child(test)).child(
                    switch(s.alerts).id("s-alerts").on_click(cx.listener(|this, _, _, cx| {
                        this.settings.alerts ^= true;
                        cx.notify();
                    })),
                )),
            )
            .child(
                line("Keep running when closed", Some("Stays in the tray, next to the clock")).child(
                    switch(s.close_to_tray).id("s-tray").on_click(cx.listener(|this, _, _, cx| {
                        this.settings.close_to_tray ^= true;
                        cx.notify();
                    })),
                ),
            )
            .child(
                line("Start with Windows", Some("Opens in the tray when you sign in")).child(
                    switch(self.starts_with_windows).id("s-startup").on_click(cx.listener(
                        |this, _, _, cx| {
                            win::set_starts_with_windows(!this.starts_with_windows);
                            this.starts_with_windows = win::starts_with_windows();
                            cx.notify();
                        },
                    )),
                ),
            )
            .child(
                line("LM Studio token stats", Some("Uses about 210 MB while a model is loaded")).child(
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
                    this.settings_open = false;
                    cx.notify();
                }),
            )
            .child(panel.top(px(4.)).on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()))
    }
}

fn line(title: &'static str, note: Option<&'static str>) -> Div {
    div().flex().items_center().justify_between().gap(px(12.)).child(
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
