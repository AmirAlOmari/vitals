//! What is using memory inside WSL. Windows only sees one process for all of it.
//!
//! Asking takes a command inside each running distribution, which also keeps WSL from going to
//! sleep, so this only runs while someone looks at the breakdown.

use super::process::quiet;
use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::Thread;
use std::time::{Duration, Instant};
use vitals_core::model::{LinuxGuests, LinuxProc};
use vitals_core::ports::{GuestReading, GuestWatch, Guests};

pub struct Wsl;

impl Guests for Wsl {
    fn is_host_process(&self, name: &str) -> bool {
        matches!(name, "vmmemWSL" | "vmmem")
    }

    fn watch(&self, cores: usize) -> Box<dyn GuestWatch> {
        let mut ticks = Ticks::new();
        Box::new(Watch::start(move |dt| read(&mut ticks, dt, cores)))
    }
}

/// Reads until dropped, but pauses while nobody asks for the result. A hidden window isn't drawn, and
/// neither is a list behind another tab, so that covers every way of looking away.
struct Watch {
    shared: Arc<Mutex<Shared>>,
    thread: Thread,
}

struct Shared {
    latest: GuestReading,
    /// When someone last wanted to see it.
    asked: Instant,
    stop: bool,
}

impl GuestWatch for Watch {
    fn latest(&self) -> GuestReading {
        let mut s = self.shared.lock().unwrap();
        if s.asked.elapsed() > LOOKED_AWAY {
            // The old one will do for the moment until the next.
            self.thread.unpark();
        }
        s.asked = Instant::now();
        s.latest.clone()
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.shared.lock().unwrap().stop = true;
        self.thread.unpark();
    }
}

const EVERY: Duration = Duration::from_secs(4);
/// Longer than the longest time between two pictures.
const LOOKED_AWAY: Duration = Duration::from_secs(5);

impl Watch {
    /// `read` gets the seconds since its last call, or `None` for the first one and after a pause.
    fn start(
        mut read: impl FnMut(Option<f32>) -> Result<LinuxGuests, String> + Send + 'static,
    ) -> Self {
        let first = Shared { latest: None, asked: Instant::now(), stop: false };
        let shared = Arc::new(Mutex::new(first));
        let s = shared.clone();
        let handle = std::thread::spawn(move || {
            let mut last: Option<Instant> = None;
            let mut next = Instant::now();
            loop {
                {
                    let s = s.lock().unwrap();
                    if s.stop {
                        return;
                    }
                    if s.asked.elapsed() > LOOKED_AWAY {
                        drop(s);
                        last = None;
                        next = Instant::now();
                        std::thread::park();
                        continue;
                    }
                }
                let now = Instant::now();
                if now < next {
                    std::thread::park_timeout(next - now);
                    continue;
                }
                let dt = last.replace(now).map(|l| now.duration_since(l).as_secs_f32());
                let result = read(dt);
                s.lock().unwrap().latest = Some(result);
                // The second reading comes sooner, because it adds the CPU column.
                next = now + if dt.is_none() { EVERY / 4 } else { EVERY };
            }
        });
        Self { shared, thread: handle.thread().clone() }
    }
}

type Ticks = HashMap<(String, u32), u64>;

fn read(ticks: &mut Ticks, dt: Option<f32>, cores: usize) -> Result<LinuxGuests, String> {
    let names = run(&["--list", "--running", "--quiet"])?;
    let distros: Vec<&str> = names.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if distros.is_empty() {
        return Err("No Linux distribution is running.".into());
    }
    // The first line of numbers is shared by all distributions: they run on one kernel.
    const SCRIPT: &str = "cat /proc/meminfo; echo ---; \
        cat /proc/[0-9]*/stat 2>/dev/null; echo ---; \
        grep -hE '^(Name|Pid|RssAnon):' /proc/[0-9]*/status 2>/dev/null; true";
    let mut out = LinuxGuests::default();
    let mut now = Ticks::new();
    let mut error = None;
    for d in distros {
        match run(&["--distribution", d, "--cd", "/", "--exec", "sh", "-c", SCRIPT]) {
            Ok(text) => parse(d, &text, ticks, &mut now, dt, cores, &mut out),
            Err(e) => error = Some(format!("{d}: {e}")),
        }
    }
    *ticks = now;
    if out.total == 0 {
        return Err(error.unwrap_or("WSL sent an unexpected answer.".into()));
    }
    out.procs.sort_by_key(|p| std::cmp::Reverse(p.mem));
    Ok(out)
}

fn parse(
    distro: &str,
    text: &str,
    before: &Ticks,
    now: &mut Ticks,
    dt: Option<f32>,
    cores: usize,
    out: &mut LinuxGuests,
) {
    let mut parts = text.split("---\n");
    let (info, stat, status) =
        (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let kb = |key: &str| -> u64 {
        let line = info.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(':'));
        line.and_then(|l| l.split_whitespace().next()?.parse::<u64>().ok()).unwrap_or(0) * 1024
    };
    out.total = kb("MemTotal");
    out.cache = (kb("Cached") + kb("Buffers") + kb("SReclaimable")).saturating_sub(kb("Shmem"));
    out.programs = out.total.saturating_sub(kb("MemFree") + out.cache);

    let mut cpu: HashMap<u32, f32> = HashMap::new();
    for line in stat.lines() {
        // The name is in brackets and may hold anything, brackets and spaces included.
        let Some((pid, rest)) = line.split_once(' ') else { continue };
        let Some((_, rest)) = rest.rsplit_once(") ") else { continue };
        let f: Vec<&str> = rest.split(' ').collect();
        let time = |i: usize| f.get(i).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        let (Ok(pid), used) = (pid.parse::<u32>(), time(11) + time(12)) else { continue };
        let key = (distro.to_string(), pid);
        if let (Some(dt), Some(old)) = (dt, before.get(&key)) {
            // Linux counts CPU time in hundredths of a second.
            let share = used.saturating_sub(*old) as f32 / dt.max(0.1) / cores.max(1) as f32;
            cpu.insert(pid, share);
        }
        now.insert(key, used);
    }

    let mut groups: HashMap<&str, LinuxProc> = HashMap::new();
    let (mut name, mut pid) = ("", 0u32);
    for line in status.lines() {
        let Some((key, value)) = line.split_once(':') else { continue };
        let value = value.trim();
        match key {
            "Name" => name = value,
            "Pid" => pid = value.parse().unwrap_or(0),
            // Kernel threads have no such line, so they are left out.
            "RssAnon" => {
                let kb: u64 = value.split(' ').next().and_then(|v| v.parse().ok()).unwrap_or(0);
                let p = groups.entry(name).or_default();
                p.count += 1;
                p.mem += kb * 1024;
                if let Some(c) = cpu.get(&pid) {
                    *p.cpu.get_or_insert(0.0) += c;
                }
            }
            _ => {}
        }
    }
    out.procs.extend(groups.into_iter().map(|(name, p)| LinuxProc {
        distro: distro.into(),
        name: name.into(),
        ..p
    }));
}

fn run(args: &[&str]) -> Result<String, String> {
    let mut child = quiet(&mut Command::new("wsl.exe"))
        .args(args)
        .env("WSL_UTF8", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Can't run wsl.exe: {e}"))?;
    // Read on another thread, so a stuck command can be given up on.
    let mut pipe = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = std::io::Read::read_to_end(&mut pipe, &mut out);
        let _ = tx.send(out);
    });
    let out = rx.recv_timeout(Duration::from_secs(10));
    if out.is_err() {
        let _ = child.kill();
    }
    let _ = child.wait();
    let out = out.map_err(|_| "WSL didn't answer in time.".to_string())?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "MemTotal:       1000 kB\nMemFree:         300 kB\nBuffers:          10 kB\n\
        Cached:          400 kB\nSwapCached:        7 kB\nShmem:            20 kB\nSReclaimable:    10 kB\n---\n\
        7 (a) b) S 1 7 7 0 -1 0 0 0 0 0 150 50 0 0 20\n8 (sh) S 1 7 7 0 -1 0 0 0 0 0 10 0 0 0 20\n---\n\
        Name:\ta) b\nPid:\t7\nRssAnon:\t     100 kB\nName:\tkthreadd\nPid:\t2\n\
        Name:\tsh\nPid:\t8\nRssAnon:\t      30 kB\nName:\tsh\nPid:\t9\nRssAnon:\t      20 kB\n";

    #[test]
    fn pauses_while_nobody_looks() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let c = calls.clone();
        let watch = Watch::start(move |dt| {
            c.lock().unwrap().push(dt.is_some());
            Err(String::new())
        });
        let look_until = |n: usize| {
            for _ in 0..100 {
                watch.latest();
                if calls.lock().unwrap().len() >= n {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            panic!("no reading");
        };
        // As if it hadn't been drawn for a while.
        let look_away = || {
            let ago = Instant::now() - LOOKED_AWAY * 2;
            watch.shared.lock().unwrap().asked = ago;
            watch.thread.unpark();
        };
        look_until(1);
        look_away();
        std::thread::sleep(EVERY / 2);
        assert_eq!(calls.lock().unwrap().len(), 1);
        look_until(3);
        assert_eq!(*calls.lock().unwrap(), [false, false, true]);
    }

    #[test]
    fn splits_memory_and_groups_programs() {
        let mut out = LinuxGuests::default();
        let mut now = Ticks::new();
        let before = Ticks::from([(("X".to_string(), 7), 100)]);
        parse("X", TEXT, &before, &mut now, Some(2.0), 4, &mut out);
        assert_eq!((out.total, out.programs, out.cache), (1000 << 10, 300 << 10, 400 << 10));
        assert_eq!(now[&("X".to_string(), 7)], 200);
        out.procs.sort_by_key(|p| std::cmp::Reverse(p.mem));
        assert_eq!(out.procs.len(), 2);
        let (a, sh) = (&out.procs[0], &out.procs[1]);
        // 100 ticks in 2 seconds is half of one core, so an eighth of four.
        assert_eq!((a.name.as_str(), a.mem, a.cpu), ("a) b", 100 << 10, Some(12.5)));
        assert_eq!((sh.name.as_str(), sh.count, sh.mem, sh.cpu), ("sh", 2, 50 << 10, None));
        parse("X", "", &before, &mut now, None, 4, &mut out);
        assert_eq!(out.total, 0);
    }
}
