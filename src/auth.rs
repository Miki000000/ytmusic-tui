use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use color_eyre::Result;
use color_eyre::eyre::{bail, eyre};
use tokio::process::Command;

use crate::api::Api;

const NETSCAPE_HEADER: &str = "# Netscape HTTP Cookie File\n";

fn runtime_dir() -> PathBuf {
    dirs::runtime_dir().unwrap_or_else(std::env::temp_dir)
}

fn stored_path() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("ytmusic-tui").join("cookies.txt"))
}

fn write_private(path: &Path, text: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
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

/// Drops every cookie that is not a youtube.com one, so unrelated sessions never touch disk.
fn youtube_only(netscape: &str) -> String {
    let mut out = String::from(NETSCAPE_HEADER);
    for line in netscape.lines() {
        let f = fields(line);
        let domain = f.first().map_or("", |d| d.trim_start_matches("#HttpOnly_"));
        if f.len() >= 7 && domain.trim_start_matches('.').ends_with("youtube.com") {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn has_sapisid(netscape: &str) -> bool {
    netscape
        .lines()
        .any(|l| fields(l).get(5) == Some(&"SAPISID"))
}

pub fn load() -> Option<String> {
    std::fs::read_to_string(stored_path()?)
        .ok()
        .filter(|t| has_sapisid(t))
}

fn store(text: &str) -> Result<()> {
    write_private(
        &stored_path().ok_or_else(|| eyre!("no config directory"))?,
        text,
    )
}

pub fn forget() {
    if let Some(path) = stored_path() {
        drop(std::fs::remove_file(path));
    }
}

fn take_extracted(path: &Path) -> Result<String> {
    let text = std::fs::read_to_string(path)?;
    drop(std::fs::remove_file(path));
    Ok(text)
}

/// `browser` is passed to yt-dlp as is, so `firefox:/path/to/profile` selects a profile.
pub async fn extract(browser: &str) -> Result<String> {
    let tmp = runtime_dir().join(format!("ytmusic-tui-{}-extract.txt", std::process::id()));
    // Seed the header because yt-dlp refuses a cookie file that is empty or lacks it.
    write_private(&tmp, NETSCAPE_HEADER)?;
    let output = Command::new("yt-dlp")
        .args(["--cookies-from-browser", browser, "--cookies"])
        .arg(&tmp)
        .args([
            "--skip-download",
            "--no-warnings",
            "https://music.youtube.com",
        ])
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .map_err(|e| eyre!("could not run yt-dlp: {e}"))?;
    let text = take_extracted(&tmp)?;
    if has_sapisid(&text) {
        return Ok(youtube_only(&text));
    }
    // The exit status is not checked because yt-dlp exits non-zero on the bare homepage URL even when the dump worked.
    let stderr = String::from_utf8_lossy(&output.stderr);
    let reason = stderr
        .lines()
        .rev()
        .find(|l| l.contains("ERROR") && !l.contains("Unsupported URL"))
        .unwrap_or("no signed-in YouTube session found");
    bail!("{browser}: {}", reason.trim_start_matches("ERROR: "))
}

pub async fn login(api: &Api, netscape: &str) -> Result<()> {
    let text = youtube_only(netscape);
    if !has_sapisid(&text) {
        bail!("the cookies have no signed-in YouTube session (SAPISID missing)");
    }
    api.authenticate(&text).await?;
    store(&text)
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
                    extract(&crate::browsers::resolve(browser)).await?
                }
                (Some("--cookies"), Some(file)) => read_cookie_file(file)?,
                _ => bail!("usage: ytmusic-tui login --browser <name> | --cookies <file>"),
            };
            login(&api, &netscape).await?;
            let liked = api.library(crate::state::LibrarySection::Liked).await;
            match liked {
                Ok(items) => println!("Logged in ({} liked songs)", items.len()),
                Err(e) => println!("Logged in, but the library could not be read: {e}"),
            }
        }
        "logout" => {
            api.deauthenticate().await;
            forget();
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
    fn keeps_only_youtube_cookies() {
        let raw = "# Netscape HTTP Cookie File\n\
            .google.com\tTRUE\t/\tTRUE\t0\tSID\tx\n\
            #HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tx\n\
            .youtube.com\tTRUE\t/\tTRUE\t0\tPREF\ty\n";
        let kept = youtube_only(raw);
        assert!(has_sapisid(&kept));
        assert!(!kept.contains("google.com"));
        assert_eq!(kept.lines().count(), 3);
    }
}
