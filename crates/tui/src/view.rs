//! Where everything goes, from a small SSH window to a full screen.

use crate::app::{App, Tab, Target};
use crate::style::*;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType};
use vitals_core::format::duration;
use vitals_core::insight::Tone;
use vitals_core::timeline::{Chart, Range};

pub fn draw(f: &mut Frame, app: &mut App) {
    app.targets.clear();
    let [head, body, foot] =
        Layout::vertical([Constraint::Length(1), Constraint::Fill(1), Constraint::Length(1)])
            .areas(f.area());
    app.header(f, head);
    app.footer(f, foot);
    if body.width >= 150 && body.height >= 36 {
        app.wide(f, body);
    } else {
        app.narrow(f, body);
    }
    app.draw_overlay(f, body);
}

/// `n` areas side by side. Unlike with equal shares, every column of the screen is used.
pub fn columns(area: Rect, n: usize) -> Vec<Rect> {
    Layout::horizontal(vec![Constraint::Fill(1); n]).split(area).to_vec()
}

/// Draws a box and returns the room inside. Of the notes for its right corner, which come longest
/// first, it takes the first that fits.
pub fn boxed(f: &mut Frame, area: Rect, title: Line, notes: Vec<Line<'static>>) -> Rect {
    let room = (area.width as usize).saturating_sub(title.width() + 5);
    let note = notes.into_iter().find(|n| n.width() <= room);
    let mut block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(faint()))
        // Otherwise titles without a colour take the border's.
        .title_style(Style::new().fg(Color::Reset))
        .title_top(title);
    if let Some(mut n) = note.filter(|n| n.width() > 0) {
        n.spans.insert(0, " ".into());
        n.spans.push(" ".into());
        block = block.title_top(n.right_aligned());
    }
    let inner = block.inner(area);
    f.render_widget(block, area);
    inner
}

impl App {
    fn header(&mut self, f: &mut Frame, area: Rect) {
        let s = &self.session.snap;
        let state = match (self.session.paused(), s.mem_total) {
            (true, _) => {
                Span::styled(format!("{}Paused", icon(icon::PAUSE)), bold().fg(tone(Tone::Warn)))
            }
            (_, 0) => Span::styled("Starting…", dim()),
            _ => Span::styled(format!("Up {}", duration(s.uptime_s)), dim()),
        };
        let name = Span::styled(format!(" {}Vitals", icon(icon::HEART_PULSE)), bold());
        let mut left = Line::from(vec![name, "  ".into(), state]);
        let charts = &self.session.charts;
        // The settings say where to get it.
        if let Some(new) = self.session.newer_version().filter(|_| !charts.zoomed()) {
            let new = Span::styled(format!("  {new} is out"), Style::new().fg(blue()));
            if area.width >= 72 {
                left.spans.push(new);
            }
        }
        let taken = area.x + (left.width() as u16 + 1).max(28);
        f.render_widget(left, area);
        // From right to left.
        let switches: Vec<(String, bool, Target)> = match charts.zoom_label(&*self.session.time) {
            Some(label) => vec![
                (" × ".into(), false, Target::Latest),
                (" − ".into(), false, Target::ZoomOut),
                (" › ".into(), false, Target::Move(true)),
                (format!(" {label} "), true, Target::Latest),
                (" ‹ ".into(), false, Target::Move(false)),
            ],
            None => {
                let ranges = Range::ALL.into_iter().rev();
                let switch = |(range, label)| {
                    (format!(" {label} "), charts.range == range, Target::Range(range))
                };
                ranges.map(switch).collect()
            }
        };
        let mut right = area.right();
        for (label, on, target) in switches {
            let label = Span::styled(label, if on { chosen() } else { dim() });
            let width = label.width() as u16;
            // Rather no switch than one on top of the name.
            if right < taken + width {
                break;
            }
            right -= width;
            let at = Rect::new(right, area.y, width, 1);
            f.render_widget(label, at);
            self.targets.push((at, target));
        }
    }

    fn footer(&self, f: &mut Frame, area: Rect) {
        if let Some((a, _)) = self.alerts.back() {
            let style = bold().fg(tone(Tone::Warn));
            let more = match self.alerts.len() {
                1 => String::new(),
                n => format!("  (+{} more)", n - 1),
            };
            let text = format!("  {}{more}", a.body);
            let line = Line::from(vec![
                Span::styled(
                    format!(" {}{}", if rich() { icon(icon::ALERT) } else { "! ".into() }, a.title),
                    style,
                ),
                text.into(),
            ]);
            return f.render_widget(line, area);
        }
        let act = match self.tab {
            Tab::Models => Some(("Enter", "load or unload")),
            Tab::Alerts => Some(("Enter", "show that time")),
            Tab::Processes if self.os.guests.is_some() => Some(("Enter", "open WSL")),
            _ => None,
        };
        let keys = [("q", "quit"), ("?", "keys"), ("s", "settings"), ("Tab", "next list")];
        let more = [("←→", "look back"), ("↑↓", "select"), ("f", "find")];
        let mut line = Line::default();
        for (key, what) in keys.into_iter().chain(act).chain(more) {
            let next =
                [Span::styled(format!(" {key}"), bold()), Span::styled(format!(" {what} "), dim())];
            let width: usize = next.iter().map(Span::width).sum();
            if line.width() + width > area.width as usize {
                break;
            }
            line.spans.extend(next);
        }
        f.render_widget(line, area);
    }

    /// Everything at once, arranged like the window.
    fn wide(&mut self, f: &mut Frame, area: Rect) {
        let rows = [Constraint::Fill(27), Constraint::Fill(33), Constraint::Fill(40)];
        let [top, middle, bottom] = Layout::vertical(rows).areas(area);
        let upper = [Chart::Cpu, Chart::Mem, Chart::Gpu, Chart::Vram];
        for (chart, at) in upper.into_iter().zip(columns(top, 4)) {
            self.tile(f, at, chart);
        }
        let parts = [Constraint::Fill(2), Constraint::Fill(1), Constraint::Fill(1)];
        let [lm, disk, net] = Layout::horizontal(parts).areas(middle);
        self.lm_card(f, lm);
        self.tile(f, disk, Chart::Disk);
        self.tile(f, net, Chart::Net);
        let [left, right] = columns(bottom, 2)[..] else { return };
        self.panel(f, left, &Tab::SYSTEM, self.system_tab);
        self.panel(f, right, &Tab::LM, self.lm_tab);
    }

    /// Charts on top, LM Studio in the middle, and one list that Tab switches.
    fn narrow(&mut self, f: &mut Frame, area: Rect) {
        let across = if area.width >= 72 { 3 } else { 2 };
        let down = Chart::ALL.len() / across;
        let h = area.height as usize;
        // Boxes need three lines each. Without room for that and a list, one has to do.
        let tile = if h < down * 3 + 7 { 1 } else { (h * 11 / 20 / down).clamp(3, 14) };
        let lm = match h {
            0..12 => 0,
            12..30 => 1,
            _ => (h / 5).clamp(6, 10),
        };
        let sizes = [
            Constraint::Length((tile * down) as u16),
            Constraint::Length(lm as u16),
            Constraint::Fill(1),
        ];
        let [tiles, middle, bottom] = Layout::vertical(sizes).areas(area);
        for (i, chart) in Chart::ALL.into_iter().enumerate() {
            let row =
                Rect { y: tiles.y + (i / across * tile) as u16, height: tile as u16, ..tiles };
            self.tile(f, columns(row.intersection(tiles), across)[i % across], chart);
        }
        match lm {
            0 => {}
            1 => self.lm_line(f, middle),
            _ => self.lm_card(f, middle),
        }
        self.panel(f, bottom, &Tab::ALL, self.tab);
    }
}
