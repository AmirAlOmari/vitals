//! Adds and removes the service. Vitals starts a second copy of itself for this, which is what
//! Windows asks about.

use super::processor;
use super::service::{self, SERVICE};
use crate::core::ports::{Extra, ExtraSensors};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::Win32::Foundation::*;
use windows::Win32::Security::Cryptography::*;
use windows::Win32::System::Com::Urlmon::URLDownloadToFileW;
use windows::Win32::System::Services::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::*;
use windows::core::{HSTRING, PCWSTR, w};

pub const ARG: &str = "--cpu-temperature";

const DRIVER_URL: PCWSTR =
    w!("https://github.com/namazso/PawnIO.Setup/releases/download/2.2.0/PawnIO_setup.exe");
/// Nothing but exactly this file is ever started.
const DRIVER_SHA256: &str = "1f519a22e47187f70a1379a48ca604981c4fcf694f4e65b734aaa74a9fba3032";

/// How it went, as the exit code of the copy with admin rights.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Outcome {
    Done = 0,
    Restart = 1,
    Unsupported = 2,
    NoDownload = 3,
    DriverFailed = 4,
    ServiceFailed = 5,
}

fn explain(code: u32) -> Option<&'static str> {
    Some(match code {
        0 => return None,
        1 => "Restart Windows to finish.",
        2 => "Not available for this processor.",
        3 => "The driver could not be downloaded. Nothing was changed.",
        4 => "The driver could not be installed.",
        5 => "The helper could not be set up.",
        _ => "It stopped unexpectedly.",
    })
}

// ---- in Vitals, without admin rights ----

pub struct Helper(Arc<Mutex<Extra>>);

impl Helper {
    /// `None` when this processor can't be read, so there is nothing to offer.
    pub fn new() -> Option<Self> {
        processor::kind()?;
        Some(Self(Arc::new(Mutex::new(installed()))))
    }
}

impl ExtraSensors for Helper {
    fn state(&self) -> Extra {
        self.0.lock().unwrap().clone()
    }

    fn set(&self, on: bool) {
        let state = self.0.clone();
        if std::mem::replace(&mut *state.lock().unwrap(), Extra::Waiting) == Extra::Waiting {
            return;
        }
        std::thread::spawn(move || {
            let problem = match ask_windows(if on { "add" } else { "remove" }) {
                Ok(code) => explain(code),
                Err(why) => Some(why),
            };
            *state.lock().unwrap() = match (installed(), problem) {
                (Extra::On(_), p) => Extra::On(p),
                (_, p) => Extra::Off(p),
            };
        });
    }
}

fn installed() -> Extra {
    let found = Service::open(SC_MANAGER_CONNECT, SERVICE_QUERY_STATUS).is_some();
    if found { Extra::On(None) } else { Extra::Off(None) }
}

/// Starts the copy with admin rights and waits for it.
fn ask_windows(what: &str) -> Result<u32, &'static str> {
    let exe = std::env::current_exe().map_err(|_| "Vitals could not find itself.")?;
    let (exe, args) = (HSTRING::from(exe.as_path()), HSTRING::from(format!("{ARG} {what}")));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        ..Default::default()
    };
    unsafe {
        if ShellExecuteExW(&mut info).is_err() {
            return Err(match GetLastError() {
                ERROR_CANCELLED => "Admin rights were not given. Nothing was changed.",
                _ => "Windows could not ask for admin rights.",
            });
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = u32::MAX;
        let _ = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        Ok(code)
    }
}

// ---- in the copy with admin rights ----

/// A folder only administrators can write to. A service that anyone could replace would hand out
/// the system's rights.
fn folder() -> Option<PathBuf> {
    let path = unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None).ok()?;
        let text = p.to_string().ok();
        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
        text?
    };
    Some(Path::new(&path).join("Vitals"))
}

fn service_exe(folder: &Path) -> PathBuf {
    folder.join("vitals-cpu-temperature.exe")
}

pub fn add() -> Outcome {
    if processor::kind().is_none() {
        return Outcome::Unsupported;
    }
    let Some(folder) = folder().filter(|f| std::fs::create_dir_all(f).is_ok()) else {
        return Outcome::ServiceFailed;
    };
    let driver = if processor::driver_present() { Outcome::Done } else { add_driver(&folder) };
    if !matches!(driver, Outcome::Done | Outcome::Restart) {
        let _ = std::fs::remove_dir(&folder);
        return driver;
    }
    // An older one, if Vitals was updated since.
    remove_service();
    if add_service(&folder).is_none() {
        remove();
        return Outcome::ServiceFailed;
    }
    driver
}

fn add_driver(folder: &Path) -> Outcome {
    let setup = folder.join("PawnIO_setup.exe");
    let file = HSTRING::from(setup.as_path());
    let loaded = unsafe { URLDownloadToFileW(None, DRIVER_URL, &file, 0, None) }.is_ok();
    // Nobody else can change it here between this check and its start.
    let genuine =
        loaded && std::fs::read(&setup).is_ok_and(|b| sha256(&b).as_deref() == Some(DRIVER_SHA256));
    let outcome = if !genuine {
        Outcome::NoDownload
    } else {
        let run = Command::new(&setup)
            .args(["-install", "-silent"])
            .creation_flags(CREATE_NO_WINDOW.0)
            .status();
        match run.ok().and_then(|s| s.code()).map(|c| WIN32_ERROR(c as u32)) {
            Some(NO_ERROR) => Outcome::Done,
            Some(ERROR_SUCCESS_REBOOT_REQUIRED) => Outcome::Restart,
            _ => Outcome::DriverFailed,
        }
    };
    let _ = std::fs::remove_file(&setup);
    outcome
}

fn sha256(bytes: &[u8]) -> Option<String> {
    let mut hash = [0u8; 32];
    unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, bytes, &mut hash) }.ok().ok()?;
    Some(hash.iter().map(|b| format!("{b:02x}")).collect())
}

fn add_service(folder: &Path) -> Option<()> {
    let exe = service_exe(folder);
    std::fs::copy(std::env::current_exe().ok()?, &exe).ok()?;
    let command = HSTRING::from(format!("\"{}\" {}", exe.display(), service::ARG));
    let manager = Handle::manager(SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE)?;
    unsafe {
        let service = Handle(
            CreateServiceW(
                manager.0,
                SERVICE,
                w!("Vitals CPU temperature"),
                SERVICE_START | SERVICE_CHANGE_CONFIG,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_AUTO_START,
                SERVICE_ERROR_NORMAL,
                &command,
                None,
                None,
                None,
                None,
                None,
            )
            .ok()?,
        );
        let set = |level, info: *const std::ffi::c_void| {
            ChangeServiceConfig2W(service.0, level, Some(info)).ok()
        };
        let mut text = HSTRING::from("Reads the processor's temperature for Vitals.").to_vec();
        text.push(0);
        let about = SERVICE_DESCRIPTIONW { lpDescription: windows::core::PWSTR(text.as_mut_ptr()) };
        set(SERVICE_CONFIG_DESCRIPTION, &about as *const _ as *const _)?;
        // Of all the system's powers it keeps only the one every program has.
        let mut keep: Vec<u16> = "SeChangeNotifyPrivilege\0\0".encode_utf16().collect();
        let keep = SERVICE_REQUIRED_PRIVILEGES_INFOW {
            pmszRequiredPrivileges: windows::core::PWSTR(keep.as_mut_ptr()),
        };
        set(SERVICE_CONFIG_REQUIRED_PRIVILEGES_INFO, &keep as *const _ as *const _)?;
        StartServiceW(service.0, None).ok()
    }
}

/// The driver stays, because other programs may use it. Windows lists it among the installed apps.
pub fn remove() -> Outcome {
    if !remove_service() {
        return Outcome::ServiceFailed;
    }
    if let Some(folder) = folder() {
        let _ = std::fs::remove_file(service_exe(&folder));
        // Only goes if nothing else is in it.
        let _ = std::fs::remove_dir(folder);
    }
    Outcome::Done
}

/// `true` when it is gone, even if it never existed.
fn remove_service() -> bool {
    let access = SERVICE_STOP | SERVICE_QUERY_STATUS | 0x10000; // DELETE
    let Some(s) = Service::open(SC_MANAGER_CONNECT, access) else {
        return Service::open(SC_MANAGER_CONNECT, SERVICE_QUERY_STATUS).is_none();
    };
    let mut status = SERVICE_STATUS::default();
    unsafe {
        let _ = ControlService(s.service.0, SERVICE_CONTROL_STOP, &mut status);
        // Its file can't be deleted before it has ended.
        for _ in 0..50 {
            let known = QueryServiceStatus(s.service.0, &mut status).is_ok();
            if !known || status.dwCurrentState == SERVICE_STOPPED {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let gone = DeleteService(s.service.0).is_ok();
        std::thread::sleep(Duration::from_millis(200));
        gone
    }
}

struct Handle(SC_HANDLE);

impl Handle {
    fn manager(access: u32) -> Option<Self> {
        unsafe { OpenSCManagerW(None, None, access) }.ok().map(Self)
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { CloseServiceHandle(self.0) };
    }
}

struct Service {
    service: Handle,
    _manager: Handle,
}

impl Service {
    fn open(manager: u32, service: u32) -> Option<Self> {
        let manager = Handle::manager(manager)?;
        let service = unsafe { OpenServiceW(manager.0, SERVICE, service) }.ok().map(Handle)?;
        Some(Self { service, _manager: manager })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashes() {
        let empty = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        assert_eq!(sha256(b"").as_deref(), Some(empty));
    }

    #[test]
    fn every_failure_is_explained() {
        assert_eq!(explain(Outcome::Done as u32), None);
        assert_eq!(explain(Outcome::Restart as u32), Some("Restart Windows to finish."));
        assert!(explain(Outcome::ServiceFailed as u32).is_some_and(|t| t.contains("helper")));
    }
}
