use color_eyre::Report;
use rustypipe::error::{Error, ExtractionError};

use super::App;
use crate::api;
use crate::applog::log;
use crate::state::ToastLevel;

const HTTP_SERVER_ERROR: u16 = 500;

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
