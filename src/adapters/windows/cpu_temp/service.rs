//! The service. Runs as the system, reads once a second and does nothing else.

use super::processor::{self, Processor};
use super::shared::{NAME, Writer, with_rules};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, HANDLE, NO_ERROR, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows::Win32::System::Services::*;
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows::core::{PWSTR, w};

pub const ARG: &str = "--cpu-temperature-service";
pub const SERVICE: windows::core::PCWSTR = w!("VitalsCpuTemperature");

static STOP: OnceLock<Mutex<Sender<()>>> = OnceLock::new();

/// Returns once the service has stopped, or at once with 1 if Windows didn't start it as one.
pub fn run() -> i32 {
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR(SERVICE.as_ptr() as *mut _),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) }.is_err() as i32
}

extern "system" fn service_main(_: u32, _: *mut PWSTR) {
    let (send, stop) = channel();
    let _ = STOP.set(Mutex::new(send));
    let Ok(status) = (unsafe { RegisterServiceCtrlHandlerW(SERVICE, Some(on_control)) }) else {
        return;
    };
    let report = |state| {
        let s = SERVICE_STATUS {
            dwServiceType: SERVICE_WIN32_OWN_PROCESS,
            dwCurrentState: state,
            dwControlsAccepted: SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN,
            dwWin32ExitCode: NO_ERROR.0,
            ..Default::default()
        };
        let _ = unsafe { SetServiceStatus(status, &s) };
    };
    report(SERVICE_RUNNING);
    serve(&stop);
    report(SERVICE_STOPPED);
}

extern "system" fn on_control(control: u32) {
    if matches!(control, SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN) {
        if let Some(s) = STOP.get() {
            let _ = s.lock().unwrap().send(());
        }
    }
}

fn serve(stop: &Receiver<()>) {
    let Some(kind) = processor::kind() else { return };
    let turn = Turn::new();
    let (mut writer, mut processor) = (None, None);
    let mut wait = Duration::ZERO;
    while stop.recv_timeout(wait) == Err(RecvTimeoutError::Timeout) {
        wait = Duration::from_secs(1);
        if writer.is_none() {
            writer = Writer::new(NAME);
        }
        if processor.is_none() {
            processor = Processor::open(kind);
        }
        let (Some(w), Some(p)) = (&writer, &processor) else {
            // The driver may start later, or be being updated.
            wait = Duration::from_secs(5);
            continue;
        };
        match turn.take(|| p.read()) {
            Some(Some((celsius, limit))) => w.write(celsius, limit),
            Some(None) => processor = None,
            // Another program was busy. The next second will do.
            None => {}
        }
    }
}

/// Monitoring programs agreed on this name for taking turns, since a question to a Ryzen takes two
/// steps and another one in between would mix up the answers.
struct Turn(Option<HANDLE>);

impl Turn {
    fn new() -> Self {
        // Open to everyone, as the other programs need it too.
        let handle = with_rules("D:(A;;GA;;;WD)", |rules| unsafe {
            CreateMutexW(Some(rules), false, w!(r"Global\Access_PCI")).ok()
        });
        Self(handle.flatten())
    }

    /// `None` when it was someone else's turn for too long.
    fn take<T>(&self, f: impl FnOnce() -> T) -> Option<T> {
        let handle = self.0?;
        let got = unsafe { WaitForSingleObject(handle, 100) };
        if got != WAIT_OBJECT_0 && got != WAIT_ABANDONED {
            return None;
        }
        let out = f();
        let _ = unsafe { ReleaseMutex(handle) };
        Some(out)
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        if let Some(h) = self.0 {
            let _ = unsafe { CloseHandle(h) };
        }
    }
}
