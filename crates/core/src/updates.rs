//! Finds out whether there is a newer version, if the user wants to know.

use crate::ports::Releases;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const DAY: Duration = Duration::from_secs(24 * 3600);
/// Without a connection, for example.
const AFTER_FAILURE: Duration = Duration::from_secs(3600);

type Version = [u32; 3];

/// `None` for anything but three numbers, such as a version that wasn't built on GitHub.
fn parse(version: &str) -> Option<Version> {
    let parts: Result<Vec<u32>, _> = version.split('.').map(str::parse).collect();
    parts.ok()?.try_into().ok()
}

pub struct Updates {
    releases: Arc<dyn Releases>,
    /// Without one there is nothing to compare, so nobody is ever asked.
    ours: Option<Version>,
    next: Option<Instant>,
    /// What was found, for the thread that asks. The outer one is `None` while it still does.
    answer: Arc<Mutex<Option<Option<Version>>>>,
    asking: bool,
    latest: Option<Version>,
}

impl Updates {
    pub fn new(releases: Arc<dyn Releases>, ours: &str) -> Self {
        let ours = parse(ours);
        Self { releases, ours, next: None, answer: Arc::default(), asking: false, latest: None }
    }

    /// Called with every reading. Asks at the start and then once a day, without waiting for it.
    pub fn check(&mut self, wanted: bool) {
        if self.asking {
            let Some(answer) = self.answer.lock().unwrap().take() else { return };
            self.asking = false;
            self.next = Some(Instant::now() + if answer.is_some() { DAY } else { AFTER_FAILURE });
            self.latest = answer.or(self.latest);
        }
        let due = self.next.is_none_or(|t| Instant::now() >= t);
        if !wanted || !due || self.ours.is_none() {
            return;
        }
        self.asking = true;
        let (releases, answer) = (self.releases.clone(), self.answer.clone());
        std::thread::spawn(move || {
            let latest = releases.latest().and_then(|v| parse(&v));
            *answer.lock().unwrap() = Some(latest);
        });
    }

    pub fn newer(&self) -> Option<String> {
        let [a, b, c] = self.latest.filter(|l| self.ours.is_some_and(|o| *l > o))?;
        Some(format!("{a}.{b}.{c}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct Site(Option<&'static str>, AtomicU32);
    impl Releases for Site {
        fn latest(&self) -> Option<String> {
            self.1.fetch_add(1, Ordering::Relaxed);
            self.0.map(String::from)
        }
    }

    /// What is found after a while, and how often the site was asked.
    fn found(site: Option<&'static str>, ours: &str, wanted: bool) -> (Option<String>, u32) {
        let site = Arc::new(Site(site, AtomicU32::new(0)));
        let mut u = Updates::new(site.clone(), ours);
        for _ in 0..20 {
            u.check(wanted);
            std::thread::sleep(Duration::from_millis(5));
        }
        (u.newer(), site.1.load(Ordering::Relaxed))
    }

    #[test]
    fn asks_once_and_only_if_wanted() {
        assert_eq!(found(Some("0.1.40"), "0.1.9", true), (Some("0.1.40".into()), 1));
        assert_eq!(found(Some("0.1.40"), "0.1.40", true), (None, 1));
        assert_eq!(found(Some("0.1.40"), "0.2.0", true), (None, 1));
        assert_eq!(found(None, "0.1.9", true), (None, 1), "not again right after a failure");
        assert_eq!(found(Some("nonsense"), "0.1.9", true), (None, 1));
        assert_eq!(found(Some("0.1.40"), "0.1.9", false), (None, 0));
        assert_eq!(found(Some("0.1.40"), "0.1.0-local", true), (None, 0));
    }
}
