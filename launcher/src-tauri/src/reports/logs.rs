//! Reading logs, which can have many gigabytes and may still be written: their beginning, their end, or a clean copy.
//! Sizes that `jaxe.ps1` counts in characters are UTF-16 units here too.

use std::fs::File;
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use super::pattern;
use super::private::{Shield, secrets};
use super::timeline::Timeline;

/// Room for one whole environment assignment before a cut: Windows allows no longer one.
const ASSIGNMENT: usize = 65536;
pub const LEFT_OUT: &str = "[... earlier text left out ...]\r\n";
const BREAKS: [char; 2] = ['\r', '\n'];

/// As `StreamReader` tells it: from the byte-order mark, otherwise UTF-8.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Encoding {
    Utf8,
    Utf16 { big: bool },
    Utf32 { big: bool },
}

impl Encoding {
    /// Also the length of the mark.
    fn of(start: &[u8]) -> (Self, usize) {
        match start {
            [0xff, 0xfe, 0, 0, ..] => (Self::Utf32 { big: false }, 4),
            [0, 0, 0xfe, 0xff, ..] => (Self::Utf32 { big: true }, 4),
            [0xff, 0xfe, ..] => (Self::Utf16 { big: false }, 2),
            [0xfe, 0xff, ..] => (Self::Utf16 { big: true }, 2),
            [0xef, 0xbb, 0xbf, ..] => (Self::Utf8, 3),
            _ => (Self::Utf8, 0),
        }
    }

    /// With U+FFFD for what is no text.
    fn decode(self, bytes: &[u8]) -> String {
        match self {
            Self::Utf8 => String::from_utf8_lossy(bytes).into_owned(),
            Self::Utf16 { big } => {
                let (pairs, rest) = bytes.as_chunks::<2>();
                let unit = if big {
                    u16::from_be_bytes
                } else {
                    u16::from_le_bytes
                };
                let units: Vec<u16> = pairs.iter().map(|pair| unit(*pair)).collect();
                String::from_utf16_lossy(&units) + replacement(rest)
            }
            Self::Utf32 { big } => {
                let (fours, rest) = bytes.as_chunks::<4>();
                let unit = if big {
                    u32::from_be_bytes
                } else {
                    u32::from_le_bytes
                };
                let char = |four: &[u8; 4]| char::from_u32(unit(*four)).unwrap_or('\u{fffd}');
                fours.iter().map(char).collect::<String>() + replacement(rest)
            }
        }
    }

    /// How many bytes at the end begin a character whose rest is still to be read.
    fn unfinished(self, bytes: &[u8]) -> usize {
        match self {
            Self::Utf8 => (1..=bytes.len().min(3))
                .find_map(|n| {
                    let needed = match bytes[bytes.len() - n] {
                        0x80..0xc0 => return None,
                        0xc0..0xe0 => 2,
                        0xe0..0xf0 => 3,
                        0xf0.. => 4,
                        _ => 1,
                    };
                    Some(if needed > n { n } else { 0 })
                })
                .unwrap_or(0),
            Self::Utf16 { big } => {
                let odd = bytes.len() % 2;
                let whole = &bytes[..bytes.len() - odd];
                let high = whole
                    .last_chunk::<2>()
                    .is_some_and(|pair| (0xd8..0xdc).contains(&pair[usize::from(!big)]));
                odd + if high { 2 } else { 0 }
            }
            Self::Utf32 { .. } => bytes.len() % 4,
        }
    }
}

fn replacement(rest: &[u8]) -> &'static str {
    if rest.is_empty() { "" } else { "\u{fffd}" }
}

/// The length as .NET counts it.
pub fn units(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

/// Where the text goes on after this many units; after the whole character when that is within one.
pub fn after_units(text: &str, count: usize) -> usize {
    let mut seen = 0;
    text.char_indices()
        .find(|(_, c)| {
            let here = seen >= count;
            seen += c.len_utf16();
            here
        })
        .map_or(text.len(), |(at, _)| at)
}

pub fn without_colours(text: &str) -> String {
    static COLOUR: LazyLock<Regex> = pattern!(r"\x1b\[[0-9;]*m");
    COLOUR.replace_all(text, "").into_owned()
}

/// Reads until `buffer` is full or the file ends.
fn fill(file: &mut File, buffer: &mut [u8]) -> io::Result<usize> {
    let mut have = 0;
    while have < buffer.len() {
        match file.read(&mut buffer[have..]) {
            Ok(0) => break,
            Ok(n) => have += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(have)
}

struct Log {
    file: File,
    encoding: Encoding,
    /// The length of the byte-order mark.
    mark: usize,
    length: u64,
}

impl Log {
    fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let mut start = [0; 4];
        let have = fill(&mut file, &mut start)?;
        let (encoding, mark) = Encoding::of(&start[..have]);
        let length = file.metadata()?.len();
        Ok(Self {
            file,
            encoding,
            mark,
            length,
        })
    }

    fn read(&mut self, from: u64, most: u64) -> io::Result<Vec<u8>> {
        self.file.seek(SeekFrom::Start(from))?;
        let mut bytes = vec![];
        (&mut self.file).take(most).read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    /// The first `limit` units.
    fn head(&mut self, limit: usize) -> io::Result<String> {
        let bytes = self.read(self.mark as u64, 4 * limit as u64)?;
        let mut text = self.encoding.decode(&bytes);
        text.truncate(after_units(&text, limit));
        Ok(text)
    }
}

/// The first `limit` characters of a file, nothing when it cannot be read.
pub fn head(path: &Path, limit: usize) -> String {
    Log::open(path)
        .and_then(|mut log| log.head(limit))
        .unwrap_or_default()
}

/// `Read-ReportTail`: the last `limit` characters of a log as they may leave the PC. The text is made safe before it is
/// cut, or the cut could go through a secret. `hardware` puts the startup's lines about the PC in front.
pub fn tail(path: &Path, limit: usize, hardware: bool, shield: &Shield) -> io::Result<String> {
    let mut log = Log::open(path)?;
    let block = limit + ASSIGNMENT;
    // Enough for the last two blocks even in UTF-32, so that a log of gigabytes is not read to its end.
    let window = 4 * block as u64;
    let part = log.length > window;
    let from = if part {
        log.length - window
    } else {
        log.mark as u64
    };
    let bytes = log.read(from, u64::MAX)?;
    let text = log.encoding.decode(&bytes);
    drop(bytes);
    // `ReadBlock` in a loop that keeps the last two blocks.
    let before = units(&text).div_ceil(block).saturating_sub(2) * block;
    let skipped = part || before > 0;
    let mut text = &text[after_units(&text, before)..];
    // The first line may lack the name of the assignment it is the value of.
    let mut partial = 0;
    if skipped {
        match text.find(BREAKS) {
            Some(at) if units(&text[..at]) < ASSIGNMENT => text = &text[at + 1..],
            _ => partial = ASSIGNMENT,
        }
    }
    let text = shield.text(text);
    let length = units(&text);
    let cut = length.saturating_sub(limit).max(partial.min(length));
    if !skipped && cut == 0 {
        return Ok(text);
    }
    let mut at = after_units(&text, cut);
    let mut header = String::new();
    if hardware && limit >= 8192 {
        header = hardware_lines(&log.head(block.min(262_144))?, &text[at..], shield);
        at = after_units(
            &text,
            cut.max((length + units(&header)).saturating_sub(limit)),
        );
    }
    Ok(header + LEFT_OUT + &text[at..])
}

/// Up to four known records of the startup about memory, processor and drives that are not in the tail itself.
fn hardware_lines(head: &str, tail: &str, shield: &Shield) -> String {
    static RECORD: LazyLock<Regex> = pattern!(concat!(
        r"(?m)^([0-9T:.-]+Z +INFO (?:",
        r"jaxe::advisor: memory configuration dimms=\d+ configured_min_mts=(?:Some\(\d+\)|None) firmware_max_at_min_mts=(?:Some\(\d+\)|None)",
        r#"|jaxe_gpu::overlay::threads: host processor cpu="[A-Za-z0-9 .()+_@/-]{1,64}" logical_threads=(?:Some\(\d+\)|None)"#,
        r#"|jaxe_gpu::overlay::drives: storage device role="(?:game|decoded_cache)" (?:same_disk_as_game=true|info=bus=\w+ media_hint=\w+ model="[^"\\:\r\n]{1,80}"(?: pcie_current=Gen\d+x\d+)?(?: temperature_c=-?\d+)?)"#,
        r"))\r?\n",
    ));
    let head = without_colours(head);
    let tail = without_colours(tail);
    let mut lines = String::new();
    for record in RECORD.captures_iter(&head).take(4) {
        let line = shield.text(&record[1]);
        if units(&lines) + units(&line) + 2 > 1024 {
            break;
        }
        if !tail.contains(&line) {
            lines += &line;
            lines += "\r\n";
        }
    }
    lines
}

/// `Copy-LocalReportLog`: a whole log for the player's own desktop, without secrets and the user name. Works through
/// whole lines; of a very long line it keeps enough back that a name across two reads is still found.
pub fn copy(
    path: &Path,
    to: &mut dyn Write,
    mut timeline: Option<&mut Timeline>,
    shield: &Shield,
    stopped: &dyn Fn() -> bool,
) -> io::Result<()> {
    let mut log = Log::open(path)?;
    log.file.seek(SeekFrom::Start(log.mark as u64))?;
    let mut buffer = vec![0; ASSIGNMENT];
    // Bytes of a character that is not complete, then the text that is not written yet.
    let mut bytes: Vec<u8> = vec![];
    let mut pending = String::new();
    let mut in_secret = false;
    let mut safe_lines = |text: &str, to: &mut dyn Write| {
        let safe = shield.local(text);
        if let Some(timeline) = &mut timeline {
            timeline.add(&safe);
        }
        to.write_all(safe.as_bytes())
    };
    loop {
        if stopped() {
            return Err(io::Error::other("stopped"));
        }
        let have = fill(&mut log.file, &mut buffer)?;
        bytes.extend_from_slice(&buffer[..have]);
        let last = have < buffer.len();
        let whole = bytes.len()
            - if last {
                0
            } else {
                log.encoding.unfinished(&bytes)
            };
        pending += &log.encoding.decode(&bytes[..whole]);
        bytes.drain(..whole);
        if in_secret {
            match pending.find(BREAKS) {
                Some(at) => {
                    pending.drain(..at);
                    in_secret = false;
                }
                None => pending.clear(),
            }
        }
        if last {
            return safe_lines(&pending, to);
        }
        if let Some(end) = pending.rfind(BREAKS) {
            safe_lines(&pending[..=end], to)?;
            pending.drain(..=end);
        } else if pending.len() > ASSIGNMENT {
            if secrets(&pending) == pending {
                let end = before_name(&pending, shield);
                to.write_all(shield.local(&pending[..end]).as_bytes())?;
                pending.drain(..end);
            } else {
                // The value goes on until the line ends.
                to.write_all(shield.local(&pending).as_bytes())?;
                pending.clear();
                in_secret = true;
            }
        }
    }
}

/// Where a long line can be cut: a block before its end, but not within the user name.
fn before_name(line: &str, shield: &Shield) -> usize {
    let mut end = line.len() - ASSIGNMENT;
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    let mut from = 0;
    // From the beginning, or names that overlap would be told apart in another way than when they are replaced.
    while let Some((_, name_end)) = shield.user_at(line, from, end) {
        end = end.max(name_end);
        from = name_end;
    }
    end
}

/// What a run left: `None` for the end when the log cannot be read, as while the game still closes it.
pub struct RunEnd {
    pub tail: Option<String>,
    /// The beginning of the same log, when its end tells of memory that could not be had: the first refusal is there.
    pub start: String,
}

const MEGABYTE: u64 = 1 << 20;

/// `Read-CrashRunTail`: the last megabyte, not the gigabytes a debug log can have.
pub fn run_end(path: &Path) -> RunEnd {
    static MEMORY: LazyLock<Regex> =
        pattern!(r"(?im)^[ \t]*memory allocation of [0-9]{1,20} bytes failed[ \t]*\r?$");
    let nothing = RunEnd {
        tail: None,
        start: String::new(),
    };
    let Ok(mut log) = Log::open(path) else {
        return nothing;
    };
    let length = log.length;
    let from = length.saturating_sub(MEGABYTE).max(log.mark as u64);
    let Ok(bytes) = log.read(from, u64::MAX) else {
        return nothing;
    };
    let tail = log.encoding.decode(&bytes);
    let mut start = String::new();
    if length > MEGABYTE && MEMORY.is_match(&tail) {
        // Never joined with the end across a gap: only whole lines when there is one.
        let most = MEGABYTE.min(length - MEGABYTE);
        if let Ok(bytes) = log.read(0, most) {
            start = log.encoding.decode(&bytes);
            if (bytes.len() as u64) < length - MEGABYTE {
                start.truncate(start.rfind('\n').map_or(0, |at| at + 1));
            }
        }
    }
    RunEnd {
        tail: Some(tail),
        start,
    }
}
