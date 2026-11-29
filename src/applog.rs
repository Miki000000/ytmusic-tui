use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const LOG_CAP_BYTES: u64 = 1_000_000;

fn log_path() -> Option<PathBuf> {
    let base = dirs::state_dir().or_else(dirs::data_local_dir)?;
    Some(base.join("ytmusic-tui").join("ytmusic-tui.log"))
}

fn append(line: &str) -> std::io::Result<()> {
    let Some(path) = log_path() else {
        return Ok(());
    };
    if let Some(parent) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
    }
    let oversized = std::fs::metadata(&path).is_ok_and(|meta| meta.len() > LOG_CAP_BYTES);
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(!oversized)
        .write(true)
        .truncate(oversized)
        .mode(0o600)
        .open(path)?;
    writeln!(file, "{line}")
}

pub fn log(context: &str, detail: &str) {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    if append(&format!("{seconds} {context}: {detail}")).is_err() {
        // Logging is best effort because a full disk must never break the player.
    }
}
