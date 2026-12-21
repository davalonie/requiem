//! The light copy of an MP4/M4A song: the same audio, without the cover embedded in its header
//! (0.X `services/mp4_light.py`). Measured 18-11-2026: every song of the library carried its cover
//! in the header (median 456 KB), and a player makes no sound before the whole header; without it a
//! song needs a median 133 KB instead of 588 KB to start.
//!
//! Nothing on disk changes. The header (everything up to the end of `moov`) is rebuilt in memory
//! without the `covr` items; the audio after it comes from the original, shifted by the bytes
//! removed, and the chunk offsets (`stco`, `co64`) are shifted to match. Anything unexpected is
//! [`NotLightened`], and the light copy of that song is the original.

use axum::body::Bytes;
use indexmap::IndexMap;
use std::sync::Mutex;

/// Boxes whose children are searched: the way to the iTunes items and to the offset tables.
const CONTAINERS: [&[u8; 4]; 8] = [
    b"moov", b"trak", b"mdia", b"minf", b"stbl", b"udta", b"meta", b"ilst",
];
const MAX_HEADER: usize = 4 * 1024 * 1024;

#[derive(Debug, PartialEq)]
pub(crate) struct NotLightened(pub &'static str);

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Light {
    /// Bytes `[0, header.len())` of the light file.
    pub header: Bytes,
    /// The light file goes on with the original from here.
    pub original_header_end: u64,
}

impl Light {
    pub(crate) fn cut(&self) -> u64 {
        self.original_header_end - self.header.len() as u64
    }
    pub(crate) fn size(&self, original: u64) -> u64 {
        original - self.cut()
    }
}

struct MpBox {
    kind: [u8; 4],
    /// The original used a 64-bit size.
    large: bool,
    /// Version and flags of a full `meta` box, kept as they were.
    prefix: Vec<u8>,
    payload: Vec<u8>,
    children: Option<Vec<MpBox>>,
}

fn be32(data: &[u8], at: usize) -> u64 {
    u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as u64
}
fn be64(data: &[u8], at: usize) -> u64 {
    u64::from_be_bytes(data[at..at + 8].try_into().unwrap())
}

fn shift(payload: &[u8], width: usize, cut: u64) -> Result<Vec<u8>, NotLightened> {
    if payload.len() < 8 {
        return Err(NotLightened("short offset table"));
    }
    let count = be32(payload, 4) as usize;
    if payload.len() != 8 + count * width {
        return Err(NotLightened("offset table size"));
    }
    let mut out = payload[..8].to_vec();
    for i in 0..count {
        let at = 8 + i * width;
        if width == 4 {
            let value = be32(payload, at)
                .checked_sub(cut)
                .ok_or(NotLightened("chunk offsets inside the header"))?;
            out.extend_from_slice(&(value as u32).to_be_bytes());
        } else {
            let value = be64(payload, at)
                .checked_sub(cut)
                .ok_or(NotLightened("chunk offsets inside the header"))?;
            out.extend_from_slice(&value.to_be_bytes());
        }
    }
    Ok(out)
}

impl MpBox {
    fn encode(&self, cut: u64, out: &mut Vec<u8>) -> Result<(), NotLightened> {
        let body = if let Some(children) = &self.children {
            let mut body = self.prefix.clone();
            for child in children {
                child.encode(cut, &mut body)?;
            }
            body
        } else if &self.kind == b"stco" {
            shift(&self.payload, 4, cut)?
        } else if &self.kind == b"co64" {
            shift(&self.payload, 8, cut)?
        } else {
            self.payload.clone()
        };
        if self.large || body.len() + 8 > u32::MAX as usize {
            out.extend_from_slice(&1u32.to_be_bytes());
            out.extend_from_slice(&self.kind);
            out.extend_from_slice(&(body.len() as u64 + 16).to_be_bytes());
        } else {
            out.extend_from_slice(&(body.len() as u32 + 8).to_be_bytes());
            out.extend_from_slice(&self.kind);
        }
        out.extend_from_slice(&body);
        Ok(())
    }
}

fn parse(data: &[u8], start: usize, end: usize) -> Result<Vec<MpBox>, NotLightened> {
    let mut boxes = Vec::new();
    let mut pos = start;
    while pos < end {
        if pos + 8 > end {
            return Err(NotLightened("truncated box"));
        }
        let mut size = be32(data, pos);
        let kind: [u8; 4] = data[pos + 4..pos + 8].try_into().unwrap();
        let (mut head, mut large) = (8u64, false);
        if size == 1 {
            if pos + 16 > end {
                return Err(NotLightened("truncated box"));
            }
            (size, head, large) = (be64(data, pos + 8), 16, true);
        } else if size == 0 {
            size = (end - pos) as u64;
        }
        if size < head || pos as u64 + size > end as u64 {
            return Err(NotLightened("box size"));
        }
        let (mut body_start, body_end) = (pos + head as usize, pos + size as usize);
        if &kind == b"mvex" || &kind == b"moof" {
            return Err(NotLightened("fragmented"));
        }
        if CONTAINERS.contains(&&kind) {
            let mut prefix = Vec::new();
            // `meta` is a full box in MP4 files (4 bytes of version and flags before its children)
            // but a plain container in QuickTime ones: the first child's type tells them apart.
            if &kind == b"meta" && data.get(body_start + 4..body_start + 8) != Some(b"hdlr") {
                prefix = data
                    .get(body_start..body_start + 4)
                    .ok_or(NotLightened("truncated box"))?
                    .to_vec();
                body_start += 4;
            }
            boxes.push(MpBox {
                kind,
                large,
                prefix,
                payload: Vec::new(),
                children: Some(parse(data, body_start, body_end)?),
            });
        } else {
            boxes.push(MpBox {
                kind,
                large,
                prefix: Vec::new(),
                payload: data[body_start..body_end].to_vec(),
                children: None,
            });
        }
        pos = body_end;
    }
    Ok(boxes)
}

fn drop_covers(boxes: &mut Vec<MpBox>, inside_ilst: bool) -> usize {
    let before = boxes.len();
    if inside_ilst {
        boxes.retain(|b| &b.kind != b"covr");
    }
    let mut dropped = before - boxes.len();
    for b in boxes.iter_mut() {
        let ilst = &b.kind == b"ilst";
        if let Some(children) = b.children.as_mut() {
            dropped += drop_covers(children, ilst);
        }
    }
    dropped
}

fn min_offset(boxes: &[MpBox]) -> Option<u64> {
    let mut lowest: Option<u64> = None;
    for b in boxes {
        let child = if let Some(children) = &b.children {
            min_offset(children)
        } else if (&b.kind == b"stco" || &b.kind == b"co64") && b.payload.len() > 8 {
            let width = if &b.kind == b"stco" { 4 } else { 8 };
            let count = be32(&b.payload, 4) as usize;
            (0..count)
                .map(|i| 8 + i * width)
                .take_while(|at| at + width <= b.payload.len())
                .map(|at| {
                    if width == 4 {
                        be32(&b.payload, at)
                    } else {
                        be64(&b.payload, at)
                    }
                })
                .min()
        } else {
            None
        };
        if let Some(c) = child {
            lowest = Some(lowest.map_or(c, |l| l.min(c)));
        }
    }
    lowest
}

/// `head`: the original from byte 0 to the end of its `moov` box.
pub(crate) fn lighten(head: &[u8]) -> Result<Light, NotLightened> {
    if head.len() > MAX_HEADER {
        return Err(NotLightened("header too large"));
    }
    let (mut pos, mut moov) = (0usize, None);
    while pos + 8 <= head.len() {
        let mut size = be32(head, pos);
        let kind = &head[pos + 4..pos + 8];
        if size == 1 {
            if pos + 16 > head.len() {
                return Err(NotLightened("truncated box"));
            }
            size = be64(head, pos + 8);
        }
        if size < 8 {
            return Err(NotLightened("box size"));
        }
        if kind == b"mdat" {
            return Err(NotLightened("audio before header"));
        }
        let end = pos
            .checked_add(usize::try_from(size).map_err(|_| NotLightened("box size"))?)
            .ok_or(NotLightened("box size"))?;
        if kind == b"moov" {
            moov = Some((pos, end));
        }
        pos = end;
    }
    let (start, end) = moov
        .filter(|(_, end)| *end == head.len())
        .ok_or(NotLightened("header does not end with moov"))?;
    let mut tree = parse(head, start, end)?;
    if drop_covers(&mut tree, false) == 0 {
        return Err(NotLightened("no embedded cover"));
    }
    let mut rebuilt = Vec::new();
    for b in &tree {
        b.encode(0, &mut rebuilt)?;
    }
    let cut = ((end - start) - rebuilt.len()) as u64;
    if min_offset(&tree).is_some_and(|lowest| lowest < end as u64) {
        return Err(NotLightened("chunk offsets inside the header"));
    }
    let mut light = head[..start].to_vec();
    for b in &tree {
        b.encode(cut, &mut light)?;
    }
    Ok(Light {
        header: light.into(),
        original_header_end: end as u64,
    })
}

/// Rebuilt headers by (song, original size), least recently used out first past 48 MiB. A song
/// with no light copy is kept too (as 64 bytes), so it is not looked at again.
pub(crate) struct LightCache {
    max_bytes: usize,
    /// The headers, and the bytes they weigh together.
    items: Mutex<(Headers, usize)>,
}

type Headers = IndexMap<(String, u64), Option<Light>>;

fn weight(light: &Option<Light>) -> usize {
    light.as_ref().map_or(64, |l| l.header.len())
}

impl LightCache {
    pub(crate) fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            items: Mutex::new((IndexMap::new(), 0)),
        }
    }
    /// `None`: never looked at. `Some(None)`: the light copy is the original.
    pub(crate) fn get(&self, key: &(String, u64)) -> Option<Option<Light>> {
        let mut guard = self.items.lock().unwrap();
        let index = guard.0.get_index_of(key)?;
        let last = guard.0.len() - 1;
        guard.0.move_index(index, last);
        Some(guard.0[last].clone())
    }
    pub(crate) fn put(&self, key: (String, u64), light: Option<Light>) {
        let mut guard = self.items.lock().unwrap();
        let (items, bytes) = &mut *guard;
        *bytes += weight(&light);
        if let Some(old) = items.shift_remove(&key) {
            *bytes -= weight(&old);
        }
        items.insert(key, light);
        while *bytes > self.max_bytes {
            let Some((_, old)) = items.shift_remove_index(0) else {
                break;
            };
            *bytes -= weight(&old);
        }
    }
}
