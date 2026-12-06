//! The paste pack goes to the macOS clipboard and is cleared after 2
//! minutes, unless the user copied something else in the meantime.

use sha2::{Digest, Sha256};
use std::io::{self, Write};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub trait Clipboard: Send + Sync {
    fn set(&self, text: &str) -> io::Result<()>;
    fn get(&self) -> io::Result<String>;
}

/// `pbcopy` / `pbpaste`.
pub struct Pbcopy;

impl Clipboard for Pbcopy {
    fn set(&self, text: &str) -> io::Result<()> {
        let mut child = Command::new("pbcopy").stdin(Stdio::piped()).spawn()?;
        child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("no stdin"))?
            .write_all(text.as_bytes())?;
        let status = child.wait()?;
        if status.success() {
            Ok(())
        } else {
            Err(io::Error::other("pbcopy failed"))
        }
    }

    fn get(&self) -> io::Result<String> {
        let out = Command::new("pbpaste").output()?;
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }
}

/// In-memory clipboard for tests.
#[derive(Default)]
pub struct FakeClipboard(Mutex<String>);

impl Clipboard for FakeClipboard {
    fn set(&self, text: &str) -> io::Result<()> {
        *self.0.lock().map_err(|_| io::Error::other("poisoned"))? = text.to_string();
        Ok(())
    }

    fn get(&self) -> io::Result<String> {
        Ok(self
            .0
            .lock()
            .map_err(|_| io::Error::other("poisoned"))?
            .clone())
    }
}

pub fn hash(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// After `after`, empty the clipboard if it still holds the text with `hash`.
pub fn clear_later(clip: Arc<dyn Clipboard>, text_hash: String, after: Duration) {
    std::thread::spawn(move || {
        std::thread::sleep(after);
        if clip.get().map(|t| hash(&t) == text_hash).unwrap_or(false) {
            let _ = clip.set("");
        }
    });
}

/// Hashes of packs that this run put on the clipboard. Shutdown clears the
/// clipboard if it still holds one of them.
#[derive(Default)]
pub struct PendingClears(Mutex<Vec<String>>);

impl PendingClears {
    pub fn add(&self, text_hash: String) {
        if let Ok(mut v) = self.0.lock() {
            v.push(text_hash);
        }
    }

    /// Empty the clipboard now if it holds a pack from this run.
    pub fn flush(&self, clip: &dyn Clipboard) {
        let hashes = match self.0.lock() {
            Ok(mut v) => std::mem::take(&mut *v),
            Err(_) => return,
        };
        if clip.get().is_ok_and(|t| hashes.contains(&hash(&t))) {
            let _ = clip.set("");
        }
    }
}
