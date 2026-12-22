//! Vitals in the terminal. Connects the core, the adapters and the user interface.

mod app;
mod cards;
mod lists;
mod overlay;
mod plot;
mod style;
#[cfg(test)]
mod tests;
mod view;

use app::App;
use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{self, DisableMouseCapture, EnableMouseCapture};
use ratatui::crossterm::execute;
use std::io::{self, IsTerminal, Write, stdout};
use std::sync::Arc;
use std::time::Duration;
use vitals_adapters::files::history::HistoryFiles;
use vitals_adapters::files::recorder::Recorder;
use vitals_adapters::files::requests::RequestFile;
use vitals_adapters::files::settings::SettingsFile;
use vitals_adapters::{lm_studio, os};
use vitals_core::model::Snapshot;
use vitals_core::ports::SettingsStore;
use vitals_core::sampler::{self, Control};
use vitals_core::session::{Parts, Session};
use vitals_core::settings::Settings;

fn main() -> io::Result<()> {
    // First of all, so that nothing else of Vitals ever runs with admin rights.
    if let Some(code) = os::run_as_helper() {
        std::process::exit(code);
    }
    match std::env::args().nth(1).as_deref() {
        None => {}
        Some("--version") => {
            println!("Vitals {}", vitals_core::VERSION);
            return Ok(());
        }
        Some("--dump") => {
            println!("{}", vitals_adapters::dump());
            return Ok(());
        }
        Some(_) => {
            println!("Vitals in the terminal. Press ? inside for the keys.\n");
            println!("  --dump       Print one reading as text");
            println!("  --version    Print the version");
            return Ok(());
        }
    }
    if !stdout().is_terminal() || !io::stdin().is_terminal() {
        eprintln!("Vitals needs a terminal. For one reading as text, add --dump.");
        std::process::exit(1);
    }
    let dir = vitals_adapters::data_dir();
    let recorder = Recorder::new(dir.clone());
    let store = Box::new(SharedSettings(SettingsFile(dir.clone()), recorder.clone()));
    let settings = store.load();
    style::set_rich(settings.icons);
    let control = Control::new(&settings);
    let requests = RequestFile::new(dir.clone(), recorder.clone());
    let models = Arc::new(lm_studio::start(control.token_stats.clone(), requests));
    let history = Box::new(HistoryFiles::new(dir.join("history"), recorder.clone()));
    let samples = sampler::start(&control, os::monitor);
    let os = os::os();
    let (time, words) = (os.time.clone(), os.words);
    let session = Session::new(Parts { control, models, settings, store, history, time, words });
    let mut app = App::new(session, os, Box::new(move || recorder.is_us()));

    let terminal = ratatui::init();
    // Before Ratatui's own hook, which only knows about its own changes to the terminal.
    let restore = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(stdout(), DisableMouseCapture);
        restore(info);
    }));
    let _ = execute!(stdout(), EnableMouseCapture);
    let result = run(terminal, &mut app, &samples);
    let _ = execute!(stdout(), DisableMouseCapture);
    ratatui::restore();
    app.session.finish();
    result
}

/// Draws only when there is something new, which keeps slow connections quiet.
fn run(
    mut terminal: DefaultTerminal,
    app: &mut App,
    samples: &async_channel::Receiver<Snapshot>,
) -> io::Result<()> {
    let mut changed = true;
    while !app.quit {
        if changed {
            terminal.draw(|f| view::draw(f, app))?;
            changed = false;
        }
        if std::mem::take(&mut app.bell) {
            write!(stdout(), "\x07")?;
            stdout().flush()?;
        }
        // Keys are handled at once. Readings can wait a moment.
        let mut wait = Duration::from_millis(100);
        while event::poll(wait)? {
            changed |= app.on_event(event::read()?);
            wait = Duration::ZERO;
        }
        while let Ok(s) = samples.try_recv() {
            app.on_sample(s);
            changed = true;
        }
        changed |= app.on_wake();
    }
    Ok(())
}

/// Shares the settings file with the window. While that one runs, its settings count and nothing is
/// written here. Otherwise only what can be changed in the terminal is.
struct SharedSettings(SettingsFile, Recorder);

impl SettingsStore for SharedSettings {
    fn load(&self) -> Settings {
        self.0.load()
    }

    fn save(&self, s: &Settings) -> io::Result<()> {
        if !self.1.is_us() {
            return Err(io::ErrorKind::ResourceBusy.into());
        }
        let theirs = self.0.load();
        self.0.save(&Settings {
            interval_ms: s.interval_ms,
            sort: s.sort,
            token_stats: s.token_stats,
            alerts: s.alerts,
            limits: s.limits,
            icons: s.icons,
            ..theirs
        })
    }
}
