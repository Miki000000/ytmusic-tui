use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use color_eyre::Result;
use color_eyre::eyre::{bail, eyre};
mod browser_cookies;

use browser_cookies::{COOKIE_HOST, YOUTUBE_MUSIC_COOKIES};
pub use browser_cookies::{KeyringAccess, KeyringNeeded};

use crate::api::Api;
use crate::model::CookieSource;

const NETSCAPE_FIELDS: usize = 7;
const NETSCAPE_NAME_FIELD: usize = 5;
const NETSCAPE_HEADER: &str = "# Netscape HTTP Cookie File\n";

fn stored_path() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("ytmusic-tui").join("cookies.txt"))
}

fn source_path() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("ytmusic-tui").join("source.txt"))
}

fn write_private(path: &Path, text: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(text.as_bytes())?;
    Ok(())
}

fn fields(line: &str) -> Vec<&str> {
    line.split('\t').collect()
}

fn to_netscape(cookies: &[browser_cookies::Cookie]) -> String {
    let mut out = String::from(NETSCAPE_HEADER);
    for cookie in cookies {
        let prefix = if cookie.http_only { "#HttpOnly_" } else { "" };
        let secure = if cookie.secure { "TRUE" } else { "FALSE" };
        let line = [
            format!("{prefix}{COOKIE_HOST}"),
            "TRUE".to_owned(),
            cookie.path.clone(),
            secure.to_owned(),
            cookie.expires.to_string(),
            cookie.name.clone(),
            cookie.value.clone(),
        ]
        .join("\t");
        out.push_str(&line);
        out.push('\n');
    }
    out
}

/// Keeps only the allowlisted names on the `.youtube.com` host, so nothing else is ever stored.
fn youtube_only(netscape: &str) -> String {
    let mut out = String::from(NETSCAPE_HEADER);
    for line in netscape.lines() {
        let columns = fields(line);
        let domain = columns
            .first()
            .map_or("", |d| d.trim_start_matches("#HttpOnly_"));
        let name = columns
            .get(NETSCAPE_NAME_FIELD)
            .copied()
            .unwrap_or_default();
        if columns.len() >= NETSCAPE_FIELDS
            && domain == COOKIE_HOST
            && YOUTUBE_MUSIC_COOKIES.contains(&name)
        {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn has_sapisid(netscape: &str) -> bool {
    netscape
        .lines()
        .any(|l| fields(l).get(NETSCAPE_NAME_FIELD) == Some(&"SAPISID"))
}

fn read_if_present(path: &Path) -> Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub fn load() -> Result<Option<String>> {
    let Some(path) = stored_path() else {
        return Ok(None);
    };
    Ok(read_if_present(&path)?.filter(|text| has_sapisid(text)))
}

fn store(text: &str) -> Result<()> {
    write_private(
        &stored_path().ok_or_else(|| eyre!("no config directory"))?,
        text,
    )
}

fn remove_if_present(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
        Ok(()) | Err(_) => Ok(()),
    }
}

pub fn forget() -> Result<()> {
    let cookies = stored_path().map(|path| remove_if_present(&path));
    let source = source_path().map(|path| remove_if_present(&path));
    cookies.unwrap_or(Ok(()))?;
    source.unwrap_or(Ok(()))
}

fn remember(label: &str) -> Result<()> {
    let path = source_path().ok_or_else(|| eyre!("no config directory"))?;
    write_private(&path, label)
}

fn remembered() -> Result<Option<String>> {
    let Some(path) = source_path() else {
        return Ok(None);
    };
    Ok(read_if_present(&path)?
        .map(|label| label.trim().to_owned())
        .filter(|label| !label.is_empty()))
}

pub async fn extract(source: CookieSource, access: KeyringAccess) -> Result<String> {
    let label = source.label.clone();
    let cookies =
        tokio::task::spawn_blocking(move || browser_cookies::read(&source.store, access)).await??;
    if cookies.is_empty() {
        bail!("{label}: no signed-in YouTube session found");
    }
    let saved = label.clone();
    tokio::task::spawn_blocking(move || remember(&saved)).await??;
    Ok(to_netscape(&cookies))
}

/// Re-reads the browser profile the user logged in from, because the live browser keeps rotating the session cookies.
pub async fn refresh(api: &Api) -> Result<()> {
    let label = tokio::task::spawn_blocking(remembered)
        .await??
        .ok_or_else(|| eyre!("no browser was saved at login"))?;
    let wanted = label.clone();
    let source = tokio::task::spawn_blocking(move || crate::browsers::resolve(&wanted))
        .await?
        .ok_or_else(|| eyre!("the browser profile `{label}` is gone"))?;
    let netscape = extract(source, KeyringAccess::Silent).await?;
    login(api, &netscape).await
}

pub async fn login(api: &Api, netscape: &str) -> Result<()> {
    let text = youtube_only(netscape);
    if !has_sapisid(&text) {
        bail!("the cookies have no signed-in YouTube session (SAPISID missing)");
    }
    api.authenticate(&text).await?;
    tokio::task::spawn_blocking(move || store(&text)).await?
}

fn read_cookie_file(path: &str) -> Result<String> {
    Ok(std::fs::read_to_string(path)?)
}

#[expect(clippy::print_stdout, reason = "CLI output")]
pub async fn cli(args: &[String]) -> Result<bool> {
    let Some(command) = args.first() else {
        return Ok(false);
    };
    let api = Api::new()?;
    match command.as_str() {
        "login" => {
            let netscape = match (args.get(1).map(String::as_str), args.get(2)) {
                (Some("--browser"), Some(browser)) => {
                    let name = browser.clone();
                    let source =
                        tokio::task::spawn_blocking(move || crate::browsers::resolve(&name))
                            .await?
                            .ok_or_else(|| eyre!("no browser profile named `{browser}` found"))?;
                    extract(source, KeyringAccess::Prompt).await?
                }
                (Some("--cookies"), Some(file)) => {
                    let file = file.clone();
                    tokio::task::spawn_blocking(move || read_cookie_file(&file)).await??
                }
                _ => bail!("usage: ytmusic-tui login --browser <name> | --cookies <file>"),
            };
            login(&api, &netscape).await?;
            let liked = api.library(crate::model::LibrarySection::Liked).await;
            match liked {
                Ok(items) => println!(
                    "Logged in ({} liked songs on the first page)",
                    items.results.len()
                ),
                Err(error) => println!("Logged in, but the library could not be read: {error}"),
            }
        }
        "logout" => {
            api.deauthenticate().await?;
            tokio::task::spawn_blocking(forget).await??;
            println!("Logged out");
        }
        other => bail!("unknown command `{other}` (expected login or logout)"),
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::{has_sapisid, youtube_only};

    #[test]
    fn keeps_only_allowlisted_youtube_cookies() {
        let raw = "# Netscape HTTP Cookie File\n\
            .google.com\tTRUE\t/\tTRUE\t0\tSID\tx\n\
            #HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tx\n\
            .youtube.com\tTRUE\t/\tTRUE\t0\tPREF\ty\n\
            www.youtube.com\tTRUE\t/\tTRUE\t0\t__Secure-3PSID\tz\n";
        let kept = youtube_only(raw);
        assert!(has_sapisid(&kept), "SAPISID kept");
        assert!(!kept.contains("google.com"), "foreign host dropped");
        assert!(!kept.contains("PREF"), "non-allowlisted name dropped");
        assert!(
            !kept.contains("www.youtube.com"),
            "other youtube hosts dropped"
        );
        assert_eq!(kept.lines().count(), 2, "header plus one cookie");
    }
}
