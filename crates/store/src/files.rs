use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

/// Write `bytes` to `path` via a temp file in the same directory, fsync, then rename.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().expect("path has a parent");
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

/// Create `dir` (and parents) and set its mode to 0700, also when it already exists.
pub fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}

/// Names a store creates. A folder with other entries and no manifest is not
/// a store: refuse it, so `CARRYOVER_HOME` pointed at the wrong folder does
/// not change its mode or fill it with files.
const STORE_NAMES: &[&str] = &[
    "manifest.json",
    ".lock",
    ".open.lock",
    ".metadata_never_index",
    "sessions",
    "sessions.jsonl",
    "index.sqlite",
    "index.sqlite-wal",
    "index.sqlite-shm",
    "logs",
    "config.toml",
    "facts.jsonl",
    "facts.lock",
    "facts.last",
    "audit.jsonl",
    "ui.json",
];

pub fn refuse_foreign_dir(dir: &Path) -> std::io::Result<()> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Ok(()); // missing: it will be created
    };
    let mut any = false;
    for e in entries.flatten() {
        any = true;
        if STORE_NAMES.iter().any(|n| e.file_name() == *n) {
            return Ok(());
        }
    }
    if any {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "not a carryover store (no manifest)",
        ));
    }
    Ok(())
}
