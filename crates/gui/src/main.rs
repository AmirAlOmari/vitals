#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Vitals in a window. Connects the core, the adapters and the user interface.

mod ui;

use gpui::*;
use std::sync::Arc;
use vitals_adapters::files::alerts::AlertFile;
use vitals_adapters::files::history::HistoryFiles;
use vitals_adapters::files::recorder::Recorder;
use vitals_adapters::files::requests::RequestFile;
use vitals_adapters::files::settings::SettingsFile;
use vitals_adapters::releases::GitHub;
use vitals_adapters::{lm_studio, os};
use vitals_core::sampler::{self, Control};
use vitals_core::session::{Parts, Session};

fn main() {
    // First of all, so that nothing else of Vitals ever runs with admin rights.
    if let Some(code) = os::run_as_helper() {
        std::process::exit(code);
    }
    if std::env::args().any(|a| a == "--version") {
        return println!("Vitals {}", vitals_core::VERSION);
    }
    if std::env::args().any(|a| a == "--dump") {
        return println!("{}", vitals_adapters::dump());
    }
    // Without a console nobody would see why the program is gone.
    #[cfg(windows)]
    {
        let usual = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            usual(info);
            ui::desktop::complain(&format!("Vitals ran into a problem and has to end.\n\n{info}"));
        }));
    }
    let dir = vitals_adapters::data_dir();
    if !os::first_copy(&dir) {
        return;
    }
    os::refresh_autostart();
    let store = Box::new(SettingsFile(dir.clone()));
    let (settings, settings_problem) = store.load();
    let control = Control::new(&settings);
    let recorder = Recorder::new(dir.clone());
    let requests = RequestFile::new(dir.clone(), recorder.clone());
    let models = Arc::new(lm_studio::start(control.token_stats.clone(), requests));
    let alerts = Box::new(AlertFile::new(dir.clone(), recorder.clone()));
    let history = Box::new(HistoryFiles::new(dir.join("history"), recorder));
    let samples = sampler::start(&control, os::monitor);
    let start_hidden = std::env::args().any(|a| a == "--tray");

    // Vitals decides itself when to end, because it can run without any window.
    let app = gpui_platform::application().with_quit_mode(QuitMode::Explicit);
    app.run(move |cx: &mut App| {
        let os = os::os();
        let (time, words) = (os.time.clone(), os.words);
        let setup = ui::Setup {
            session: Session::new(Parts {
                control,
                models,
                settings,
                settings_problem,
                store,
                history,
                alerts,
                releases: Arc::new(GitHub),
                time,
                words,
            }),
            os,
            desktop: ui::desktop::of_this_system(),
            samples,
            tray: os::tray(&dir),
            start_hidden,
        };
        let vitals = cx.new(|cx| ui::Vitals::new(setup, cx));
        vitals.update(cx, |v, cx| v.begin(cx));
        // Kept alive here for as long as the program runs, whether or not a window shows it.
        cx.set_global(KeepAlive(vitals));
    });
}

struct KeepAlive(#[allow(dead_code)] Entity<ui::Vitals>);
impl Global for KeepAlive {}
