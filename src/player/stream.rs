use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use color_eyre::Result;
use color_eyre::eyre::{bail, eyre};
use reqwest::header::{CONTENT_RANGE, RANGE};
use tokio::process::Command;
use tokio::sync::Notify;

const FIRST_CHUNK_BYTES: u64 = 256 * 1024;
const EXPIRY_MARGIN_SECS: u64 = 300;
const FORMAT: &str = "bestaudio[ext=m4a]/bestaudio[acodec^=mp4a]";

#[derive(Debug, Default)]
struct Buf {
    data: Vec<u8>,
    done: bool,
    error: Option<String>,
    cancelled: bool,
}

#[derive(Debug)]
struct Shared {
    buf: Mutex<Buf>,
    changed: Condvar,
    go: Notify,
    size: u64,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Buf> {
        self.buf.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn push(&self, bytes: &[u8]) -> bool {
        let mut buf = self.lock();
        if buf.cancelled {
            return false;
        }
        buf.data.extend_from_slice(bytes);
        drop(buf);
        self.changed.notify_all();
        true
    }

    fn len(&self) -> usize {
        self.lock().data.len()
    }

    fn finish(&self, outcome: Result<()>) {
        let mut buf = self.lock();
        match outcome {
            Ok(()) => buf.done = true,
            Err(error) => buf.error = Some(error.to_string()),
        }
        drop(buf);
        self.changed.notify_all();
    }
}

/// Owner of one track's growing in-memory download; dropping it cancels the download.
#[derive(Debug)]
pub struct Stream {
    shared: Arc<Shared>,
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.shared.lock().cancelled = true;
        self.shared.changed.notify_all();
        self.shared.go.notify_one();
    }
}

impl Stream {
    pub fn activate(&self) {
        self.shared.go.notify_one();
    }

    pub fn is_done(&self) -> bool {
        self.shared.lock().done
    }

    pub fn error(&self) -> Option<String> {
        self.shared.lock().error.clone()
    }

    pub fn size(&self) -> u64 {
        self.shared.size
    }

    pub fn reader(&self) -> Reader {
        Reader {
            shared: Arc::clone(&self.shared),
            pos: 0,
        }
    }
}

// Open-ended GETs are throttled to about realtime, but ranged ones run at full speed, so the tail is one ranged request.
async fn download_rest(http: reqwest::Client, url: String, shared: Arc<Shared>, next: u64) {
    shared.go.notified().await;
    let outcome = async {
        let mut response = http
            .get(&url)
            .header(RANGE, format!("bytes={next}-"))
            .send()
            .await?
            .error_for_status()?;
        while let Some(chunk) = response.chunk().await? {
            if !shared.push(&chunk) {
                return Ok(());
            }
        }
        if u64::try_from(shared.len())? != shared.size {
            bail!("stream ended early");
        }
        Ok(())
    }
    .await;
    shared.finish(outcome);
}

pub struct Staged {
    pub id: String,
    pub stream: Stream,
    pub duration: Duration,
    expires_at: u64,
}

impl std::fmt::Debug for Staged {
    fn fmt(&self, fm: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fm.debug_struct("Staged")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

fn param<'a>(url: &'a str, key: &str) -> Option<&'a str> {
    url.split(['?', '&'])
        .filter_map(|pair| pair.split_once('='))
        .find_map(|(name, value)| (name == key).then_some(value))
}

impl Staged {
    pub fn is_fresh(&self) -> bool {
        self.expires_at > now_secs() + EXPIRY_MARGIN_SECS
    }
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

/// Resolves `id` with yt-dlp and downloads the first chunk; the rest waits for `activate`.
pub async fn fetch(ytdlp: &Path, http: &reqwest::Client, id: &str) -> Result<Staged> {
    let url = resolve(ytdlp, id).await?;
    let response = http
        .get(&url)
        .header(RANGE, format!("bytes=0-{}", FIRST_CHUNK_BYTES - 1))
        .send()
        .await?
        .error_for_status()?;
    let size = response
        .headers()
        .get(CONTENT_RANGE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.rsplit('/').next())
        .and_then(|total| total.parse::<u64>().ok())
        .ok_or_else(|| eyre!("stream does not report its length"))?;
    let first = response.bytes().await?;
    let next = u64::try_from(first.len())?;
    let shared = Arc::new(Shared {
        buf: Mutex::new(Buf {
            data: first.into(),
            ..Buf::default()
        }),
        changed: Condvar::new(),
        go: Notify::new(),
        size,
    });
    drop(tokio::spawn(download_rest(
        http.clone(),
        url.clone(),
        Arc::clone(&shared),
        next,
    )));
    Ok(Staged {
        id: id.to_owned(),
        stream: Stream { shared },
        duration: param(&url, "dur")
            .and_then(|secs| secs.parse().ok())
            .and_then(|secs| Duration::try_from_secs_f64(secs).ok())
            .unwrap_or_default(),
        expires_at: param(&url, "expire")
            .and_then(|secs| secs.parse().ok())
            .unwrap_or(0),
    })
}

/// `Read + Seek` over a growing buffer; reads block until the bytes arrive, so only use it off the UI and tokio threads.
#[derive(Debug)]
pub struct Reader {
    shared: Arc<Shared>,
    pos: u64,
}

impl Read for Reader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let mut buf = self.shared.lock();
        loop {
            if buf.cancelled {
                return Err(io::Error::other("playback cancelled"));
            }
            let start = usize::try_from(self.pos).map_err(io::Error::other)?;
            let mut available = buf.data.get(start..).unwrap_or_default();
            let copied = available.read(out)?;
            if copied > 0 || out.is_empty() {
                self.pos += u64::try_from(copied).map_err(io::Error::other)?;
                return Ok(copied);
            }
            if buf.done {
                return Ok(0);
            }
            if let Some(error) = &buf.error {
                return Err(io::Error::other(error.clone()));
            }
            buf = self
                .shared
                .changed
                .wait(buf)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

impl Seek for Reader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let target = match to {
            SeekFrom::Start(pos) => Some(pos),
            SeekFrom::Current(delta) => self.pos.checked_add_signed(delta),
            SeekFrom::End(delta) => self.shared.size.checked_add_signed(delta),
        };
        self.pos = target.ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        Ok(self.pos)
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read as _, Seek as _, SeekFrom};
    use std::sync::{Arc, Condvar, Mutex};

    use tokio::sync::Notify;

    use super::{Buf, Reader, Shared, Stream, param};

    fn stream(size: u64) -> Stream {
        Stream {
            shared: Arc::new(Shared {
                buf: Mutex::new(Buf::default()),
                changed: Condvar::new(),
                go: Notify::new(),
                size,
            }),
        }
    }

    #[test]
    fn reader_blocks_until_bytes_arrive() {
        let stream = stream(6);
        let shared = Arc::clone(&stream.shared);
        let mut reader: Reader = stream.reader();
        let writer = std::thread::spawn(move || {
            assert!(shared.push(b"abc"));
            assert!(shared.push(b"def"));
            shared.finish(Ok(()));
        });
        let mut all = Vec::new();
        assert!(reader.read_to_end(&mut all).is_ok());
        assert!(writer.join().is_ok());
        assert_eq!(all, b"abcdef");
        assert_eq!(reader.seek(SeekFrom::End(-2)).unwrap_or_default(), 4);
        let mut tail = [0_u8; 2];
        assert!(reader.read_exact(&mut tail).is_ok());
        assert_eq!(&tail, b"ef");
    }

    #[test]
    fn reads_url_params() {
        let url = "https://x/videoplayback?expire=1234&dur=226.413&c=VISIONOS";
        assert_eq!(param(url, "expire"), Some("1234"));
        assert_eq!(param(url, "dur"), Some("226.413"));
        assert_eq!(param(url, "n"), None);
    }

    #[test]
    fn dropping_the_stream_unblocks_readers() {
        let stream = stream(10);
        let mut reader = stream.reader();
        drop(stream);
        assert!(reader.read(&mut [0_u8; 4]).is_err());
    }
}
