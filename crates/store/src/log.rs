use std::io::Write;
use std::path::Path;

/// Append one JSON line to `<home>/logs/carryover.log`. Never fails the caller.
/// Fields must be IDs, counts and error kinds only, never session text.
pub fn log_event(home: &Path, event: &str, fields: &[(&str, &str)]) {
    let _ = try_log(home, event, fields);
}

fn try_log(home: &Path, event: &str, fields: &[(&str, &str)]) -> std::io::Result<()> {
    // Never create logs/ in a folder that is not ours: it would make that
    // folder look like a store and defeat the foreign-folder refusal.
    crate::files::refuse_foreign_dir(home)?;
    let dir = home.join("logs");
    create_private_dir(&dir)?;
    let mut obj = serde_json::Map::new();
    obj.insert("ts".into(), jiff::Timestamp::now().to_string().into());
    obj.insert("event".into(), event.into());
    for (k, v) in fields {
        obj.insert((*k).into(), (*v).into());
    }
    let mut line = serde_json::Value::Object(obj).to_string();
    line.push('\n');
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("carryover.log"))?;
    f.write_all(line.as_bytes())
}

#[cfg(unix)]
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

#[cfg(not(unix))]
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)
}
