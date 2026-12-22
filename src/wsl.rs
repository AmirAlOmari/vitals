//! What is using memory inside WSL. Windows only sees one process for all of it.
//!
//! Asking takes a command inside each running distribution, which also keeps WSL from going to
//! sleep, so this only runs while the breakdown is on screen.

use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Breakdown {
    /// Memory the Linux side can use at most, and how it is used.
    pub total: u64,
    pub programs: u64,
    pub cache: u64,
    /// Biggest programs first.
    pub procs: Vec<LinuxProc>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LinuxProc {
    pub distro: String,
    pub name: String,
    pub count: u32,
    pub mem: u64,
    /// Percent of the whole CPU. Unknown until the second reading.
    pub cpu: Option<f32>,
}

pub type Shown = Option<Result<Breakdown, String>>;

/// Keeps reading until dropped.
pub struct Watch {
    pub state: Arc<Mutex<Shown>>,
    stop: Arc<AtomicBool>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

const EVERY: Duration = Duration::from_secs(4);

impl Watch {
    pub fn start(cores: usize) -> Self {
        let watch = Self { state: Arc::default(), stop: Arc::default() };
        let (state, stop) = (watch.state.clone(), watch.stop.clone());
        std::thread::spawn(move || {
            let mut ticks = HashMap::new();
            let mut last = None;
            while !stop.load(Ordering::Relaxed) {
                let started = Instant::now();
                let dt = last.replace(started).map(|l| started.duration_since(l).as_secs_f32());
                let result = read(&mut ticks, dt, cores);
                *state.lock().unwrap() = Some(result);
                // The second reading comes sooner, because it adds the CPU column.
                let wait = if dt.is_none() { EVERY / 4 } else { EVERY };
                while started.elapsed() < wait && !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        });
        watch
    }
}

type Ticks = HashMap<(String, u32), u64>;

fn read(ticks: &mut Ticks, dt: Option<f32>, cores: usize) -> Result<Breakdown, String> {
    let names = run(&["--list", "--running", "--quiet"])?;
    let distros: Vec<&str> = names.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if distros.is_empty() {
        return Err("No Linux distribution is running.".into());
    }
    // The first line of numbers is shared by all distributions: they run on one kernel.
    const SCRIPT: &str = "cat /proc/meminfo; echo ---; \
        cat /proc/[0-9]*/stat 2>/dev/null; echo ---; \
        grep -hE '^(Name|Pid|RssAnon):' /proc/[0-9]*/status 2>/dev/null; true";
    let mut out = Breakdown::default();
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
    out.procs.sort_by(|a, b| b.mem.cmp(&a.mem));
    Ok(out)
}

fn parse(
    distro: &str,
    text: &str,
    before: &Ticks,
    now: &mut Ticks,
    dt: Option<f32>,
    cores: usize,
    out: &mut Breakdown,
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
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut child = Command::new("wsl.exe")
        .args(args)
        .env("WSL_UTF8", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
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
    fn splits_memory_and_groups_programs() {
        let mut out = Breakdown::default();
        let mut now = Ticks::new();
        let before = Ticks::from([(("X".to_string(), 7), 100)]);
        parse("X", TEXT, &before, &mut now, Some(2.0), 4, &mut out);
        assert_eq!((out.total, out.programs, out.cache), (1000 << 10, 300 << 10, 400 << 10));
        assert_eq!(now[&("X".to_string(), 7)], 200);
        out.procs.sort_by(|a, b| b.mem.cmp(&a.mem));
        assert_eq!(out.procs.len(), 2);
        let (a, sh) = (&out.procs[0], &out.procs[1]);
        // 100 ticks in 2 seconds is half of one core, so an eighth of four.
        assert_eq!((a.name.as_str(), a.mem, a.cpu), ("a) b", 100 << 10, Some(12.5)));
        assert_eq!((sh.name.as_str(), sh.count, sh.mem, sh.cpu), ("sh", 2, 50 << 10, None));
        parse("X", "", &before, &mut now, None, 4, &mut out);
        assert_eq!(out.total, 0);
    }
}
