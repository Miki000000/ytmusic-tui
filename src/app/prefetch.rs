use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use color_eyre::Result;
use color_eyre::eyre::eyre;
use tokio::process::Command;
use tokio::sync::Semaphore;

const MAX_RESOLVES: usize = 2;
const EXPIRY_MARGIN_SECS: u64 = 300;

#[derive(Debug)]
pub struct Streams {
    cache: HashMap<String, (String, u64)>,
    inflight: HashSet<String>,
    permits: Arc<Semaphore>,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn expiry(url: &str) -> u64 {
    url.split(['?', '&'])
        .find_map(|p| p.strip_prefix("expire="))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

pub async fn resolve(id: &str, permits: &Semaphore) -> Result<String> {
    let _permit = permits.acquire().await?;
    let output = Command::new("yt-dlp")
        .args(["-f", "bestaudio", "-g", "--no-warnings", "--no-playlist"])
        .arg(format!("https://music.youtube.com/watch?v={id}"))
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output()
        .await?;
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .next()
        .filter(|l| l.starts_with("http"))
        .map(str::to_owned)
        .ok_or_else(|| eyre!("yt-dlp returned no stream"))
}

impl Streams {
    pub fn new() -> Self {
        Self {
            cache: HashMap::new(),
            inflight: HashSet::new(),
            permits: Arc::new(Semaphore::new(MAX_RESOLVES)),
        }
    }

    pub fn get(&mut self, id: &str) -> Option<String> {
        let (url, expires) = self.cache.get(id)?;
        if *expires > now_secs() + EXPIRY_MARGIN_SECS {
            return Some(url.clone());
        }
        self.cache.remove(id);
        None
    }

    pub fn forget(&mut self, id: &str) {
        self.cache.remove(id);
    }

    /// Returns the semaphore to resolve with, or `None` when `id` is cached or already in flight.
    pub fn begin(&mut self, id: &str) -> Option<Arc<Semaphore>> {
        if self.get(id).is_some() || !self.inflight.insert(id.to_owned()) {
            return None;
        }
        Some(Arc::clone(&self.permits))
    }

    pub fn finish(&mut self, id: String, url: Option<String>) {
        self.inflight.remove(&id);
        if let Some(url) = url {
            let expires = expiry(&url);
            self.cache.insert(id, (url, expires));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::expiry;

    #[test]
    fn reads_expire_param() {
        assert_eq!(expiry("https://x/videoplayback?a=1&expire=1234&b=2"), 1234);
        assert_eq!(expiry("https://x/videoplayback"), 0);
    }
}
