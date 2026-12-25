//! Reads what `logcat -B` writes: each entry as Android keeps it.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use serde::{Serialize, Serializer};

use crate::time;

/// From the least to the most important.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum Level {
    V,
    D,
    I,
    W,
    E,
    F,
}

const LEVELS: [Level; 6] = [Level::V, Level::D, Level::I, Level::W, Level::E, Level::F];

/// What tells one entry from all others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mark {
    pub seconds: u32,
    nanos: u32,
    pid: i32,
    tid: u32,
    buffer: u32,
    content: u64,
}

impl Mark {
    pub fn micros(&self) -> i64 {
        i64::from(self.seconds) * 1_000_000 + i64::from(self.nanos / 1000)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Entry {
    #[serde(rename = "time", serialize_with = "time_text")]
    pub micros: i64,
    pub pid: i32,
    pub tid: u32,
    /// Android's number for the account that wrote it.
    pub uid: Option<u32>,
    /// The only app with that account.
    #[serde(serialize_with = "package_text")]
    pub package: Option<Arc<str>>,
    pub level: Level,
    pub tag: String,
    pub message: String,
    #[serde(skip)]
    pub mark: Mark,
}

fn time_text<S: Serializer>(micros: &i64, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&time::text(*micros))
}

fn package_text<S: Serializer>(name: &Option<Arc<str>>, serializer: S) -> Result<S::Ok, S::Error> {
    name.as_deref().serialize(serializer)
}

impl Entry {
    /// About how much memory it takes.
    pub fn size(&self) -> usize {
        size_of::<Self>() + self.tag.len() + self.message.len()
    }
}

/// These have numbers and not text: events, stats and security.
const BINARY_BUFFERS: [u32; 3] = [2, 5, 6];
/// Up to the buffer's number. Readers without rights are not told the account that follows.
const SHORTEST_HEADER: usize = 24;
const LONGEST_HEADER: usize = 256;
/// Android's limit is a little above 4,000.
const LONGEST_PAYLOAD: usize = 5 * 1024;

/// The place in the data is lost. There is no mark to find the next entry by, so whatever came
/// after it would be made up.
#[derive(Debug, PartialEq, Eq)]
pub struct Lost;

#[derive(Default)]
pub struct Parser {
    received: Vec<u8>,
    /// How much of it has been read.
    at: usize,
}

impl Parser {
    pub fn add(&mut self, bytes: &[u8]) {
        self.received.drain(..self.at);
        self.at = 0;
        self.received.extend(bytes);
    }

    /// Whether a part of an entry is left.
    pub fn has_rest(&self) -> bool {
        self.at < self.received.len()
    }

    /// The next entry with text that has arrived whole.
    pub fn next(&mut self) -> Result<Option<Entry>, Lost> {
        loop {
            let rest = &self.received[self.at..];
            let Some(sizes) = rest.first_chunk::<4>() else {
                return Ok(None);
            };
            let payload = usize::from(u16::from_le_bytes([sizes[0], sizes[1]]));
            let header = usize::from(u16::from_le_bytes([sizes[2], sizes[3]]));
            if !(SHORTEST_HEADER..=LONGEST_HEADER).contains(&header)
                || !(1..=LONGEST_PAYLOAD).contains(&payload)
            {
                return Err(Lost);
            }
            let Some(entry) = rest.get(..header + payload) else {
                return Ok(None);
            };
            self.at += entry.len();
            let (header, payload) = entry.split_at(header);
            if let Some(entry) = read(header, payload) {
                return Ok(Some(entry));
            }
        }
    }
}

fn read(header: &[u8], payload: &[u8]) -> Option<Entry> {
    let number = |at: usize| Some(u32::from_le_bytes(*header.get(at..)?.first_chunk()?));
    let (seconds, nanos) = (number(12)?, number(16)?);
    let (pid, tid, buffer) = (number(4)?.cast_signed(), number(8)?, number(20)?);
    if BINARY_BUFFERS.contains(&buffer) {
        return None;
    }
    let (priority, text) = payload.split_first()?;
    // Below 2 it has none.
    let level = LEVELS[usize::from(*priority).clamp(2, 7) - 2];
    let mut parts = text.split(|byte| *byte == 0);
    let tag = parts.next().unwrap_or_default();
    let message = parts.next().unwrap_or_default();
    let message = message.strip_suffix(b"\n").unwrap_or(message);
    let mut content = DefaultHasher::new();
    payload.hash(&mut content);
    let text = |bytes| String::from_utf8_lossy(bytes).into_owned();
    let mark = Mark {
        seconds,
        nanos,
        pid,
        tid,
        buffer,
        content: content.finish(),
    };
    Some(Entry {
        micros: mark.micros(),
        pid,
        tid,
        uid: number(24),
        package: None,
        level,
        tag: text(tag),
        message: text(message),
        mark,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An entry as Android 16 writes it.
    fn bytes(header: u16, buffer: u32, payload: &[u8]) -> Vec<u8> {
        let mut bytes = (payload.len() as u16).to_le_bytes().to_vec();
        bytes.extend(header.to_le_bytes());
        for number in [4711, 4730, 1_798_092_187, 45_123_999, buffer, 10_234, 0, 0] {
            bytes.extend(u32::to_le_bytes(number));
        }
        bytes.truncate(header.into());
        bytes.extend(payload);
        bytes
    }

    fn all(bytes: &[u8]) -> Vec<Entry> {
        let mut parser = Parser::default();
        parser.add(bytes);
        let entries = std::iter::from_fn(|| parser.next().unwrap()).collect();
        assert!(!parser.has_rest());
        entries
    }

    fn one(payload: &[u8]) -> Entry {
        let mut entries = all(&bytes(28, 0, payload));
        assert_eq!(entries.len(), 1);
        entries.remove(0)
    }

    #[test]
    fn reads_an_entry() {
        let entry = one(b"\x06Tag\0first\nsecond\n\0");
        assert_eq!(time::text(entry.micros), "2026-12-24T06:03:07.045123Z");
        assert_eq!((entry.pid, entry.tid), (4711, 4730));
        assert_eq!((entry.uid, entry.level), (Some(10_234), Level::E));
        assert_eq!((&*entry.tag, &*entry.message), ("Tag", "first\nsecond"));
    }

    #[test]
    fn reads_every_level_and_puts_fatal_on_top() {
        let level = |priority: u8| one(&[priority, b'T', 0, b'm', 0]).level;
        assert_eq!([2, 3, 4, 5, 6, 7].map(level), LEVELS);
        assert_eq!(
            [0, 1, 8, 255].map(level),
            [Level::V, Level::V, Level::F, Level::F]
        );
        assert!(LEVELS.is_sorted() && Level::F > Level::E);
    }

    #[test]
    fn keeps_unusual_text() {
        for (payload, tag, message) in [
            (&b"\x04a: b:\0m\0"[..], "a: b:", "m"),
            (b"\x04 \0m\0", " ", "m"),
            (b"\x04\0m\0", "", "m"),
            (b"\x04T\0\0", "T", ""),
            (b"\x04T\0\n\n\0", "T", "\n"),
            (b"\x04T\0m", "T", "m"),
            (b"\x04T", "T", ""),
            (b"\x04", "", ""),
            (b"\x04T\0m\0more\0", "T", "m"),
            (b"\x04T\0a\xffb\x1b[31m\0", "T", "a\u{fffd}b\u{1b}[31m"),
        ] {
            let entry = one(payload);
            assert_eq!((&*entry.tag, &*entry.message), (tag, message));
        }
        let long = [b"\x04T\0", &[b'x'; 4068][..], b"\0"].concat();
        assert_eq!(one(&long).message.len(), 4068);
    }

    #[test]
    fn reads_older_and_newer_headers() {
        let entries = all(&[
            bytes(24, 0, b"\x04T\0old\0"),
            bytes(28, 3, b"\x04T\0now\0"),
            bytes(32, 4, b"\x04T\0new\0"),
        ]
        .concat());
        let read: Vec<_> = entries.iter().map(|it| (it.uid, &*it.message)).collect();
        let uid = Some(10_234);
        assert_eq!(read, [(None, "old"), (uid, "now"), (uid, "new")]);
    }

    #[test]
    fn leaves_out_what_is_no_text() {
        let mut data = bytes(28, 0, b"\x04T\0one\0");
        for buffer in BINARY_BUFFERS {
            data.extend(bytes(28, buffer, &[1, 2, 3, 4]));
        }
        data.extend(bytes(28, 7, b"\x04T\0two\0"));
        let messages: Vec<_> = all(&data).into_iter().map(|it| it.message).collect();
        assert_eq!(messages, ["one", "two"]);
    }

    #[test]
    fn it_does_not_matter_how_the_data_arrives() {
        let data = [bytes(28, 0, b"\x04T\0one\0"), bytes(28, 0, b"\x04T\0two\0")].concat();
        let whole = all(&data);
        for cut in 0..data.len() {
            let mut parser = Parser::default();
            let mut entries = Vec::new();
            for part in [&data[..cut], &data[cut..]] {
                parser.add(part);
                while let Some(entry) = parser.next().unwrap() {
                    entries.push(entry);
                }
            }
            assert_eq!(entries, whole, "{cut}");
        }
        let mut parser = Parser::default();
        parser.add(&data[..data.len() - 1]);
        assert!(parser.next().unwrap().is_some() && parser.next().unwrap().is_none());
        assert!(parser.has_rest());
    }

    #[test]
    fn makes_nothing_up_once_the_place_is_lost() {
        for start in [
            [0, 0, 28, 0],
            [255, 255, 28, 0],
            [9, 0, 0, 0],
            [9, 0, 23, 0],
            [9, 0, 1, 1],
            *b"----",
            *b"logc",
        ] {
            let mut parser = Parser::default();
            parser.add(&start);
            assert_eq!(parser.next(), Err(Lost), "{start:?}");
        }
        // Whatever comes, it ends without a crash.
        let mut random = 1_u32;
        for _ in 0..2000 {
            let mut parser = Parser::default();
            let mut data = vec![20, 0, 28, 0];
            data.extend((0..100).map(|_| {
                random = random.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                (random >> 16) as u8
            }));
            parser.add(&data);
            while let Ok(Some(_)) = parser.next() {}
        }
    }

    #[test]
    fn tells_entries_of_the_same_time_apart() {
        let mark = |payload: &[u8]| one(payload).mark;
        assert_eq!(mark(b"\x04T\0one\0"), mark(b"\x04T\0one\0"));
        assert_ne!(mark(b"\x04T\0one\0"), mark(b"\x04T\0two\0"));
        assert_ne!(mark(b"\x04T\0one\0"), mark(b"\x05T\0one\0"));
    }
}
