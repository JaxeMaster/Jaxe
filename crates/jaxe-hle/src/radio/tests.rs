use super::*;
use std::fs;

pub(super) struct Music(pub(super) PathBuf);
impl Music {
    pub(super) fn temp(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("jaxe-radio-{name}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    pub(super) fn wav(&self, name: &str) {
        let mut bytes = b"RIFF".to_vec();
        bytes.extend(16036_u32.to_le_bytes());
        bytes.extend(b"WAVEfmt ");
        bytes.extend(16_u32.to_le_bytes());
        bytes.extend([1, 0, 1, 0]);
        bytes.extend(8000_u32.to_le_bytes());
        bytes.extend(16000_u32.to_le_bytes());
        bytes.extend([2, 0, 16, 0]);
        bytes.extend(b"data");
        bytes.extend(16000_u32.to_le_bytes());
        bytes.extend(16384_i16.to_le_bytes());
        bytes.resize(16044, 0);
        fs::write(self.0.join(name), bytes).unwrap();
    }
}
impl Drop for Music {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn folders_make_separate_stations_and_ignore_nested_or_unrelated_files() {
    let dir = Music::temp("scan");
    assert!(stations(&dir.0).is_empty());
    for name in ["Jazz", "Ambient", "Empty", "Empty/Nested"] {
        fs::create_dir(dir.0.join(name)).unwrap();
    }
    for file in [
        "own.WAV",
        "Jazz/2.flac",
        "Jazz/1.MP3",
        "Ambient/test.ogg",
        "Empty/Nested/sub.wav",
        "test.exe",
        "playlist.m3u",
        "cover.png",
    ] {
        fs::write(dir.0.join(file), []).unwrap();
    }
    let list = stations(&dir.0);
    assert_eq!(
        list.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["Jaxe Radio", "Ambient", "Jazz"]
    );
    assert_eq!(list[0].tracks.len(), 1);
    assert_eq!(
        list[2].tracks,
        [dir.0.join("Jazz/1.MP3"), dir.0.join("Jazz/2.flac")]
    );
    for idx in 0..10 {
        fs::create_dir(dir.0.join(idx.to_string())).unwrap();
        dir.wav(&format!("{idx}/one.wav"));
    }
    assert_eq!(stations(&dir.0).len(), MAX_STATIONS);
}

#[test]
fn retuning_and_stalled_game_silence_the_player() {
    let now = Instant::now();
    let mut lease = Lease {
        signal: 0,
        refreshed: now,
    };
    assert_eq!(lease.selected(now, 0), None);
    assert_eq!(lease.selected(now, 257), Some(0));
    assert_eq!(lease.selected(now, 514), Some(1));
    assert_eq!(lease.selected(now + Duration::from_secs(1), 514), None);
    assert_eq!(lease.selected(now + Duration::from_secs(1), 770), Some(1));
    assert_eq!(lease.selected(now + Duration::from_secs(1), 1024), None);
}
