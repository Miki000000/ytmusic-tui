use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use image::DynamicImage;

pub const MAX_FETCHES: usize = 4;
pub const IDLE_TTL: Duration = Duration::from_secs(15);

#[derive(Debug)]
struct Entry {
    image: Option<DynamicImage>,
    touched: Instant,
}

#[derive(Debug, Default)]
pub struct Covers {
    entries: HashMap<String, Entry>,
    inflight: HashSet<String>,
}

impl Covers {
    pub fn image(&self, key: &str) -> Option<&DynamicImage> {
        self.entries.get(key)?.image.as_ref()
    }

    /// Keeps a cached entry alive; returns whether the key is cached or already being fetched.
    pub fn touch(&mut self, key: &str, now: Instant) -> bool {
        match self.entries.get_mut(key) {
            Some(entry) => {
                entry.touched = now;
                true
            }
            None => self.inflight.contains(key),
        }
    }

    pub fn can_start(&self) -> bool {
        self.inflight.len() < MAX_FETCHES
    }

    pub fn begin(&mut self, key: &str) {
        self.inflight.extend([key.to_owned()]);
    }

    /// A failed fetch is stored without an image so it is retried only after the idle expiry.
    pub fn finish(&mut self, key: String, image: Option<DynamicImage>, now: Instant) {
        self.inflight.retain(|pending| *pending != key);
        drop(self.entries.insert(
            key,
            Entry {
                image,
                touched: now,
            },
        ));
    }

    pub fn evict(&mut self, now: Instant) {
        self.entries
            .retain(|_, entry| now.duration_since(entry.touched) < IDLE_TTL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel() -> DynamicImage {
        DynamicImage::new_rgb8(1, 1)
    }

    #[test]
    fn entry_survives_while_touched_and_expires_after_idle() {
        let start = Instant::now();
        let mut covers = Covers::default();
        covers.begin("a");
        assert!(covers.touch("a", start), "in-flight counts as known");
        covers.finish("a".to_owned(), Some(pixel()), start);
        let later = start + IDLE_TTL / 2;
        assert!(covers.touch("a", later), "cached within the ttl");
        covers.evict(later + IDLE_TTL / 2);
        assert!(covers.image("a").is_some(), "touch restarted the ttl");
        covers.evict(later + IDLE_TTL * 2);
        assert!(covers.image("a").is_none(), "idle entry evicted");
        assert!(
            !covers.touch("a", later),
            "evicted key must be fetched again"
        );
    }

    #[test]
    fn concurrent_fetches_are_capped_and_deduped() {
        let mut covers = Covers::default();
        for slot in 0..MAX_FETCHES {
            assert!(covers.can_start(), "slot {slot} free");
            covers.begin(&slot.to_string());
        }
        assert!(!covers.can_start(), "cap reached");
        assert!(
            covers.touch("0", Instant::now()),
            "duplicate request is deduped"
        );
    }
}
