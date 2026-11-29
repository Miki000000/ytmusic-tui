use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use color_eyre::Report;
use rustypipe::error::{Error, ExtractionError};

use super::App;
use crate::api;
use crate::state::ToastLevel;

const LOG_CAP_BYTES: u64 = 1_000_000;
const HTTP_SERVER_ERROR: u16 = 500;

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

fn friendly(error: &Report, what: &str) -> String {
    if api::is_auth_error(error) {
        return "Session expired: press L to sign in".to_owned();
    }
    match error.downcast_ref::<Error>() {
        Some(Error::Http(_)) => "No internet connection".to_owned(),
        Some(Error::HttpStatus(status, _)) if *status >= HTTP_SERVER_ERROR => {
            "YouTube is having trouble, try again later".to_owned()
        }
        Some(Error::Extraction(ExtractionError::NotFound { .. })) => {
            format!("Couldn't find that: {what}")
        }
        _ => format!("Couldn't {what}"),
    }
}

impl App {
    pub(super) fn fail(&mut self, what: &str, error: &Report) {
        log(what, &format!("{error:#}"));
        self.toast(ToastLevel::Error, friendly(error, what));
    }

    pub(super) fn fail_with(&mut self, message: &str, detail: &str) {
        log(message, detail);
        self.toast(ToastLevel::Error, message);
    }
}
