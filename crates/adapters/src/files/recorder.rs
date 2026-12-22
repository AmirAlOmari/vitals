//! Lets only one running copy of Vitals write history and requests.
//!
//! The window and the terminal version can run side by side, and both read the same computer. If both
//! wrote it down, everything would be there twice. So the first one to write holds a lock until it
//! ends, and then the other takes over. The system releases the lock even after a crash.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct Recorder {
    dir: PathBuf,
    lock: Arc<Mutex<Option<File>>>,
}

impl Recorder {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir, lock: Arc::default() }
    }

    /// Whether this copy is the one that writes. Takes the lock if it is free.
    pub fn is_us(&self) -> bool {
        let mut lock = self.lock.lock().unwrap();
        if lock.is_some() {
            return true;
        }
        let _ = std::fs::create_dir_all(&self.dir);
        let path = self.dir.join("recording.lock");
        let file = OpenOptions::new().create(true).truncate(false).write(true).open(path);
        // Without a file there is nothing to lock. Writing the rest will fail by itself then.
        let Ok(file) = file else { return true };
        match file.try_lock() {
            Err(TryLockError::WouldBlock) => false,
            // Some network drives have no locks. Better written twice than never.
            Ok(()) | Err(TryLockError::Error(_)) => {
                *lock = Some(file);
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_at_a_time() {
        let dir = std::env::temp_dir().join(format!("vitals-test-lock-{}", std::process::id()));
        let (a, b) = (Recorder::new(dir.clone()), Recorder::new(dir.clone()));
        assert!(a.is_us() && a.is_us() && a.clone().is_us());
        assert!(!b.is_us());
        drop(a);
        assert!(b.is_us(), "the other takes over");
        drop(b);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
