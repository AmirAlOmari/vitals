//! Asks GitHub for the latest version of Vitals. Only used if the user turned that on.
//!
//! Through `curl`, which comes with Windows and with nearly every Linux. That spares Vitals a library
//! for encrypted connections, which would be bigger than the rest of the terminal version.

use serde_json::Value;
use std::process::{Command, Stdio};
use vitals_core::ports::Releases;

const LATEST: &str = "https://api.github.com/repos/AmirAlOmari/vitals/releases/latest";
/// Where the user can read what's new and download it.
pub const PAGE: &str = "https://github.com/AmirAlOmari/vitals/releases/latest";

pub struct GitHub;

impl Releases for GitHub {
    fn latest(&self) -> Option<String> {
        let mut curl = curl();
        // No settings of the user's, no more than a megabyte, and nothing but encrypted.
        curl.args(["-q", "-fsSL", "--proto", "=https", "--max-time", "20"]);
        curl.args(["--max-filesize", "1000000", "-A", "vitals", LATEST]);
        let out = curl.stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
        out.status.success().then(|| version(&out.stdout))?
    }
}

#[cfg(windows)]
fn curl() -> Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    // By its full path, so that no other program of that name gets started.
    let windows = std::env::var_os("SystemRoot").unwrap_or("C:\\Windows".into());
    let mut c = Command::new(std::path::Path::new(&windows).join("System32\\curl.exe"));
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

#[cfg(not(windows))]
fn curl() -> Command {
    Command::new("curl")
}

fn version(answer: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(answer).ok()?;
    Some(v["tag_name"].as_str()?.strip_prefix('v')?.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_number() {
        assert_eq!(version(br#"{"tag_name":"v0.1.38","x":1}"#).as_deref(), Some("0.1.38"));
        assert_eq!(version(br#"{"message":"rate limit"}"#), None);
        assert_eq!(version(b"<html>"), None);
    }
}
