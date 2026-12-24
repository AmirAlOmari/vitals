//! The icon in the notification area, its menu, and notifications, all over D-Bus.

use crate::icon;
use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::{CheckmarkItem, MenuItem, StandardItem};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use vitals_core::ports::{Tray, TrayCommand};
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::Value;

struct Icon {
    send: async_channel::Sender<TrayCommand>,
    pixels: ksni::Icon,
    tip: String,
    paused: bool,
    compact: bool,
    online: Arc<AtomicBool>,
}

impl ksni::Tray for Icon {
    fn id(&self) -> String {
        "vitals".into()
    }

    fn title(&self) -> String {
        "Vitals".into()
    }

    fn category(&self) -> ksni::Category {
        ksni::Category::Hardware
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        vec![self.pixels.clone()]
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: "Vitals".into(),
            description: self.tip.replace('\n', "<br/>"),
            ..Default::default()
        }
    }

    fn activate(&mut self, _: i32, _: i32) {
        let _ = self.send.try_send(TrayCommand::Show);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let item = |label: &str, command: TrayCommand| {
            StandardItem {
                label: label.into(),
                activate: Box::new(move |t: &mut Self| {
                    let _ = t.send.try_send(command);
                }),
                ..Default::default()
            }
            .into()
        };
        vec![
            item("Open Vitals", TrayCommand::Show),
            CheckmarkItem {
                label: "Compact strip".into(),
                checked: self.compact,
                activate: Box::new(|t: &mut Self| {
                    let _ = t.send.try_send(TrayCommand::Compact);
                }),
                ..Default::default()
            }
            .into(),
            item(if self.paused { "Resume" } else { "Pause" }, TrayCommand::Pause),
            MenuItem::Separator,
            item("Quit", TrayCommand::Quit),
        ]
    }

    fn watcher_online(&self) {
        self.online.store(true, Ordering::Relaxed);
    }

    /// Keeps going, because the desktop's panel may only be restarting.
    fn watcher_offline(&self, _: ksni::OfflineReason) -> bool {
        self.online.store(false, Ordering::Relaxed);
        true
    }
}

pub struct DbusTray {
    icon: Option<Handle<Icon>>,
    online: Arc<AtomicBool>,
    status: Mutex<(String, bool, bool)>,
    notes: mpsc::Sender<(String, String)>,
}

impl DbusTray {
    pub fn start(send: async_channel::Sender<TrayCommand>) -> Self {
        // There until we hear otherwise: only a missing panel and later changes are reported.
        let online = Arc::new(AtomicBool::new(true));
        let argb = icon::pixels().into_iter().flat_map(|[r, g, b, a]| [a, r, g, b]).collect();
        let size = icon::SIZE as i32;
        let icon = Icon {
            send: send.clone(),
            pixels: ksni::Icon { width: size, height: size, data: argb },
            tip: String::new(),
            paused: false,
            compact: false,
            online: online.clone(),
        };
        // Right after signing in the panel may not be there yet. The icon appears once it is.
        let icon = icon.assume_sni_available(true).spawn().ok();
        let (notes, inbox) = mpsc::channel();
        let _ = std::thread::Builder::new()
            .name("notify".into())
            .spawn(move || notify_loop(inbox, send));
        Self { icon, online, status: Default::default(), notes }
    }
}

impl Tray for DbusTray {
    fn visible(&self) -> bool {
        self.icon.is_some() && self.online.load(Ordering::Relaxed)
    }

    fn notify(&self, title: &str, body: &str) {
        let _ = self.notes.send((title.into(), body.into()));
    }

    fn set_status(&self, tip: String, paused: bool, compact: bool) {
        let mut last = self.status.lock().unwrap();
        let now = (tip, paused, compact);
        if *last != now {
            *last = now.clone();
            if let Some(i) = &self.icon {
                i.update(|t| (t.tip, t.paused, t.compact) = now);
            }
        }
    }

    fn remove(&self) {
        if let Some(i) = &self.icon {
            i.shutdown();
        }
    }
}

const NOTIFICATIONS: &str = "org.freedesktop.Notifications";

fn proxy(bus: &Connection) -> zbus::Result<Proxy<'static>> {
    Proxy::new(bus, NOTIFICATIONS, "/org/freedesktop/Notifications", NOTIFICATIONS)
}

/// A connection to whatever shows notifications.
struct Notifier {
    service: Proxy<'static>,
    /// The numbers of the latest notifications, for telling clicks on ours from others.
    shown: Arc<Mutex<Vec<u32>>>,
}

impl Notifier {
    fn connect(send: &async_channel::Sender<TrayCommand>) -> zbus::Result<Self> {
        let service = proxy(&Connection::session()?)?;
        let shown: Arc<Mutex<Vec<u32>>> = Arc::default();
        if let Ok(clicks) = service.receive_signal("ActionInvoked") {
            let (shown, send) = (shown.clone(), send.clone());
            // Ends with the connection.
            let _ = std::thread::Builder::new().name("notify-clicks".into()).spawn(move || {
                for click in clicks {
                    let Ok((id, _)) = click.body().deserialize::<(u32, String)>() else { continue };
                    // The signal arrives for every program's notifications.
                    if shown.lock().unwrap().contains(&id) {
                        let _ = send.try_send(TrayCommand::Show);
                    }
                }
            });
        }
        Ok(Self { service, shown })
    }

    fn show(&self, title: &str, body: &str) -> zbus::Result<()> {
        let hints: HashMap<&str, Value> = [("desktop-entry", Value::from("vitals"))].into();
        let actions = ["default", "Open Vitals"];
        let note = ("Vitals", 0u32, "vitals", title, body, &actions[..], hints, -1i32);
        let id = self.service.call::<_, _, u32>("Notify", &note)?;
        let mut shown = self.shown.lock().unwrap();
        shown.push(id);
        if shown.len() > 32 {
            shown.remove(0);
        }
        Ok(())
    }
}

/// Shows notifications as they come. Clicking one opens the window.
fn notify_loop(inbox: mpsc::Receiver<(String, String)>, send: async_channel::Sender<TrayCommand>) {
    // Connects with the first notification, so without alerts there is no cost.
    let mut notifier: Option<Notifier> = None;
    for (title, body) in inbox {
        // The text may contain simple markup, so these have to be escaped.
        let body = body.replace('&', "&amp;").replace('<', "&lt;");
        // The connection may have broken since the last time, which only shows when it is used.
        for _ in 0..2 {
            if notifier.is_none() {
                notifier = Notifier::connect(&send).ok();
            }
            let Some(n) = &notifier else { break };
            match n.show(&title, &body) {
                Err(zbus::Error::InputOutput(_)) => notifier = None,
                // Any other answer means that the connection works.
                _ => break,
            }
        }
    }
}
