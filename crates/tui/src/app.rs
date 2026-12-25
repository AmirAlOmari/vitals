//! What the terminal version remembers beyond the session, and what the keys and the mouse do.

use crate::overlay::Overlay;
use crate::plot;
use ratatui::crossterm::event::*;
use ratatui::layout::{Position, Rect};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use vitals_core::alerts::Alert;
use vitals_core::model::Snapshot;
use vitals_core::ports::{GuestWatch, Os};
use vitals_core::session::Session;
use vitals_core::settings::Sort;
use vitals_core::timeline::{Chart, Detail, Range};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tab {
    Processes,
    Temperatures,
    Alerts,
    Requests,
    Models,
    Speed,
}

impl Tab {
    pub const SYSTEM: [Tab; 3] = [Tab::Processes, Tab::Temperatures, Tab::Alerts];
    pub const LM: [Tab; 3] = [Tab::Requests, Tab::Models, Tab::Speed];
    pub const ALL: [Tab; 6] =
        [Tab::Processes, Tab::Temperatures, Tab::Alerts, Tab::Requests, Tab::Models, Tab::Speed];

    pub fn label(self) -> &'static str {
        match self {
            Tab::Processes => "Processes",
            Tab::Temperatures => "Temperatures",
            Tab::Alerts => "Alerts",
            Tab::Requests => "Requests",
            Tab::Models => "Models",
            Tab::Speed => "Speed by length",
        }
    }

    /// For when the others leave little room.
    pub fn short_label(self) -> &'static str {
        match self {
            Tab::Temperatures => "Temps",
            Tab::Speed => "Speed",
            _ => self.label(),
        }
    }
}

/// Something on screen that can be clicked.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Target {
    Range(Range),
    /// Back to the latest readings.
    Latest,
    ZoomOut,
    /// Whether forward in time.
    Move(bool),
    Tab(Tab),
    Chart(Chart),
    /// The title of a chart, for its next number.
    Title(Chart),
    /// The rows of a list, which starts with this one.
    List(Tab, usize),
}

/// How long an alert stays on screen.
const ALERT_TIME: Duration = Duration::from_secs(30);

pub struct App {
    pub session: Session,
    pub os: Os,
    /// The list that the keys act on, and the one last shown for each half of the screen.
    pub tab: Tab,
    pub system_tab: Tab,
    pub lm_tab: Tab,
    /// The selected row of each list.
    pub selected: [usize; Tab::ALL.len()],
    /// How many rows each list had when it was last drawn.
    pub rows: [usize; Tab::ALL.len()],
    /// The first visible row of each list.
    pub offset: [usize; Tab::ALL.len()],
    /// The model picked out in the speed chart. The latest one unless chosen.
    pub focus: Option<String>,
    /// The key of the selected model, which may move to another row.
    pub model: Option<String>,
    pub detail: Option<Detail>,
    /// The chart that a moment chosen with the keys belongs to.
    pub chart: Chart,
    /// Where on a chart the mouse button went down, and where the mouse is now, in slots.
    pub drag: Option<(Chart, usize, usize)>,
    pub overlay: Option<Overlay>,
    pub alerts: VecDeque<(Alert, Instant)>,
    /// A busy copy that was asked to unload once.
    pub confirm_unload: Option<String>,
    /// Whether keys go into the name to look for.
    pub typing: bool,
    /// The Linux side of the process list, while it is open.
    pub guests: Option<Box<dyn GuestWatch>>,
    /// Where things were drawn last.
    pub targets: Vec<(Rect, Target)>,
    /// Set by other threads when there is something new to show.
    wake: Arc<AtomicBool>,
    pub bell: bool,
    pub quit: bool,
}

impl App {
    pub fn new(session: Session, os: Os) -> Self {
        Self {
            session,
            os,
            tab: Tab::Processes,
            system_tab: Tab::Processes,
            lm_tab: Tab::Requests,
            selected: Default::default(),
            rows: Default::default(),
            offset: Default::default(),
            focus: None,
            model: None,
            detail: None,
            chart: Chart::Cpu,
            drag: None,
            overlay: None,
            alerts: VecDeque::new(),
            confirm_unload: None,
            typing: false,
            guests: None,
            targets: Vec::new(),
            wake: Arc::default(),
            bell: false,
            quit: false,
        }
    }

    pub fn on_sample(&mut self, s: Snapshot) {
        for a in self.session.on_sample(s) {
            self.alerts.push_back((a, Instant::now()));
            self.bell = true;
        }
        self.alerts.retain(|a| a.1.elapsed() < ALERT_TIME);
        if self.tab == Tab::Alerts {
            self.session.new_alerts = 0;
        }
    }

    /// Whether another thread has changed something.
    pub fn on_wake(&mut self) -> bool {
        let woken = self.wake.swap(false, Ordering::Relaxed);
        if woken {
            self.session.refresh_models();
        }
        woken
    }

    /// Returns whether the screen has to be drawn again.
    pub fn on_event(&mut self, e: Event) -> bool {
        match e {
            Event::Key(k) if k.kind != KeyEventKind::Release => self.on_key(k),
            Event::Mouse(m) => return self.on_mouse(m),
            Event::Resize(..) => {}
            _ => return false,
        }
        true
    }

    fn on_key(&mut self, k: KeyEvent) {
        if k.modifiers.contains(KeyModifiers::CONTROL) {
            self.quit |= k.code == KeyCode::Char('c');
            return;
        }
        if self.overlay.is_some() {
            return self.overlay_key(k.code);
        }
        if self.typing && self.find_key(k.code) {
            return;
        }
        let far = if k.modifiers.contains(KeyModifiers::SHIFT) { 10 } else { 1 };
        match k.code {
            KeyCode::Char(c) => self.on_letter(c.to_ascii_lowercase()),
            KeyCode::Tab => self.next_tab(1),
            KeyCode::BackTab => self.next_tab(Tab::ALL.len() - 1),
            KeyCode::Left => self.look_back(far),
            KeyCode::Right => self.look_back(-far),
            KeyCode::Up => self.select(-1),
            KeyCode::Down => self.select(1),
            KeyCode::PageUp => self.select(-10),
            KeyCode::PageDown => self.select(10),
            KeyCode::Home => self.select(isize::MIN / 2),
            KeyCode::End => self.select(isize::MAX / 2),
            KeyCode::Enter => self.act(),
            KeyCode::Esc => {
                if self.detail.take().is_some() {
                } else if self.session.charts.zoomed() {
                    self.session.charts.unzoom();
                } else if self.session.find.take().is_some() {
                } else {
                    self.alerts.clear();
                }
                self.confirm_unload = None;
            }
            _ => {}
        }
    }

    fn on_letter(&mut self, c: char) {
        match c {
            'q' => self.quit = true,
            ' ' => self.session.toggle_pause(),
            '1' => self.session.set_interval(500),
            '2' => self.session.set_interval(1000),
            '3' => self.session.set_interval(2000),
            'c' => self.sort(Sort::Cpu),
            'm' => self.sort(Sort::Mem),
            'g' => self.sort(Sort::Gpu),
            'v' => self.sort(Sort::Vram),
            'i' => self.sort(Sort::Io),
            'f' | '/' => {
                self.open(Tab::Processes);
                self.session.find.get_or_insert_default();
                self.typing = true;
            }
            'a' => self.open(Tab::Alerts),
            'l' => self.session.charts.set_range(Range::Live),
            'h' => self.session.charts.set_range(Range::Hour),
            'd' => self.session.charts.set_range(Range::Day),
            'w' => self.session.charts.set_range(Range::Week),
            'o' => self.session.charts.set_range(Range::Month),
            'y' => self.session.charts.set_range(Range::Year),
            '+' | '=' => self.zoom(true),
            '-' => self.zoom(false),
            ',' | '<' => self.session.charts.move_by_half(false),
            '.' | '>' => self.session.charts.move_by_half(true),
            'e' => self.next_chart(),
            'n' => self.session.charts.next(self.chart, true),
            'b' => self.session.charts.next(self.chart, false),
            's' => self.overlay = Some(Overlay::Settings { row: 0 }),
            '?' => self.overlay = Some(Overlay::Keys),
            _ => {}
        }
    }

    /// Keeps what was found, unless nothing was typed.
    fn stop_typing(&mut self) {
        self.typing = false;
        self.session.find.take_if(|f| f.trim().is_empty());
    }

    /// Handles a key while the name of a program is being typed, unless it is one for the list.
    fn find_key(&mut self, key: KeyCode) -> bool {
        // Something else has taken the place of the list.
        if self.tab != Tab::Processes || self.detail.is_some() {
            self.stop_typing();
            return false;
        }
        let Some(text) = &mut self.session.find else { return false };
        match key {
            KeyCode::Esc => (self.session.find, self.typing) = (None, false),
            // What was found stays, and letters are shortcuts again.
            KeyCode::Enter | KeyCode::Tab => self.stop_typing(),
            KeyCode::Backspace => _ = text.pop(),
            KeyCode::Char(c) if text.chars().count() < 40 => text.push(c),
            KeyCode::Char(_) => {}
            _ => return false,
        }
        self.selected[Tab::Processes as usize] = 0;
        true
    }

    fn zoom(&mut self, closer: bool) {
        self.session.charts.zoom(closer, self.detail.as_ref().map(|d| d.t));
    }

    fn sort(&mut self, by: Sort) {
        self.session.settings.sort = by;
        self.selected[Tab::Processes as usize] = 0;
        self.open(Tab::Processes);
    }

    pub fn open(&mut self, tab: Tab) {
        self.tab = tab;
        if Tab::SYSTEM.contains(&tab) {
            self.system_tab = tab;
            self.detail = None;
        } else {
            self.lm_tab = tab;
        }
        if tab == Tab::Alerts {
            self.session.new_alerts = 0;
        }
        self.confirm_unload = None;
        self.typing = false;
    }

    fn next_tab(&mut self, by: usize) {
        self.open(Tab::ALL[(self.tab as usize + by) % Tab::ALL.len()]);
    }

    /// Moves the chosen moment, by columns on the chart, and shows what was busy then.
    fn look_back(&mut self, columns: isize) {
        let charts = &self.session.charts;
        let slots = charts.slots();
        let chart = self.targets.iter().find(|t| t.1 == Target::Chart(self.chart));
        let width = chart.map_or(slots, |t| t.0.width.max(1) as usize);
        let step = slots.div_ceil(width) as isize;
        let now = self.detail.as_ref().and_then(|d| charts.back_of(d.t, self.session.interval()));
        let next = match now {
            Some(back) => (back as isize + columns * step).clamp(0, slots as isize - 1) as usize,
            None => 0,
        };
        self.explain(self.chart, next);
    }

    fn explain(&mut self, chart: Chart, back: usize) {
        // Before the first reading there is nothing to look at, so stay where we are.
        if let Some(d) = self.session.charts.explain(chart, back) {
            self.chart = chart;
            self.detail = Some(d);
            self.tab = self.system_tab;
        }
    }

    /// Looks at the same moment from another chart, which has its own peak nearby.
    fn next_chart(&mut self) {
        let mut charts = Chart::ALL.into_iter().chain([Chart::Lm]).cycle();
        self.chart = charts.find(|c| *c == self.chart).and(charts.next()).unwrap_or(Chart::Cpu);
        let interval = self.session.interval();
        let back = self.detail.as_ref().and_then(|d| self.session.charts.back_of(d.t, interval));
        self.explain(self.chart, back.unwrap_or(0));
    }

    fn select(&mut self, by: isize) {
        let i = self.tab as usize;
        let last = self.rows[i].saturating_sub(1) as isize;
        self.selected[i] = (self.selected[i] as isize).saturating_add(by).clamp(0, last) as usize;
        self.confirm_unload = None;
        match self.tab {
            Tab::Models => self.model = self.model_at(self.selected[i]),
            Tab::Speed => {
                let speeds = self.session.lm.speed_by_length(None);
                self.focus = speeds.and_then(|s| s.models.into_iter().nth(self.selected[i]));
            }
            Tab::Processes | Tab::Temperatures | Tab::Alerts => self.detail = None,
            Tab::Requests => {}
        }
    }

    fn model_at(&self, row: usize) -> Option<String> {
        self.session.lm.model_lines().ok()?.into_iter().nth(row).map(|l| l.key)
    }

    /// Enter: opens WSL in the process list, shows the time of an alert, and loads or unloads the
    /// selected model.
    fn act(&mut self) {
        match self.tab {
            Tab::Processes => self.toggle_guests(),
            Tab::Alerts => self.look_at_alert(),
            Tab::Models => self.change_model(),
            _ => {}
        }
    }

    fn look_at_alert(&mut self) {
        // The newest is on top.
        let past = &self.session.past_alerts;
        let Some(i) = past.len().checked_sub(self.selected[Tab::Alerts as usize] + 1) else {
            return;
        };
        let Some(alert) = past.get(i).cloned() else { return };
        self.detail = self.session.look_at(&alert);
        // That of the temperatures is only there with their list.
        if let Some(chart) = alert.alert.chart.filter(|c| *c != Chart::Temps) {
            self.chart = chart;
        }
    }

    fn toggle_guests(&mut self) {
        let Some(guests) = &self.os.guests else { return };
        let row = self.selected[Tab::Processes as usize];
        let procs = self.session.sorted_procs();
        if self.guests.is_some() {
            self.guests = None;
        } else if procs.get(row).is_some_and(|p| guests.is_host_process(&p.name)) {
            self.guests = Some(guests.watch(self.session.snap.cores.len()));
        }
    }

    fn change_model(&mut self) {
        // One at a time. LM Studio can't cancel a load.
        if self.session.lm.action.is_some() {
            return;
        }
        let Ok(lines) = self.session.lm.model_lines() else { return };
        let row = self.selected[Tab::Models as usize];
        let Some(line) = lines.into_iter().nth(row).filter(|l| l.on_disk) else { return };
        if line.busy && self.confirm_unload != line.instance {
            self.confirm_unload = line.instance;
            return;
        }
        self.confirm_unload = None;
        self.model = Some(line.key.clone());
        let wake = self.wake.clone();
        self.session.change_model(line.key, line.instance, move || {
            wake.store(true, Ordering::Relaxed);
        });
    }

    /// The slot at a column of the screen, which may be left or right of the chart.
    fn slot_at(&self, chart: Chart, column: u16) -> Option<usize> {
        let area = self.targets.iter().find(|t| t.1 == Target::Chart(chart))?.0;
        let x = column.clamp(area.x, area.right() - 1) - area.x;
        Some(plot::slot_at(x, area.width, self.session.charts.slots()))
    }

    fn on_mouse(&mut self, m: MouseEvent) -> bool {
        let at = Position::new(m.column, m.row);
        if !matches!(m.kind, MouseEventKind::Drag(_) | MouseEventKind::Up(_)) {
            self.drag = None;
        }
        match m.kind {
            _ if self.overlay.is_some() => {
                let closes = matches!(m.kind, MouseEventKind::Down(_));
                if closes {
                    self.overlay = None;
                }
                return closes;
            }
            MouseEventKind::Down(MouseButton::Left) => {
                let Some(&(area, target)) = self.targets.iter().find(|t| t.0.contains(at)) else {
                    return false;
                };
                match target {
                    Target::Range(r) => self.session.charts.set_range(r),
                    Target::Latest => self.session.charts.unzoom(),
                    Target::ZoomOut => self.session.charts.zoom(false, None),
                    Target::Move(forward) => self.session.charts.move_by_half(forward),
                    Target::Tab(t) => self.open(t),
                    Target::Title(c) => {
                        self.chart = c;
                        self.session.charts.next(c, true);
                    }
                    Target::Chart(c) => {
                        if let Some(back) = self.slot_at(c, at.x) {
                            self.explain(c, back);
                            self.drag = Some((c, back, back));
                        }
                    }
                    Target::List(tab, first) => {
                        self.tab = tab;
                        let row = first + (at.y - area.y) as usize;
                        if row < self.rows[tab as usize] {
                            self.selected[tab as usize] = row;
                            self.select(0);
                        }
                    }
                }
            }
            MouseEventKind::Drag(MouseButton::Left) if self.session.charts.can_zoom() => {
                let Some((chart, from, to)) = self.drag else { return false };
                let now = self.slot_at(chart, at.x).unwrap_or(to);
                self.drag = Some((chart, from, now));
                return now != to;
            }
            MouseEventKind::Up(MouseButton::Left) => {
                let Some((_, from, to)) = self.drag.take().filter(|d| d.1 != d.2) else {
                    return false;
                };
                self.session.charts.select(from, to);
                self.detail = None;
            }
            MouseEventKind::ScrollUp => self.select(-3),
            MouseEventKind::ScrollDown => self.select(3),
            _ => return false,
        }
        true
    }
}
