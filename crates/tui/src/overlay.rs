//! What opens on top: the settings and the list of keys.

use crate::app::App;
use crate::lists::say;
use crate::style::*;
use crate::view::boxed;
use ratatui::Frame;
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Clear;
use vitals_adapters::releases;
use vitals_core::alerts::RULES;
use vitals_core::ports::Extra;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Overlay {
    /// With the selected row.
    Settings {
        row: usize,
    },
    Keys,
}

#[derive(Clone, Copy, PartialEq)]
enum Setting {
    Interval,
    Alerts,
    Rule(usize),
    CpuTemp,
    TokenStats,
    Icons,
    Updates,
}

const INTERVALS: [u64; 3] = [500, 1000, 2000];

const KEYS: [(&str, &str); 21] = [
    ("l h d w", "Live, last hour, day or week"),
    ("o y", "Last 30 days or year"),
    ("+ -", "Zoom in on the chosen moment, or out"),
    (", .", "Go back or forward by half the time shown"),
    ("← →", "Look back in time (Shift: faster)"),
    ("e", "The same moment on the next chart"),
    ("n b", "Next or last number in this chart"),
    ("Tab", "Next list"),
    ("↑ ↓", "Select in the list"),
    ("Enter", "Load or unload a model, open WSL or an alert"),
    ("c m g v i", "Sort by CPU, memory, GPU, VRAM, I/O"),
    ("f", "Find a program"),
    ("a", "Past alerts"),
    ("1 2 3", "Update every 0.5, 1 or 2 seconds"),
    ("Space", "Pause"),
    ("s", "Settings"),
    ("Esc", "Back"),
    ("q", "Quit"),
    ("", ""),
    ("Mouse", "Click a chart, or drag to zoom in. Click its title for more numbers."),
    ("", "Shift+drag selects text in most terminals."),
];

impl App {
    fn settings(&self) -> Vec<Setting> {
        let mut all = vec![Setting::Interval, Setting::Alerts];
        if self.session.settings.alerts {
            all.extend(self.session.rules().into_iter().map(Setting::Rule));
        }
        all.extend(self.os.cpu_temp.as_ref().map(|_| Setting::CpuTemp));
        all.extend([Setting::TokenStats, Setting::Icons, Setting::Updates]);
        all
    }

    pub fn overlay_key(&mut self, key: KeyCode) {
        let Some(Overlay::Settings { row }) = self.overlay else {
            self.overlay = None;
            return;
        };
        let all = self.settings();
        let row = row.min(all.len() - 1);
        let next = match key {
            KeyCode::Up => row.saturating_sub(1),
            KeyCode::Down => (row + 1).min(all.len() - 1),
            KeyCode::Char(' ') | KeyCode::Enter => {
                self.toggle(all[row]);
                row
            }
            KeyCode::Left | KeyCode::Char('-') => {
                self.adjust(all[row], -1);
                row
            }
            KeyCode::Right | KeyCode::Char('+' | '=') => {
                self.adjust(all[row], 1);
                row
            }
            KeyCode::Esc | KeyCode::Char('s' | 'S' | 'q' | 'Q') => {
                self.overlay = None;
                return;
            }
            _ => row,
        };
        self.overlay = Some(Overlay::Settings { row: next });
    }

    fn toggle(&mut self, what: Setting) {
        let s = &mut self.session;
        match what {
            Setting::Interval => self.adjust(what, 1),
            Setting::Alerts => s.settings.alerts ^= true,
            Setting::Rule(i) => s.settings.limits.0[i].on ^= true,
            Setting::TokenStats => s.toggle_token_stats(),
            Setting::Updates => s.settings.updates ^= true,
            Setting::Icons => {
                s.settings.icons = Some(!rich());
                set_rich(s.settings.icons);
            }
            Setting::CpuTemp => {
                if let Some(x) = &self.os.cpu_temp {
                    match x.state() {
                        Extra::Off(_) => x.set(true),
                        Extra::On(_) => x.set(false),
                        Extra::Waiting => {}
                    }
                }
            }
        }
    }

    fn adjust(&mut self, what: Setting, by: isize) {
        match what {
            Setting::Interval => {
                let now = INTERVALS.iter().position(|i| *i == self.session.interval()).unwrap_or(1);
                let next = (now as isize + by).rem_euclid(INTERVALS.len() as isize);
                self.session.set_interval(INTERVALS[next as usize]);
            }
            Setting::Rule(i) => self.session.nudge_limit(i, by as f64),
            _ => {}
        }
    }

    pub fn draw_overlay(&self, f: &mut Frame, area: Rect) {
        match self.overlay {
            None => {}
            Some(Overlay::Keys) => {
                let inner = popup(f, area, 58, KEYS.len() as u16, icon::KEYBOARD, "Keys");
                for (y, (key, what)) in (0..inner.height).zip(KEYS) {
                    let line =
                        Line::from(vec![Span::styled(format!("{key:<10}"), bold()), what.into()]);
                    f.render_widget(line, Rect { y: inner.y + y, height: 1, ..inner });
                }
            }
            Some(Overlay::Settings { row }) => self.draw_settings(f, area, row),
        }
    }

    fn draw_settings(&self, f: &mut Frame, area: Rect, row: usize) {
        let all = self.settings();
        let row = row.min(all.len() - 1);
        const NOTE: u16 = 4;
        let inner = popup(f, area, 60, all.len() as u16 + NOTE, icon::COG, "Settings");
        let visible = inner.height.saturating_sub(NOTE).max(1) as usize;
        let first = row.saturating_sub(visible - 1);
        for (y, (i, s)) in all.iter().enumerate().skip(first).take(visible).enumerate() {
            let (label, value) = self.setting(*s);
            let room = (inner.width as usize).saturating_sub(value.chars().count() + 1);
            let line = Line::from(format!("{label:<room$.room$} {value}"));
            let line = if i == row { line.style(chosen()) } else { line };
            f.render_widget(line, Rect { y: inner.y + y as u16, height: 1, ..inner });
        }
        let used = (visible.min(all.len()) as u16 + 1).min(inner.height);
        let note = Rect { y: inner.y + used, height: inner.height - used, ..inner };
        say(f, note, &self.setting_note(all[row]));
    }

    fn setting(&self, what: Setting) -> (String, String) {
        let on = |on: bool| match (rich(), on) {
            (false, true) => "[x]".into(),
            (false, false) => "[ ]".into(),
            (_, true) => icon(icon::SWITCH_ON),
            (_, false) => icon(icon::SWITCH_OFF),
        };
        let s = &self.session;
        match what {
            Setting::Interval => {
                ("Update every".into(), format!("‹ {} s ›", s.interval() as f32 / 1000.0))
            }
            Setting::Alerts => ("Alerts".into(), on(s.settings.alerts)),
            Setting::Rule(i) => {
                let l = s.settings.limits.0[i];
                let value = match l.on {
                    true => format!("‹ {}{} › {}", l.at, RULES[i].unit, on(true)),
                    false => on(false),
                };
                (format!("  {}", s.rule_title(i)), value)
            }
            Setting::TokenStats => ("LM Studio token stats".into(), on(s.token_stats())),
            Setting::Icons => ("Icons and smooth charts".into(), on(rich())),
            Setting::Updates => ("Look for new versions".into(), on(s.settings.updates)),
            Setting::CpuTemp => {
                let state = self.os.cpu_temp.as_ref().map(|x| x.state());
                let value = match state {
                    Some(Extra::Waiting) => "…".into(),
                    state => on(matches!(state, Some(Extra::On(_)))),
                };
                ("CPU temperature".into(), value)
            }
        }
    }

    fn setting_note(&self, what: Setting) -> String {
        let text = match what {
            Setting::Interval => "Change with ← and →.",
            Setting::Alerts => "Shown at the bottom, with the terminal's bell.",
            Setting::Rule(_) => "Space switches it, ← and → move the limit.",
            Setting::TokenStats => "Uses about 210 MB while a model is loaded.",
            Setting::Icons => "Needs a Nerd Font. Turn it off if you see boxes instead of icons.",
            Setting::CpuTemp => self.os.cpu_temp.as_ref().map_or("", |x| x.state().note()),
            Setting::Updates => {
                let what = match self.session.newer_version() {
                    Some(new) => format!("Version {new} is at {}.", releases::PAGE),
                    None => self.session.updates_note().into(),
                };
                return format!("{what} This is {}.", vitals_core::VERSION);
            }
        };
        text.into()
    }
}

/// An empty box in the middle of the screen. Returns the room inside.
fn popup(f: &mut Frame, area: Rect, width: u16, height: u16, symbol: char, title: &str) -> Rect {
    let (w, h) = ((width + 4).min(area.width), (height + 2).min(area.height));
    let at = Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h);
    f.render_widget(Clear, at);
    let inner = boxed(
        f,
        at,
        Line::styled(format!(" {}{title} ", icon(symbol)), chosen()),
        vec![Line::styled("Esc closes", dim())],
    );
    Rect { x: inner.x + 1, width: inner.width.saturating_sub(2), ..inner }
}
