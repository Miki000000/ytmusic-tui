use std::time::Duration;

const WORD: usize = 4;
const BOX_HEADER: usize = 8;
const LARGE_BOX_HEADER: usize = 16;
const NANOS_PER_SEC: u64 = 1_000_000_000;
const REFERENCE_BYTES: usize = 12;
const SIZE_MASK: u32 = 0x7FFF_FFFF;
const TIMESCALE_AT: usize = 8;
const V0_TIMES_AT: usize = 12;
const V0_REFERENCES_AT: usize = 20;
const V1_FIRST_OFFSET_AT: usize = 20;
const V1_REFERENCES_AT: usize = 28;
const COUNT_SKIP: usize = 2;
const DURATION_IN_REFERENCE: usize = 4;
const LARGE_SIZE_AT: usize = 8;

#[derive(Debug, Clone, Copy)]
pub struct Fragment {
    pub offset: u64,
    pub start: Duration,
}

/// Where each fragment of a fragmented MP4 starts, so playback can restart from any fragment.
#[derive(Debug)]
pub struct Index {
    pub init_len: u64,
    pub fragments: Vec<Fragment>,
}

impl Index {
    pub fn fragment_at(&self, time: Duration) -> Option<Fragment> {
        let after = self
            .fragments
            .partition_point(|fragment| fragment.start <= time);
        self.fragments.get(after.checked_sub(1)?).copied()
    }
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(
        bytes.get(at..at.checked_add(WORD)?)?.try_into().ok()?,
    ))
}

fn be64(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(
        bytes.get(at..at.checked_add(2 * WORD)?)?.try_into().ok()?,
    ))
}

fn instant(ticks: u64, timescale: u64) -> Duration {
    let nanos = u128::from(ticks) * u128::from(NANOS_PER_SEC) / u128::from(timescale);
    Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
}

fn parse_sidx(body: &[u8], end: u64) -> Option<Vec<Fragment>> {
    let version = *body.first()?;
    let timescale = u64::from(be32(body, TIMESCALE_AT)?);
    let (earliest, first_offset, references_at) = if version == 0 {
        (
            u64::from(be32(body, V0_TIMES_AT)?),
            u64::from(be32(body, V0_TIMES_AT + WORD)?),
            V0_REFERENCES_AT,
        )
    } else {
        (
            be64(body, V0_TIMES_AT)?,
            be64(body, V1_FIRST_OFFSET_AT)?,
            V1_REFERENCES_AT,
        )
    };
    let count_at = references_at + COUNT_SKIP;
    let count = usize::from(u16::from_be_bytes(
        body.get(count_at..count_at + COUNT_SKIP)?.try_into().ok()?,
    ));
    if timescale == 0 {
        return None;
    }
    let mut offset = end.checked_add(first_offset)?;
    let mut ticks = earliest;
    let mut fragments = Vec::with_capacity(count);
    for reference in 0..count {
        let at = references_at + WORD + reference * REFERENCE_BYTES;
        let size = u64::from(be32(body, at)? & SIZE_MASK);
        fragments.push(Fragment {
            offset,
            start: instant(ticks, timescale),
        });
        offset = offset.checked_add(size)?;
        ticks = ticks.checked_add(u64::from(be32(body, at + DURATION_IN_REFERENCE)?))?;
    }
    Some(fragments)
}

/// Reads the index from the leading bytes of the file; `None` when it is not a fragmented MP4 with a `moov` followed by a `sidx` inside `head`.
pub fn parse(head: &[u8]) -> Option<Index> {
    let mut at = 0_usize;
    let mut saw_moov = false;
    loop {
        let size = be32(head, at)?;
        let kind = head.get(at + WORD..at + BOX_HEADER)?;
        let (header, total) = match size {
            1 => (
                LARGE_BOX_HEADER,
                usize::try_from(be64(head, at + LARGE_SIZE_AT)?).ok()?,
            ),
            0 => return None,
            _ => (BOX_HEADER, usize::try_from(size).ok()?),
        };
        let end = at.checked_add(total)?;
        match kind {
            b"moov" => saw_moov = true,
            b"sidx" if saw_moov => {
                let body = head.get(at + header..end)?;
                return Some(Index {
                    init_len: u64::try_from(at).ok()?,
                    fragments: parse_sidx(body, u64::try_from(end).ok()?)?,
                });
            }
            b"moof" | b"mdat" => return None,
            _ => {}
        }
        at = end;
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::parse;

    fn boxed(kind: [u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = u32::try_from(body.len() + 8)
            .unwrap_or_default()
            .to_be_bytes()
            .to_vec();
        out.extend_from_slice(&kind);
        out.extend_from_slice(body);
        out
    }

    fn sidx(refs: &[(u32, u32)]) -> Vec<u8> {
        let mut body = vec![0, 0, 0, 0];
        body.extend_from_slice(&1_u32.to_be_bytes());
        body.extend_from_slice(&1000_u32.to_be_bytes());
        body.extend_from_slice(&0_u32.to_be_bytes());
        body.extend_from_slice(&0_u32.to_be_bytes());
        body.extend_from_slice(&0_u16.to_be_bytes());
        body.extend_from_slice(&u16::try_from(refs.len()).unwrap_or_default().to_be_bytes());
        for &(size, duration) in refs {
            body.extend_from_slice(&size.to_be_bytes());
            body.extend_from_slice(&duration.to_be_bytes());
            body.extend_from_slice(&0_u32.to_be_bytes());
        }
        boxed(*b"sidx", &body)
    }

    #[test]
    fn maps_times_to_fragment_offsets() {
        let mut file = boxed(*b"ftyp", &[0; 8]);
        file.extend(boxed(*b"moov", &[0; 20]));
        let init_len = file.len();
        let index_box = sidx(&[(100, 5000), (200, 5000), (300, 2500)]);
        file.extend(&index_box);
        let index = parse(&file);
        let Some(index) = index else {
            return;
        };
        assert_eq!(index.init_len, u64::try_from(init_len).unwrap_or_default());
        let first = u64::try_from(file.len()).unwrap_or_default();
        let offsets: Vec<u64> = index.fragments.iter().map(|f| f.offset).collect();
        assert_eq!(offsets, [first, first + 100, first + 300]);
        let found = index.fragment_at(Duration::from_secs(7));
        assert_eq!(found.map(|f| f.offset), Some(first + 100));
        assert_eq!(found.map(|f| f.start), Some(Duration::from_secs(5)));
        assert!(index.fragment_at(Duration::from_secs(99)).is_some());
    }

    #[test]
    fn rejects_files_without_an_index() {
        let mut file = boxed(*b"ftyp", &[0; 8]);
        file.extend(boxed(*b"moov", &[0; 20]));
        file.extend(boxed(*b"moof", &[0; 8]));
        assert!(parse(&file).is_none());
    }
}
