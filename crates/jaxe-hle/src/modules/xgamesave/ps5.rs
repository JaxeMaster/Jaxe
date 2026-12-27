//! Readable story save conversion adapted from ReVIctory 97a29c8,
//! victory-hle/src/ps5save.rs and ScarlettPort 762695873 (GPL-3.0-or-later).
//! Only the mounted ASAV file is supported. Preserve payload bytes verbatim.
use super::{Source, commit, container_dir, saves_lock, xuser};
use std::io::Read;
use std::path::Path;

/// What a save file starts with.
const MAGIC: &[u8; 4] = b"ASAV";
/// What a PS5 save tool's unpacked payload starts with (not importable, see the module docs).
const PAYLOAD_MAGIC: &[u8; 4] = b"JSAV";
/// Size of the file's own header; the packed save follows it.
pub const FILE_HEADER: usize = 0x170;
/// Size of the `Save Game Header` blob.
pub const HEADER: usize = 0x128;
/// The `Save Game Header` blob's first field.
pub const HEADER_KIND: u32 = 6;
/// Manual slots are `SARC0000` to `SARC0014`; `SARC0015` is the autosave.
pub const MANUAL_SLOTS: u32 = 15;
/// Seed of the `ASAV` header's own check (0x160).
const ASAV_SEED: u32 = 0x4bf6_72ed;
/// The `ASAV` header's flag bits that say the payload is still encrypted.
const ENCRYPTED_FLAGS: u32 = 0x180;
/// The container's blobs, in order (blob `i` is the file `i`).
const BLOBS: [&str; 2] = ["Save Game Data", "Save Game Header"];
/// What a file that cannot be a save is answered with.
const NOT_A_SAVE: &str = "this is not a readable PS5 save file (it does not start with ASAV). \
    The sdimg_ files in the console's save folder are encrypted; copy the save while the game \
    has it open";

/// What an imported file says about itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Save {
    /// The save's display name (UTF-16 at 0x28), e.g. `Company Cars`.
    pub title: String,
    /// The slot name stored in the file (0x128), e.g. `SARC0001`.
    pub slot_name: String,
    /// The slot number stored in the file (0x15c), counted from 0 (`SARC0000`).
    pub slot: u32,
    /// Completion percentage (an IEEE `f32` at 0x158), when it is one.
    pub completion: Option<f32>,
    /// Format version (0x04): 2 on Xbox saves, 1 on the published PS5 save.
    pub version: u32,
    /// When it was saved, in Unix seconds (0x20).
    pub saved_at: u32,
    /// Size of the data blob.
    pub size: usize,
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// The game's hash for these values: Jenkins one-at-a-time over the bytes taken as signed,
/// seeded with `seed`.
pub fn hash(bytes: &[u8], seed: u32) -> u32 {
    let mut h = seed;
    for &b in bytes {
        h = h.wrapping_add(b as i8 as i32 as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_mul(9);
    h ^= h >> 11;
    h.wrapping_mul(0x8001)
}

/// The `Save Game Header` blob's own check value (its bytes 12..16), over its fields in the
/// game's order.
pub fn header_check(header: &[u8; HEADER]) -> u32 {
    [
        (0x10, 8),
        (0x24, 0x100),
        (0x18, 4),
        (0x1c, 4),
        (0x20, 4),
        (8, 4),
    ]
    .iter()
    .fold(0, |seed, &(at, len)| hash(&header[at..at + len], seed))
}

/// The `ASAV` file header's own check value (its bytes 0x160..0x164), stored at 0x160.
pub fn asav_check(header: &[u8]) -> u32 {
    assert!(
        header.len() >= FILE_HEADER,
        "an ASAV header is {FILE_HEADER} bytes"
    );
    let mut bytes = header[..FILE_HEADER].to_vec();
    bytes[0x160..0x164].fill(0);
    hash(&bytes, ASAV_SEED)
}

/// The slot's name: `SARC0000` to `SARC0014` are the manual slots, `SARC0015` the autosave.
pub fn slot_name(slot: u32) -> String {
    format!("SARC{slot:04}")
}

/// Why a file is not a save this can bring over, in words for the user.
///
/// `ASAV` magic, the file's size (the header's size fields must fit the file), that it is a story
/// save and not the settings/profile file (0x08), that it is not still encrypted (0x10), and that
/// its own check value (0x160) is right.
///
/// The size field at 0x168 is the blob's own length: the Xbox version writes that field equal to
/// the file length, the published PS5 save's header has it 35 bytes longer than the packed size
/// at 0x18 (an encryption trailer), so a readable copy is accepted by either convention and
/// [`convert`] makes 0x168 the blob's length.
pub fn inspect(file: &[u8]) -> Result<Save, String> {
    if file.len() >= 4 && &file[..4] == PAYLOAD_MAGIC {
        return Err(
            "this is the unpacked game data (JSAV), not a readable save file. A PS5 save \
            tool exported the payload; import the ASAV file instead"
                .into(),
        );
    }
    if file.len() < FILE_HEADER || &file[..4] != MAGIC {
        return Err(NOT_A_SAVE.into());
    }
    if u32_at(file, 0x08) != 1 {
        return Err(
            "this is the game's settings or profile file, not a save slot. Pick the file \
            named SARC and four digits"
                .into(),
        );
    }
    if u32_at(file, 0x14) as usize != FILE_HEADER {
        return Err(format!(
            "this save file has an unknown layout (header size {:#x}, expected {FILE_HEADER:#x})",
            u32_at(file, 0x14)
        ));
    }
    let len = file.len();
    let size = u32_at(file, 0x168) as usize;
    let packed = u32_at(file, 0x18) as usize;
    let unpacked = u32_at(file, 0x1c) as usize;
    // The file is whole when its own length field says so, or when the packed size (the whole
    // file, header included) does and the length field is the encrypted original's, as on the
    // published save. A length field *shorter* than the packed size is not either convention.
    if size != len && !(packed == len && size >= packed) {
        return Err(format!(
            "this save file is incomplete: its header says {size} bytes and its packed size \
             {packed}, but it is {len} bytes. It was probably copied while the game was still \
             writing it; copy it again"
        ));
    }
    if packed < FILE_HEADER || packed > len || unpacked < FILE_HEADER {
        return Err(format!(
            "this save file's sizes are inconsistent (packed {packed}, unpacked {unpacked}, \
             file {len}); copy it again"
        ));
    }
    let flags = u32_at(file, 0x10);
    if flags & ENCRYPTED_FLAGS != 0 {
        return Err(format!(
            "this save is still encrypted (header flags {flags:#x}); only the readable copy the \
             game has mounted can be imported"
        ));
    }
    let check = u32_at(file, 0x160);
    let computed = asav_check(file);
    if check != computed {
        return Err(format!(
            "this save file's checksum does not match (header {check:#010x}, computed \
             {computed:#010x}); the file is damaged. Copy it again"
        ));
    }
    let title = {
        let units: Vec<u16> = file[0x28..0x128]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&u| u != 0)
            .collect();
        String::from_utf16_lossy(&units)
    };
    let slot_name = {
        let raw = &file[0x128..0x150];
        let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
        String::from_utf8_lossy(&raw[..end]).into_owned()
    };
    let completion = f32::from_bits(u32_at(file, 0x158));
    let completion =
        (completion.is_finite() && (0.0..=100.0).contains(&completion)).then_some(completion);
    Ok(Save {
        title,
        slot_name,
        slot: u32_at(file, 0x15c),
        completion,
        version: u32_at(file, 0x04),
        saved_at: u32_at(file, 0x20),
        size: file.len(),
    })
}

/// The two blobs of slot `slot` from a readable PS5 save file: the file with the slot's name and
/// number in it, and its header.
pub fn convert(file: &[u8], slot: u32) -> Result<(Vec<u8>, Vec<u8>), String> {
    inspect(file)?;
    if slot >= MANUAL_SLOTS {
        return Err(format!(
            "slot {slot} is not a manual slot; the manual slots are 0 to {}",
            MANUAL_SLOTS - 1
        ));
    }
    let name = slot_name(slot);
    let mut data = file.to_vec();
    // A readable copy can still carry the encrypted original's size field (the published PS5
    // save's 0x168 is 35 bytes longer than its packed size); the blob's own length is what the
    // container stores, so make the field say that.
    if u32_at(&data, 0x168) as usize != data.len() {
        let len = data.len() as u32;
        data[0x168..0x16c].copy_from_slice(&len.to_le_bytes());
    }
    // The container, not the data, names the slot, but the game reads both back from the data.
    data[0x128..0x150].fill(0);
    data[0x128..0x128 + name.len()].copy_from_slice(name.as_bytes());
    data[0x15c..0x160].copy_from_slice(&slot.to_le_bytes());
    // The file's check covers the two fields just changed.
    let check = asav_check(&data);
    data[0x160..0x164].copy_from_slice(&check.to_le_bytes());
    // The payload and the file's size fields are untouched.
    let mut h = [0u8; HEADER];
    h[0..4].copy_from_slice(&HEADER_KIND.to_le_bytes());
    h[4..8].copy_from_slice(&(data.len() as u32).to_le_bytes());
    h[8..12].copy_from_slice(&hash(&data, 0).to_le_bytes());
    // When it was saved.
    h[0x10..0x18].copy_from_slice(&data[0x20..0x28]);
    // The field the game copies to 0x18 (slot information, not interpreted here).
    h[0x18..0x1c].copy_from_slice(&data[0x154..0x158]);
    // Packed and unpacked sizes.
    h[0x1c..0x24].copy_from_slice(&data[0x18..0x20]);
    // The display name the game shows.
    h[0x24..0x124].copy_from_slice(&data[0x28..0x128]);
    let check = header_check(&h);
    h[12..16].copy_from_slice(&check.to_le_bytes());
    Ok((data, h.to_vec()))
}

fn plain_dir(path: &Path) -> Result<bool, String> {
    let info = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE: u32 = 0x400;
        if info.file_attributes() & REPARSE != 0 {
            return Ok(false);
        }
    }
    Ok(info.is_dir())
}

/// List existing profiles and manual slots. Never join user input onto the save path.
fn profiles(saves: &Path) -> Result<Vec<(String, std::path::PathBuf)>, String> {
    let user = saves.join(format!("{:016X}", xuser::XUID));
    if !plain_dir(saves)? || !plain_dir(&user)? {
        return Err("Select a regular local saves directory and account".into());
    }
    let mut roots = Vec::new();
    for dir in std::fs::read_dir(user).map_err(|e| e.to_string())? {
        let dir = dir.map_err(|e| e.to_string())?;
        if plain_dir(&dir.path())?
            && let Some(profile) = dir.file_name().to_str().and_then(super::decode)
        {
            roots.push((profile, dir.path()));
        }
    }
    roots.sort();
    Ok(roots)
}

fn available(root: &Path, name: &str) -> Result<bool, String> {
    for path in [root.join(name), container_dir(root, name)] {
        match std::fs::symlink_metadata(path) {
            Ok(_) => return Ok(false),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(true)
}

pub fn free_slots(saves: &Path) -> Result<Vec<(String, Vec<u32>)>, String> {
    let _guard = saves_lock();
    let mut slots = Vec::new();
    for (profile, root) in profiles(saves)? {
        let mut free = Vec::new();
        for n in 0..MANUAL_SLOTS {
            if available(&root, &slot_name(n))? {
                free.push(n + 1);
            }
        }
        slots.push((profile, free));
    }
    Ok(slots)
}

pub fn import(file: &Path, saves: &Path, slot: Option<u32>) -> Result<String, String> {
    import_into(file, saves, None, slot)
}

pub fn import_into(
    file: &Path,
    saves: &Path,
    profile: Option<&str>,
    slot: Option<u32>,
) -> Result<String, String> {
    let mut input = Vec::new();
    let limit = super::MAX_UPDATE - HEADER;
    std::fs::File::open(file)
        .and_then(|f| f.take(limit as u64 + 1).read_to_end(&mut input))
        .map_err(|e| e.to_string())?;
    if input.len() > limit || input.len() <= FILE_HEADER {
        return Err("Invalid save size".into());
    }
    let save = inspect(&input)?;
    let _guard = saves_lock();
    let mut roots = profiles(saves)?;
    roots.retain(|(name, _)| profile.is_none_or(|p| p == name));
    let [(_, root)] = roots.as_slice() else {
        return Err("Select one existing profile using --list-slots and --profile".into());
    };
    for n in 0..MANUAL_SLOTS {
        if slot.is_some_and(|s| s != n + 1) {
            continue;
        }
        let name = slot_name(n);
        let dir = container_dir(root, &name);
        if !available(root, &name)? {
            continue;
        }
        let (data, header) = convert(&input, n)?;
        match std::fs::create_dir(&dir) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
            Ok(()) => {}
        }
        commit(
            &dir,
            1,
            &name,
            &save.title,
            &[
                (BLOBS[0], Source::Data(&data)),
                (BLOBS[1], Source::Data(&header)),
            ],
        )
        .map_err(|e| e.to_string())?;
        return Ok(name);
    }
    Err("No free manual slot in the requested range".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    /// A readable save file of the shape the PS5 version writes, with `payload` bytes after the
    /// header. The payload is opaque here: nothing in this module unpacks it.
    fn save_file(title: &str, slot: u32, payload: usize) -> Vec<u8> {
        let mut f = vec![0u8; FILE_HEADER + payload];
        let len = f.len() as u32;
        f[..4].copy_from_slice(MAGIC);
        f[4..8].copy_from_slice(&2u32.to_le_bytes());
        f[8..12].copy_from_slice(&1u32.to_le_bytes());
        f[0x10..0x14].copy_from_slice(&0u32.to_le_bytes());
        f[0x14..0x18].copy_from_slice(&(FILE_HEADER as u32).to_le_bytes());
        f[0x18..0x1c].copy_from_slice(&len.to_le_bytes());
        f[0x1c..0x20].copy_from_slice(&len.to_le_bytes());
        f[0x20..0x24].copy_from_slice(&0x6b0c_e72fu32.to_le_bytes());
        for (i, unit) in title.encode_utf16().enumerate() {
            f[0x28 + i * 2..0x2a + i * 2].copy_from_slice(&unit.to_le_bytes());
        }
        let name = slot_name(slot);
        f[0x128..0x128 + name.len()].copy_from_slice(name.as_bytes());
        f[0x154..0x158].copy_from_slice(&[0x00, 0x44, 0x64, 0x8d]);
        f[0x158..0x15c].copy_from_slice(&70.29f32.to_le_bytes());
        f[0x15c..0x160].copy_from_slice(&slot.to_le_bytes());
        f[0x168..0x16c].copy_from_slice(&len.to_le_bytes());
        for (i, b) in f[FILE_HEADER..].iter_mut().enumerate() {
            *b = (i * 37) as u8;
        }
        let check = asav_check(&f[..FILE_HEADER]);
        f[0x160..0x164].copy_from_slice(&check.to_le_bytes());
        f
    }

    #[test]
    fn imports_to_empty_slot_only_and_lists_story_title() {
        let root = std::env::temp_dir().join(format!("ps5-story-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let file = root.join("in");
        let account = root.join(format!("{:016X}", xuser::XUID)).join("default");
        std::fs::create_dir_all(&account).unwrap();
        let mut bytes = save_file("Home", 15, 2048);
        std::fs::write(&file, &bytes).unwrap();
        assert_eq!(import(&file, &root, Some(1)).unwrap(), "SARC0000");
        assert!(import(&file, &root, Some(1)).is_err());
        assert_eq!(super::super::slots::list(&root).unwrap()[0].title, "Home");
        std::fs::create_dir(account.with_file_name("other%20user")).unwrap();
        assert!(import(&file, &root, None).is_err());
        assert!(import_into(&file, &root, Some("../default"), Some(1)).is_err());
        assert_eq!(
            import_into(&file, &root, Some("other user"), Some(15)).unwrap(),
            "SARC0014"
        );
        assert_eq!(
            free_slots(&root).unwrap(),
            vec![
                ("default".into(), (2..=15).collect::<Vec<_>>()),
                ("other user".into(), (1..=14).collect::<Vec<_>>()),
            ]
        );
        assert!(import_into(&file, &root, Some("other user"), Some(15)).is_err());
        std::fs::remove_dir_all(account.with_file_name("other%20user")).unwrap();
        bytes[0x11] |= 1;
        std::fs::write(&file, &bytes).unwrap();
        assert!(import(&file, &root, None).is_err());
        assert!(import(&file, &root, Some(16)).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
