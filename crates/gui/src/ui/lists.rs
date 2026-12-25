//! What the process list can be searched for, and the list of past alerts.

use super::Vitals;
use super::widgets::*;
use gpui::prelude::*;
use gpui::*;
use vitals_core::alerts::PastAlert;
use vitals_core::timeline::Chart;

/// What the card at the bottom left shows.
#[derive(Clone, Copy, PartialEq)]
pub enum List {
    Processes,
    Temperatures,
    Alerts,
}

/// The rows of cards. A small window can't show them all.
const DISK_AND_NETWORK: usize = 1;
pub const LISTS: usize = 2;

/// More would be a name nobody has.
const LONGEST: usize = 40;

impl Vitals {
    pub(super) fn show_list(&mut self, list: List, cx: &mut Context<Self>) {
        self.list = list;
        self.detail = None;
        self.typing = false;
        if list == List::Alerts {
            self.session.new_alerts = 0;
        }
        cx.notify();
    }

    // ---- searching ----

    /// Starts looking for a program, or goes on with it.
    pub(super) fn start_find(&mut self, cx: &mut Context<Self>) {
        self.show_list(List::Processes, cx);
        self.session.find.get_or_insert_default();
        self.typing = true;
        self.scroll.scroll_to_top_of_item(LISTS);
    }

    pub(super) fn end_find(&mut self, cx: &mut Context<Self>) {
        self.session.find = None;
        self.typing = false;
        cx.notify();
    }

    /// Keeps what was found, unless nothing was typed.
    fn stop_typing(&mut self) {
        self.typing = false;
        self.session.find.take_if(|f| f.trim().is_empty());
    }

    /// Handles a key while a name is being typed. Returns `false` when none is.
    pub(super) fn find_key(&mut self, key: &Keystroke, cx: &mut Context<Self>) -> bool {
        // The settings are in front of it.
        if !self.typing || self.settings_open {
            return false;
        }
        // The programs of a moment have taken its place.
        if self.detail.is_some() {
            self.stop_typing();
            return false;
        }
        let Some(text) = &mut self.session.find else { return false };
        match key.key.as_str() {
            "escape" => self.end_find(cx),
            // What was found stays, and letters are shortcuts again.
            "enter" | "tab" => self.stop_typing(),
            "backspace" => _ = text.pop(),
            _ => {
                let typed = key.key_char.as_deref().unwrap_or_default();
                if !typed.contains(char::is_control) && text.chars().count() < LONGEST {
                    text.push_str(typed);
                }
            }
        }
        cx.notify();
        true
    }

    /// The head of the names: what is being looked for, or a button to start with that.
    pub(super) fn find_box(&self, cx: &mut Context<Self>) -> Div {
        let Some(text) = &self.session.find else {
            let start = button("Find", false)
                .id("find")
                .on_click(cx.listener(|this, _, _, cx| this.start_find(cx)));
            return name_cell().flex().items_center().gap(px(4.)).child("Name").child(start);
        };
        let hint = text.is_empty().then(|| div().text_color(rgb(INK3)).child("Name to find"));
        let field = div()
            .id("find-text")
            .min_w(px(90.))
            .h(px(22.))
            .px(px(7.))
            .flex()
            .items_center()
            .overflow_hidden()
            .rounded(px(5.))
            .border_1()
            .border_color(rgb(if self.typing { BLUE } else { 0x363b45 }))
            .cursor_text()
            .text_color(rgb(INK))
            .child(div().whitespace_nowrap().child(text.clone()))
            .when(self.typing, |d| d.child(div().w(px(1.)).h(px(13.)).bg(rgb(INK))))
            .children(hint)
            .on_click(cx.listener(|this, _, _, cx| this.start_find(cx)));
        let close = div()
            .id("find-close")
            .flex_none()
            .size(px(22.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(5.))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(0x2b2f38)))
            .child(icon(Shape::Close, INK2))
            .on_click(cx.listener(|this, _, _, cx| this.end_find(cx)));
        name_cell().flex().items_center().gap(px(2.)).child(field).child(close)
    }

    // ---- past alerts ----

    pub(super) fn past_alerts(&self, card: Div, cx: &mut Context<Self>) -> Div {
        let past = &self.session.past_alerts;
        if past.is_empty() {
            return card.child(empty(self.session.no_alerts()));
        }
        let rows = past.iter().rev().enumerate().map(|(i, p)| {
            let looked_at = p.clone();
            div()
                .id(("alert", i))
                .flex_none()
                .py(px(5.))
                .px(px(6.))
                .flex()
                .gap(px(10.))
                .rounded(px(4.))
                .text_size(px(12.))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(PICKED)))
                .on_click(cx.listener(move |this, _, _, cx| this.look_at(&looked_at, cx)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(p.alert.title.clone())
                        .child(div().text_color(rgb(INK2)).child(p.alert.body.clone())),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(rgb(INK3))
                        .child(self.session.charts.moment(p.at, &*self.session.time)),
                )
        });
        card.child(list_note("Click one to see that time in the charts.")).child(
            div()
                .id("alert-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .children(rows),
        )
    }

    fn look_at(&mut self, past: &PastAlert, cx: &mut Context<Self>) {
        self.detail = self.session.look_at(past);
        // Slots now stand for other times.
        self.hover = None;
        self.drag = None;
        match past.alert.chart {
            // Its chart is in this card.
            Some(Chart::Temps) => {
                self.list = List::Temperatures;
                self.detail = None;
            }
            Some(Chart::Disk | Chart::Net) => self.scroll.scroll_to_top_of_item(DISK_AND_NETWORK),
            Some(_) => self.scroll.scroll_to_top_of_item(0),
            None => {}
        }
        cx.notify();
    }
}

pub(super) fn list_note(text: impl Into<SharedString>) -> Div {
    div().flex_none().py(px(3.)).text_size(px(12.)).text_color(rgb(INK2)).child(text.into())
}
