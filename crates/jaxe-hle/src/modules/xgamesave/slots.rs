//! Read-only story slot discovery for F10. A slot label belongs to Jaxe.
//! Never change the game's header, data, container name or display metadata.
use super::{Version, container_dir, latest, saves_lock, xuser};
use std::io::{self, Read};
use std::path::Path;

pub(crate) struct Slot {
    pub key: String,
    pub name: String,
    pub title: String,
}

// The v6 story header has a UTF-16LE mission title at byte 36.
// Unrecognised or damaged headers still allow the slot number to be shown.
fn title(v: &Version) -> Option<String> {
    let i = v.blobs.iter().position(|b| b == "Save Game Header")?;
    let mut bytes = [0u8; 296];
    if v.lengths[i] != bytes.len() as u64 {
        return None;
    }
    std::fs::File::open(v.blob(i))
        .ok()?
        .read_exact(&mut bytes)
        .ok()?;
    if bytes[..4] != 6u32.to_le_bytes() {
        return None;
    }
    let units: Vec<_> = bytes[36..]
        .chunks_exact(2)
        .map(|w| u16::from_le_bytes([w[0], w[1]]))
        .take_while(|&u| u != 0)
        .collect();
    let text = String::from_utf16(&units).ok()?;
    (!text.chars().any(char::is_control)).then_some(text)
}

pub(crate) fn list(saves: &Path) -> io::Result<Vec<Slot>> {
    let _guard = saves_lock();
    let account = saves.join(format!("{:016X}", xuser::XUID));
    let mut slots = Vec::new();
    if !account.try_exists()? {
        return Ok(slots);
    }
    for provider in std::fs::read_dir(account)? {
        let root = provider?.path();
        if !root.is_dir() {
            continue;
        }
        let Some(config) = root
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(super::decode)
        else {
            continue;
        };
        for entry in std::fs::read_dir(&root)? {
            let path = entry?.path();
            let Some((name, _)) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.split_once('~'))
            else {
                continue;
            };
            let Some(id) = name.strip_prefix("SARC") else {
                continue;
            };
            if id.len() != 4
                || !id.bytes().all(|b| b.is_ascii_digit())
                || path != container_dir(&root, name)
            {
                continue;
            }
            let v = match latest(&path, false) {
                Ok(Some(v)) => v,
                // A partial import must not hide the other usable slots.
                Ok(None) => continue,
                Err(e) if e.kind() == io::ErrorKind::InvalidData => continue,
                Err(e) => return Err(e),
            };
            if v.name == name && v.blobs.iter().any(|b| b == "Save Game Data") {
                slots.push(Slot {
                    key: format!("{}/{}", super::file_name(&config), name),
                    name: name.to_owned(),
                    title: title(&v).unwrap_or_default(),
                });
            }
        }
    }
    slots.sort_by(|a, b| a.key.cmp(&b.key));
    Ok(slots)
}

#[cfg(test)]
pub(crate) fn fixture(data: &Path) -> std::path::PathBuf {
    use super::{Source, commit};
    let root = data
        .join("saves")
        .join(format!("{:016X}", xuser::XUID))
        .join("default");
    let mut header = [0u8; 296];
    header[0] = 6;
    for (i, u) in "Original".encode_utf16().enumerate() {
        header[36 + i * 2..38 + i * 2].copy_from_slice(&u.to_le_bytes());
    }
    for name in ["Player", "SARC0001", "SARC0015"] {
        let dir = container_dir(&root, name);
        for n in 1..=2 {
            commit(
                &dir,
                n,
                name,
                name,
                &[
                    ("Save Game Header", Source::Data(&header)),
                    ("Save Game Data", Source::Data(b"original")),
                ],
            )
            .unwrap();
        }
        std::fs::create_dir(dir.join("v3.new")).unwrap();
    }
    std::fs::create_dir_all(container_dir(&root, "SARC0002").join("v1")).unwrap();
    container_dir(&root, "SARC0001")
}
