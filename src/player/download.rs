use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use color_eyre::Result;
use color_eyre::eyre::{bail, eyre};
use reqwest::header::{CONTENT_RANGE, RANGE};
use rustypipe::client::RustyPipe;
use rustypipe::model::{AudioCodec, AudioFormat};
use tokio::process::Command;
use tokio::task::JoinHandle;

use super::sidx;
use super::stream::{Plan, Shared, Staged, Stream};

const HEAD_SECS: u64 = 10;
const CHUNK_SECS: u64 = 10;
const READ_AHEAD_SECS: u64 = 30;
const FALLBACK_BYTES_PER_SEC: u64 = 16_000;
const MIN_CHUNK_BYTES: u64 = 64 * 1024;
const MAX_CHUNK_BYTES: u64 = 1_000_000;
const AAC_ITAG: u32 = 140;
const BITS_PER_BYTE: u64 = 8;
const FORMAT: &str = "bestaudio[ext=m4a]/bestaudio[acodec^=mp4a]";

enum Resolving {
    Pending(JoinHandle<Result<String>>),
    Ready(String),
    Failed(String),
}

impl Resolving {
    fn spawn(ytdlp: PathBuf, id: String) -> Self {
        Self::Pending(tokio::spawn(async move { resolve(&ytdlp, &id).await }))
    }

    async fn url(&mut self) -> Result<String> {
        if let Self::Pending(handle) = self {
            *self = match handle.await {
                Ok(Ok(url)) => Self::Ready(url),
                Ok(Err(error)) => Self::Failed(error.to_string()),
                Err(error) => Self::Failed(error.to_string()),
            };
        }
        match self {
            Self::Ready(url) => Ok(url.clone()),
            Self::Failed(reason) => Err(eyre!(reason.clone())),
            Self::Pending(_) => Err(eyre!("resolver did not finish")),
        }
    }
}

impl Drop for Resolving {
    fn drop(&mut self) {
        if let Self::Pending(handle) = self {
            handle.abort();
        }
    }
}

pub fn param<'a>(url: &'a str, key: &str) -> Option<&'a str> {
    url.split(['?', '&'])
        .filter_map(|pair| pair.split_once('='))
        .find_map(|(name, value)| (name == key).then_some(value))
}

fn num(url: &str, key: &str) -> Option<u64> {
    param(url, key)?.parse().ok()
}

async fn resolve(ytdlp: &Path, id: &str) -> Result<String> {
    let output = Command::new(ytdlp)
        .args(["-f", FORMAT, "-g", "--no-playlist", "--no-warnings"])
        .arg(format!("https://music.youtube.com/watch?v={id}"))
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    if let Some(url) = stdout.lines().find(|line| line.starts_with("http")) {
        return Ok(url.to_owned());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let reason = stderr
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("no stream returned");
    Err(eyre!("yt-dlp: {}", reason.trim()))
}

async fn get_range(
    http: &reqwest::Client,
    url: &str,
    from: u64,
    to: u64,
) -> Result<(Vec<u8>, Option<u64>)> {
    let response = http
        .get(url)
        .header(RANGE, format!("bytes={from}-{}", to - 1))
        .send()
        .await?
        .error_for_status()?;
    let total = response
        .headers()
        .get(CONTENT_RANGE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.rsplit('/').next())
        .and_then(|total| total.parse::<u64>().ok());
    let bytes = response.bytes().await?;
    if u64::try_from(bytes.len())? != to - from {
        bail!("short range answer at byte {from}");
    }
    Ok((bytes.into(), total))
}

struct Pacing {
    head: u64,
    chunk: u64,
    window: u64,
}

fn pacing(size: u64, duration: Duration) -> Pacing {
    let bytes_per_sec = match duration.as_secs() {
        0 => FALLBACK_BYTES_PER_SEC,
        secs => size / secs,
    };
    let chunk = |secs: u64| (bytes_per_sec * secs).clamp(MIN_CHUNK_BYTES, MAX_CHUNK_BYTES);
    Pacing {
        head: chunk(HEAD_SECS),
        chunk: chunk(CHUNK_SECS),
        window: bytes_per_sec * READ_AHEAD_SECS,
    }
}

struct Head {
    url: String,
    bytes: Vec<u8>,
    size: u64,
    duration: Duration,
    lmt: Option<String>,
}

// rustypipe answers in ~150 ms but its URLs stop serving past ~1 MB without a PO token, so it only supplies the first ranges.
async fn rustypipe_head(rp: &RustyPipe, http: &reqwest::Client, id: &str) -> Result<Head> {
    let player = rp.query().player(id).await?;
    let audio = player
        .audio_streams
        .iter()
        .filter(|candidate| {
            candidate.format == AudioFormat::M4a && candidate.codec == AudioCodec::Mp4a
        })
        .max_by_key(|candidate| (candidate.itag == AAC_ITAG, candidate.bitrate))
        .ok_or_else(|| eyre!("no AAC stream"))?;
    let bitrate = u64::from(audio.average_bitrate.max(audio.bitrate));
    let head_bytes = (bitrate * HEAD_SECS / BITS_PER_BYTE).clamp(MIN_CHUNK_BYTES, MAX_CHUNK_BYTES);
    let (bytes, total) = get_range(http, &audio.url, 0, head_bytes.min(audio.size.max(1))).await?;
    Ok(Head {
        url: audio.url.clone(),
        bytes,
        size: total.unwrap_or(audio.size),
        duration: Duration::from_secs(player.details.duration.into()),
        lmt: param(&audio.url, "lmt").map(str::to_owned),
    })
}

struct Download {
    http: reqwest::Client,
    shared: Arc<Shared>,
    rp_url: Option<String>,
    rp_cap: u64,
    lmt: Option<String>,
    resolving: Resolving,
    verified: bool,
}

impl Download {
    fn plan(&self) -> Plan {
        self.shared
            .lock()
            .plan(self.shared.size, self.shared.chunk, self.shared.window)
    }

    async fn yt_url(&mut self) -> Result<String> {
        let url = self.resolving.url().await?;
        if !self.verified {
            let same_file = num(&url, "clen") == Some(self.shared.size)
                && self
                    .lmt
                    .as_deref()
                    .is_none_or(|lmt| param(&url, "lmt") == Some(lmt));
            if !same_file {
                bail!("yt-dlp stream differs from the first chunk's source");
            }
            self.verified = true;
        }
        Ok(url)
    }

    async fn fetch(&mut self, from: u64, to: u64) -> Result<()> {
        if let Some(url) = self.rp_url.clone().filter(|_| to <= self.rp_cap) {
            if let Ok((bytes, _)) = get_range(&self.http, &url, from, to).await {
                self.shared.push(from, &bytes);
                return Ok(());
            }
            self.rp_url = None;
        }
        let url = self.yt_url().await?;
        let (bytes, _) = get_range(&self.http, &url, from, to).await?;
        self.shared.push(from, &bytes);
        Ok(())
    }

    async fn run(mut self) {
        self.shared.activate.notified().await;
        loop {
            match self.plan() {
                Plan::Stop => return,
                Plan::Idle => self.shared.wake.notified().await,
                Plan::Fetch { from, to } => {
                    if let Err(error) = self.fetch(from, to).await {
                        self.shared.fail(error.to_string());
                        return;
                    }
                }
            }
        }
    }
}

async fn ytdlp_head(
    resolving: &mut Resolving,
    http: &reqwest::Client,
) -> Result<(
    String,
    Vec<u8>,
    u64,
    Duration,
    Option<String>,
    Option<String>,
)> {
    let url = resolving.url().await?;
    let duration = param(&url, "dur")
        .and_then(|secs| secs.parse().ok())
        .and_then(|secs| Duration::try_from_secs_f64(secs).ok())
        .unwrap_or_default();
    let size = num(&url, "clen").ok_or_else(|| eyre!("stream does not report its length"))?;
    let (bytes, _) = get_range(http, &url, 0, pacing(size, duration).head.min(size)).await?;
    Ok((url, bytes, size, duration, None, None))
}

/// Starts as soon as the head exists: from rustypipe when it answers, otherwise from yt-dlp. Later ranges wait for `Stream::activate`.
pub async fn fetch(
    ytdlp: &Path,
    rp: Option<&RustyPipe>,
    http: &reqwest::Client,
    id: &str,
) -> Result<Staged> {
    let mut resolving = Resolving::spawn(ytdlp.to_path_buf(), id.to_owned());
    let (head, head_error) = match rp {
        Some(rp) => match rustypipe_head(rp, http, id).await {
            Ok(head) => (Some(head), None),
            Err(error) => (None, Some(error.to_string())),
        },
        None => (None, None),
    };
    let (url, bytes, size, duration, lmt, rp_url) = if let Some(head) = head {
        (
            head.url.clone(),
            head.bytes,
            head.size,
            head.duration,
            head.lmt,
            Some(head.url),
        )
    } else {
        ytdlp_head(&mut resolving, http).await?
    };
    let pace = pacing(size, duration);
    let index = sidx::parse(&bytes);
    let shared = Arc::new(Shared::new(size, pace.chunk, pace.window, &bytes));
    drop(tokio::spawn(
        Download {
            http: http.clone(),
            shared: Arc::clone(&shared),
            rp_url,
            rp_cap: MAX_CHUNK_BYTES,
            lmt,
            resolving,
            verified: false,
        }
        .run(),
    ));
    Ok(Staged {
        id: id.to_owned(),
        stream: Stream::new(shared, index),
        duration,
        expires_at: num(&url, "expire").unwrap_or(0),
        head_error,
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{pacing, param};

    #[test]
    fn reads_url_params() {
        let url = "https://x/videoplayback?expire=1234&dur=226.413&c=VISIONOS";
        assert_eq!(param(url, "expire"), Some("1234"));
        assert_eq!(param(url, "n"), None);
    }

    #[test]
    fn pacing_follows_the_bitrate() {
        let pace = pacing(3_200_000, Duration::from_secs(200));
        assert_eq!(pace.head, 160_000);
        assert_eq!(pace.window, 480_000);
    }
}
