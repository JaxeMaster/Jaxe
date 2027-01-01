use super::*;
use std::fs;

pub(super) struct Music(pub(super) PathBuf);
impl Music {
    pub(super) fn temp(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("jaxe-radio-{name}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    pub(super) fn tracks(&self) -> Vec<PathBuf> {
        tracks(&self.0)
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
fn nested_folders_share_one_playlist_and_use_launcher_order() {
    let dir = Music::temp("scan");
    assert!(dir.tracks().is_empty());
    let expected = [
        "A/1.MP3",
        "A/Album/02.Flac",
        "A/Album/03.ogg",
        "B/live.m4a",
        "B/test.aac",
        "Mix.AIF",
        "Mix.AIFF",
        "Mix.mp2",
        "Mix.oga",
        "own.WAV",
    ];
    for path in expected
        .into_iter()
        .chain(["cover.png", "url.m3u", "A/file.exe"])
    {
        let path = dir.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, []).unwrap();
    }
    assert_eq!(tracks(&dir.0), expected.map(|p| dir.0.join(p)));
}

#[test]
fn both_driver_layouts_and_standalone_find_the_same_music_folder() {
    for exe in ["bin/jaxe.exe", "bin/RADV/jaxe.exe", "jaxe.exe"] {
        let root = Path::new("package");
        assert_eq!(package_dir(&root.join(exe)), Some(root));
    }
}

#[test]
fn retuning_and_stalled_game_silence_the_player() {
    let now = Instant::now();
    let mut lease = Lease {
        signal: 0,
        refreshed: now,
    };
    assert_eq!(lease.level(now, 0), 0);
    assert_eq!(lease.level(now, 0x1ff), CABIN);
    assert_eq!(lease.level(now + Duration::from_secs(1), 0x1ff), 0);
    assert_eq!(lease.level(now + Duration::from_secs(1), 0x280), 128);
    assert_eq!(lease.level(now + Duration::from_secs(1), 0x300), 0);
}

#[test]
#[ignore = "set RADIO_TEST_MUSIC to a prepared shortcut library"]
fn folder_shortcuts_supply_the_expected_playlist_without_duplicate_tracks() {
    let dir = PathBuf::from(std::env::var_os("RADIO_TEST_MUSIC").unwrap());
    let expected: usize = std::env::var("RADIO_TEST_COUNT").unwrap().parse().unwrap();
    let paths = tracks(&dir);
    assert_eq!(paths.len(), expected);
    assert_eq!(
        paths.iter().collect::<std::collections::HashSet<_>>().len(),
        expected
    );
}
