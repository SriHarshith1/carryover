//! Helpers for tests in other crates. Not part of the format.

/// Does this process obey file mode bits? False as root (for example a
/// local run under `sudo` or in a root container), where a 0o000 file is
/// still readable. Tests that use 0o000 files skip when this is false.
#[doc(hidden)]
pub fn perms_enforced() -> bool {
    use std::os::unix::fs::PermissionsExt;
    let Ok(dir) = tempfile_dir() else { return true };
    let p = dir.join("probe");
    if std::fs::write(&p, b"x").is_err() {
        return true;
    }
    let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o000));
    let readable = std::fs::read(&p).is_ok();
    let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600));
    let _ = std::fs::remove_dir_all(&dir);
    !readable
}

fn tempfile_dir() -> std::io::Result<std::path::PathBuf> {
    let d = std::env::temp_dir().join(format!(
        "carryover-perms-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir(&d)?;
    Ok(d)
}
