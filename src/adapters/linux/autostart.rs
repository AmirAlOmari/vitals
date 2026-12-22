//! The file that starts Vitals when the user signs in.

use crate::core::ports::Autostart;
use std::path::{Path, PathBuf};

pub struct DesktopEntry;

impl Autostart for DesktopEntry {
    fn enabled(&self) -> bool {
        std::fs::read_to_string(path()).is_ok_and(|s| !s.lines().any(|l| l == "Hidden=true"))
    }

    fn set(&self, on: bool) {
        let path = path();
        if !on {
            let _ = std::fs::remove_file(path);
            return;
        }
        let Ok(exe) = std::env::current_exe() else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, entry(&exe));
    }
}

fn path() -> PathBuf {
    super::xdg("XDG_CONFIG_HOME", ".config").join("autostart/vitals.desktop")
}

fn command(exe: &Path) -> String {
    // Inside quotes these four need a backslash, which the file format then wants doubled. A
    // percent sign would start a placeholder.
    let mut quoted = String::new();
    for c in exe.to_string_lossy().chars() {
        match c {
            '\\' => quoted += r"\\\\",
            '"' | '`' | '$' => {
                quoted += r"\\";
                quoted.push(c);
            }
            '%' => quoted += "%%",
            c => quoted.push(c),
        }
    }
    format!("Exec=\"{quoted}\" --tray")
}

fn entry(exe: &Path) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=Vitals\nComment=System, GPU and LM Studio monitor\n{}\nIcon=vitals\nTerminal=false\n",
        command(exe)
    )
}

/// Points the entry at this copy if Vitals has been moved since it was made.
pub fn refresh() {
    let Ok(exe) = std::env::current_exe() else { return };
    let moved = std::fs::read_to_string(path()).is_ok_and(|s| !s.contains(&command(&exe)));
    if moved && DesktopEntry.enabled() {
        DesktopEntry.set(true);
    }
}

#[cfg(test)]
mod tests {
    use super::command;
    use std::path::Path;

    #[test]
    fn odd_paths_are_quoted() {
        assert_eq!(
            command(Path::new("/opt/my apps/vitals")),
            r#"Exec="/opt/my apps/vitals" --tray"#
        );
        assert_eq!(command(Path::new("/a$b/50%")), r#"Exec="/a\\$b/50%%" --tray"#);
    }
}
