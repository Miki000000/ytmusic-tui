use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::Semaphore;

use super::stream::Staged;

const MAX_STAGED: usize = 4;
const MAX_RESOLVES: usize = 2;
const MAX_FAILED: usize = 64;

#[derive(Debug, Default)]
struct Inner {
    ready: Vec<Staged>,
    inflight: HashSet<String>,
    failed: HashSet<String>,
}

/// Prefetched tracks (resolved URL plus first chunk) waiting for `Player::load`.
#[derive(Debug)]
pub struct Staging {
    inner: Mutex<Inner>,
    permits: Arc<Semaphore>,
}

impl Staging {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            permits: Arc::new(Semaphore::new(MAX_RESOLVES)),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn take(&self, id: &str) -> Option<Staged> {
        let mut inner = self.lock();
        let at = inner.ready.iter().position(|staged| staged.id == id)?;
        Some(inner.ready.remove(at)).filter(Staged::is_fresh)
    }

    /// Returns the resolve permits when `id` still needs prefetching, so callers dedupe and cap concurrency.
    pub fn begin(&self, id: &str) -> Option<Arc<Semaphore>> {
        let mut inner = self.lock();
        let known = inner
            .ready
            .iter()
            .any(|staged| staged.id == id && staged.is_fresh())
            || inner.failed.contains(id);
        let started = !known && inner.inflight.insert(id.to_owned());
        drop(inner);
        started.then(|| Arc::clone(&self.permits))
    }

    pub fn finish(&self, id: &str, staged: Option<Staged>) {
        let mut inner = self.lock();
        inner.inflight.retain(|pending| pending != id);
        let Some(staged) = staged else {
            if inner.failed.len() >= MAX_FAILED {
                inner.failed.clear();
            }
            inner.failed.extend([id.to_owned()]);
            return;
        };
        inner.ready.retain(|old| old.id != staged.id);
        inner.ready.push(staged);
        if inner.ready.len() > MAX_STAGED {
            drop(inner.ready.remove(0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Staging;

    #[test]
    fn dedupes_inflight_and_remembers_failures() {
        let staging = Staging::new();
        assert!(staging.begin("a").is_some());
        assert!(staging.begin("a").is_none());
        staging.finish("a", None);
        assert!(staging.begin("a").is_none());
        assert!(staging.take("a").is_none());
        assert!(staging.begin("b").is_some());
    }
}
