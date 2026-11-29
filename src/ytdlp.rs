//! Locates yt-dlp, which resolves stream URLs, and offers to download the official standalone build when it is missing.

use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use color_eyre::Result;
use color_eyre::eyre::{bail, eyre};
use sha2::{Digest as _, Sha256};

const BINARY: &str = "yt-dlp";
const RELEASE_API: &str = "https://api.github.com/repos/yt-dlp/yt-dlp/releases/latest";
const CHECKSUMS_ASSET: &str = "SHA2-256SUMS";
const USER_AGENT: &str = "ytmusic-tui";
const BYTES_PER_MB: f64 = 1_048_576.0;
const DIR_MODE: u32 = 0o700;
const FILE_MODE: u32 = 0o755;
const MISSING: &str = "yt-dlp is required to stream audio: install it with your package manager, or run ytmusic-tui again and accept the download";

struct Release {
    asset: String,
    url: String,
    size: u64,
    checksums_url: String,
}

#[expect(
    clippy::print_stderr,
    reason = "plain terminal prompt before the TUI starts"
)]
fn say(text: &str) {
    eprint!("{text}");
}

#[expect(
    clippy::cast_precision_loss,
    reason = "only used to show a size in megabytes"
)]
const fn megabytes(bytes: u64) -> f64 {
    bytes as f64 / BYTES_PER_MB
}

fn managed_path() -> Option<PathBuf> {
    Some(
        dirs::data_dir()?
            .join("ytmusic-tui")
            .join("bin")
            .join(BINARY),
    )
}

fn find() -> Option<PathBuf> {
    let on_path = std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|dir| dir.join(BINARY))
            .find(|candidate| candidate.is_file())
    });
    on_path.or_else(|| managed_path().filter(|path| path.is_file()))
}

fn asset_name() -> Result<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Ok("yt-dlp_linux"),
        ("linux", "aarch64") => Ok("yt-dlp_linux_aarch64"),
        ("macos", _) => Ok("yt-dlp_macos"),
        (os, arch) => bail!("no official yt-dlp build for {os}/{arch}; install yt-dlp manually"),
    }
}

async fn latest_release(http: &reqwest::Client, asset: &str) -> Result<Release> {
    let release: serde_json::Value = http
        .get(RELEASE_API)
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let assets = release
        .get("assets")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| eyre!("release has no assets"))?;
    let find = |wanted: &str| {
        assets
            .iter()
            .find(|entry| entry.get("name").and_then(serde_json::Value::as_str) == Some(wanted))
    };
    let url_of = |entry: &serde_json::Value| {
        entry
            .get("browser_download_url")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    };
    let binary = find(asset).ok_or_else(|| eyre!("release has no {asset}"))?;
    let checksums =
        find(CHECKSUMS_ASSET).ok_or_else(|| eyre!("release has no {CHECKSUMS_ASSET}"))?;
    Ok(Release {
        asset: asset.to_owned(),
        url: url_of(binary).ok_or_else(|| eyre!("{asset} has no download URL"))?,
        size: binary
            .get("size")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| eyre!("{asset} has no size"))?,
        checksums_url: url_of(checksums).ok_or_else(|| eyre!("checksums have no download URL"))?,
    })
}

async fn confirm(release: &Release, dir: &Path) -> Result<bool> {
    say(&format!(
        "yt-dlp is required to stream audio. Download the official standalone build {} ({:.1} MB) to {}? [Y/n] ",
        release.asset,
        megabytes(release.size),
        dir.display()
    ));
    let answer = tokio::task::spawn_blocking(|| {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).map(|_| line)
    })
    .await??;
    Ok(matches!(
        answer.trim().to_lowercase().as_str(),
        "" | "y" | "yes"
    ))
}

async fn download(http: &reqwest::Client, release: &Release) -> Result<Vec<u8>> {
    let mut response = http
        .get(&release.url)
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .send()
        .await?
        .error_for_status()?;
    let mut bytes = Vec::with_capacity(usize::try_from(release.size)?);
    while let Some(chunk) = response.chunk().await? {
        bytes.extend_from_slice(&chunk);
        say(&format!(
            "\r  {:.1} / {:.1} MB",
            megabytes(u64::try_from(bytes.len())?),
            megabytes(release.size)
        ));
    }
    say("\n");
    Ok(bytes)
}

fn expected_checksum(sums: &str, asset: &str) -> Result<String> {
    sums.lines()
        .filter_map(|line| line.split_once(char::is_whitespace))
        .find(|(_, name)| name.trim().trim_start_matches('*') == asset)
        .map(|(hash, _)| hash.to_lowercase())
        .ok_or_else(|| eyre!("{asset} is not listed in {CHECKSUMS_ASSET}"))
}

fn install(path: &Path, bytes: &[u8], expected: &str) -> Result<()> {
    let actual = format!("{:x}", Sha256::digest(bytes));
    if actual != expected {
        bail!("checksum mismatch: expected {expected}, got {actual}");
    }
    let dir = path
        .parent()
        .ok_or_else(|| eyre!("install path has no directory"))?;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(DIR_MODE)
        .create(dir)?;
    let partial = path.with_extension("part");
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(FILE_MODE)
        .open(&partial)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::fs::rename(&partial, path)?;
    Ok(())
}

async fn fetch_and_install(http: &reqwest::Client, release: Release, path: PathBuf) -> Result<()> {
    let sums = http
        .get(&release.checksums_url)
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    let expected = expected_checksum(&sums, &release.asset)?;
    let bytes = download(http, &release).await?;
    tokio::task::spawn_blocking(move || install(&path, &bytes, &expected)).await?
}

/// Path of a usable yt-dlp, downloading the official build into our data dir after asking.
pub async fn ensure() -> Result<PathBuf> {
    if let Some(path) = tokio::task::spawn_blocking(find).await? {
        return Ok(path);
    }
    let path = managed_path().ok_or_else(|| eyre!(MISSING))?;
    let dir = path
        .parent()
        .ok_or_else(|| eyre!("install path has no directory"))?
        .to_owned();
    let http = reqwest::Client::new();
    let release = latest_release(&http, asset_name()?).await?;
    if !confirm(&release, &dir).await? {
        bail!(MISSING);
    }
    fetch_and_install(&http, release, path.clone()).await?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{expected_checksum, install};

    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            if let Err(error) = std::fs::remove_dir_all(&self.0) {
                assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
            }
        }
    }

    #[test]
    fn finds_the_checksum_of_one_asset() {
        let sums = "AAA  yt-dlp\nbbb  yt-dlp_linux\nccc *yt-dlp_macos\n";
        assert_eq!(
            expected_checksum(sums, "yt-dlp_linux").unwrap_or_default(),
            "bbb"
        );
        assert_eq!(
            expected_checksum(sums, "yt-dlp_macos").unwrap_or_default(),
            "ccc"
        );
        let error = expected_checksum(sums, "yt-dlp_win.exe").expect_err("not listed");
        assert!(error.to_string().contains("yt-dlp_win.exe"));
    }

    #[test]
    fn install_rejects_a_bad_checksum_and_leaves_no_binary() {
        let dir = Scratch(std::env::temp_dir().join(format!(
            "install_rejects_a_bad_checksum_and_leaves_no_binary-{}",
            std::process::id()
        )));
        let path = dir.0.join("yt-dlp");
        let error = install(&path, b"payload", "deadbeef").expect_err("bad checksum");
        assert!(error.to_string().contains("checksum mismatch"));
        assert!(!path.exists());
    }
}
