use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::Notify;

use super::sidx::{Fragment, Index};

const EXPIRY_MARGIN_SECS: u64 = 300;

#[derive(Debug)]
struct Extent {
    start: u64,
    data: Vec<u8>,
}

impl Extent {
    fn end(&self) -> u64 {
        self.start + u64::try_from(self.data.len()).unwrap_or(u64::MAX)
    }
}

/// Downloaded byte ranges of one track, kept sorted and merged.
#[derive(Debug, Default)]
pub struct Buf {
    extents: Vec<Extent>,
    pub error: Option<String>,
    pub cancelled: bool,
    pub playhead: u64,
    pub want: Option<u64>,
    generation: u64,
    last_wake: u64,
}

impl Buf {
    pub fn slice_at(&self, at: u64) -> Option<&[u8]> {
        let index = self.extents.partition_point(|extent| extent.start <= at);
        let extent = self.extents.get(index.checked_sub(1)?)?;
        let skip = usize::try_from(at - extent.start).ok()?;
        extent.data.get(skip..).filter(|rest| !rest.is_empty())
    }

    pub fn end_of(&self, at: u64) -> u64 {
        self.slice_at(at).map_or(at, |rest| {
            at + u64::try_from(rest.len()).unwrap_or_default()
        })
    }

    pub fn insert(&mut self, start: u64, bytes: &[u8]) {
        let end = start + u64::try_from(bytes.len()).unwrap_or_default();
        let after = self.extents.partition_point(|extent| extent.start <= start);
        let index = match after.checked_sub(1) {
            Some(prev) if self.extents.get(prev).is_some_and(|e| e.end() >= start) => prev,
            _ => {
                self.extents.insert(
                    after,
                    Extent {
                        start,
                        data: Vec::new(),
                    },
                );
                after
            }
        };
        if let Some(extent) = self.extents.get_mut(index) {
            let have = extent.end();
            let skip = usize::try_from(have.saturating_sub(start)).unwrap_or_default();
            if end > have
                && let Some(fresh) = bytes.get(skip..)
            {
                extent.data.extend_from_slice(fresh);
            }
        }
        while let Some(next) = self.extents.get(index + 1) {
            if self
                .extents
                .get(index)
                .is_none_or(|extent| next.start > extent.end())
            {
                break;
            }
            let absorbed = self.extents.remove(index + 1);
            if let Some(extent) = self.extents.get_mut(index) {
                let skip = usize::try_from(extent.end() - absorbed.start).unwrap_or_default();
                if let Some(fresh) = absorbed.data.get(skip..) {
                    extent.data.extend_from_slice(fresh);
                }
            }
        }
    }
}

pub enum Plan {
    Stop,
    Idle,
    Fetch { from: u64, to: u64 },
}

impl Buf {
    /// What the downloader should do next: serve a blocked reader first, then keep `window` bytes ahead of the playhead.
    pub fn plan(&mut self, size: u64, chunk: u64, window: u64) -> Plan {
        if self.cancelled || self.error.is_some() {
            return Plan::Stop;
        }
        if let Some(wanted) = self.want.take()
            && self.slice_at(wanted).is_none()
        {
            return Plan::Fetch {
                from: wanted,
                to: (wanted + chunk).min(size),
            };
        }
        let from = self.end_of(self.playhead);
        if from >= (self.playhead + window).min(size) {
            return Plan::Idle;
        }
        Plan::Fetch {
            from,
            to: (from + chunk).min(size),
        }
    }
}

#[derive(Debug)]
pub struct Shared {
    buf: Mutex<Buf>,
    changed: Condvar,
    pub activate: Notify,
    pub wake: Notify,
    pub size: u64,
    pub chunk: u64,
    pub window: u64,
}

impl Shared {
    pub fn new(size: u64, chunk: u64, window: u64, head: &[u8]) -> Self {
        let mut buf = Buf::default();
        buf.insert(0, head);
        Self {
            buf: Mutex::new(buf),
            changed: Condvar::new(),
            activate: Notify::new(),
            wake: Notify::new(),
            size,
            chunk,
            window,
        }
    }

    pub fn lock(&self) -> MutexGuard<'_, Buf> {
        self.buf.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn push(&self, start: u64, bytes: &[u8]) {
        self.lock().insert(start, bytes);
        self.changed.notify_all();
    }

    pub fn fail(&self, reason: String) {
        self.lock().error = Some(reason);
        self.changed.notify_all();
    }
}

/// Owner of one track's downloaded ranges; dropping it cancels the download.
#[derive(Debug)]
pub struct Stream {
    shared: Arc<Shared>,
    index: Option<Index>,
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.shared.lock().cancelled = true;
        self.shared.changed.notify_all();
        self.shared.activate.notify_one();
        self.shared.wake.notify_one();
    }
}

impl Stream {
    pub const fn new(shared: Arc<Shared>, index: Option<Index>) -> Self {
        Self { shared, index }
    }

    pub fn activate(&self) {
        self.shared.activate.notify_one();
    }

    pub fn error(&self) -> Option<String> {
        self.shared.lock().error.clone()
    }

    pub fn fragment_at(&self, time: Duration) -> Option<Fragment> {
        self.index.as_ref()?.fragment_at(time)
    }

    pub fn is_buffered(&self, offset: u64) -> bool {
        self.shared.lock().slice_at(offset).is_some()
    }

    fn reader(&self, init_len: u64, from: u64) -> Reader {
        let mut buf = self.shared.lock();
        buf.generation += 1;
        buf.playhead = from;
        buf.want = None;
        Reader {
            shared: Arc::clone(&self.shared),
            generation: buf.generation,
            pos: 0,
            init_len,
            real_base: from,
            len: if init_len == u64::MAX {
                self.shared.size
            } else {
                init_len + self.shared.size.saturating_sub(from)
            },
        }
    }

    pub fn reader_from_start(&self) -> Reader {
        self.reader(u64::MAX, 0)
    }

    /// Reads the init segment, then continues at `fragment`, so a decoder can start mid-track.
    pub fn reader_from(&self, fragment: Fragment) -> Option<Reader> {
        let init_len = self.index.as_ref()?.init_len;
        Some(self.reader(init_len, fragment.offset))
    }
}

/// `Read + Seek` over the downloaded ranges; reads block until the bytes arrive, so only use it off the UI and tokio threads.
#[derive(Debug)]
pub struct Reader {
    shared: Arc<Shared>,
    generation: u64,
    pos: u64,
    init_len: u64,
    real_base: u64,
    len: u64,
}

impl Reader {
    pub const fn len(&self) -> u64 {
        self.len
    }

    const fn real(&self, pos: u64) -> u64 {
        if pos < self.init_len {
            pos
        } else {
            pos - self.init_len + self.real_base
        }
    }
}

impl Read for Reader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.len || out.is_empty() {
            return Ok(0);
        }
        let real = self.real(self.pos);
        let to_boundary = self.init_len.saturating_sub(self.pos);
        let limit = usize::try_from(to_boundary)
            .ok()
            .filter(|room| *room > 0)
            .map_or(out.len(), |room| room.min(out.len()));
        let out = out.get_mut(..limit).unwrap_or_default();
        let mut buf = self.shared.lock();
        loop {
            if buf.cancelled {
                return Err(io::Error::other("playback cancelled"));
            }
            if let Some(mut available) = buf.slice_at(real) {
                let copied = available.read(out)?;
                let copied_len = u64::try_from(copied).map_err(io::Error::other)?;
                self.pos += copied_len;
                if self.generation == buf.generation {
                    buf.playhead = real + copied_len;
                    if buf.playhead >= buf.last_wake + self.shared.chunk / 2 {
                        buf.last_wake = buf.playhead;
                        self.shared.wake.notify_one();
                    }
                }
                return Ok(copied);
            }
            if let Some(error) = &buf.error {
                return Err(io::Error::other(error.clone()));
            }
            if self.generation == buf.generation {
                buf.want = Some(real);
                self.shared.wake.notify_one();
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
            SeekFrom::End(delta) => self.len.checked_add_signed(delta),
        };
        self.pos = target.ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        Ok(self.pos)
    }
}

pub struct Staged {
    pub id: String,
    pub stream: Stream,
    pub duration: Duration,
    pub expires_at: u64,
    pub head_error: Option<String>,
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

impl Staged {
    pub fn is_fresh(&self) -> bool {
        self.expires_at > now_secs() + EXPIRY_MARGIN_SECS
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read as _, Seek as _, SeekFrom};
    use std::sync::Arc;

    use super::{Shared, Stream};

    fn stream(size: u64, head: &[u8]) -> Stream {
        Stream::new(Arc::new(Shared::new(size, 4, 8, head)), None)
    }

    #[test]
    fn ranges_merge_and_answer_reads() {
        let stream = stream(10, b"abc");
        stream.shared.push(6, b"ghi");
        stream.shared.push(3, b"def");
        let buf = stream.shared.lock();
        assert_eq!(buf.slice_at(0), Some(b"abcdefghi".as_slice()));
        assert_eq!(buf.end_of(2), 9);
        assert_eq!(buf.end_of(9), 9);
    }

    #[test]
    fn reader_blocks_until_bytes_arrive_and_asks_for_them() {
        let stream = stream(6, b"abc");
        let shared = Arc::clone(&stream.shared);
        let mut reader = stream.reader_from_start();
        let writer = std::thread::spawn(move || {
            while shared.lock().want.is_none() {
                std::thread::yield_now();
            }
            shared.push(3, b"def");
        });
        let mut all = Vec::new();
        assert_eq!(reader.read_to_end(&mut all).expect("all bytes arrive"), 6);
        writer.join().expect("writer finishes");
        assert_eq!(all, b"abcdef");
        assert_eq!(reader.seek(SeekFrom::End(-2)).unwrap_or_default(), 4);
    }

    #[test]
    fn dropping_the_stream_unblocks_readers() {
        let stream = stream(10, b"ab");
        let mut reader = stream.reader_from_start();
        assert_eq!(reader.read(&mut [0_u8; 2]).expect("head is buffered"), 2);
        drop(stream);
        let error = reader.read(&mut [0_u8; 4]).expect_err("cancelled");
        assert_eq!(error.to_string(), "playback cancelled");
    }
}
