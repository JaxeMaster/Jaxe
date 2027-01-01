//! Jaxe-only labels keyed by service configuration and stable story slot.
//! Browse once on Enter. No disk reads on idle input or overlay redraws.
use crate::modules::xgamesave::slots;
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(super) struct Browser {
    pub slots: Vec<slots::Slot>,
    labels: BTreeMap<String, String>,
    path: PathBuf,
}

impl Browser {
    pub(super) fn read_labels(path: &Path) -> io::Result<BTreeMap<String, String>> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e),
        };
        let labels = text
            .lines()
            .filter_map(|line| line.split_once('='))
            .filter(|(_, v)| {
                v.len() <= 16
                    && v.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'_'))
            })
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        Ok(labels)
    }

    pub fn open(settings: &Path) -> io::Result<Self> {
        let settings = crate::modules::xgamesave::sessions::settings(settings);
        let path = settings.with_file_name("slot-labels.ini");
        let labels = Self::read_labels(&path)?;
        let slots = slots::list(&settings.with_file_name("saves"))?;
        Ok(Self {
            path,
            slots,
            labels,
        })
    }

    pub fn label(&self, i: usize) -> &str {
        self.labels
            .get(&self.slots[i].key)
            .map_or("", String::as_str)
    }

    pub fn summary(&self, i: usize) -> String {
        let slot = &self.slots[i];
        let label = self.label(i);
        if label.is_empty() {
            slot.name.clone()
        } else {
            format!("{} {label}", &slot.name[4..])
        }
    }

    pub fn details(&self, i: usize) -> String {
        let slot = &self.slots[i];
        format!(
            "{}/{}   {}   {}",
            i + 1,
            self.slots.len(),
            slot.name,
            slot.title
        )
    }

    pub fn rename(&mut self, i: usize, value: &str) -> io::Result<()> {
        let mut next = self.labels.clone();
        let key = &self.slots[i].key;
        if value.trim().is_empty() {
            next.remove(key);
        } else {
            next.insert(key.clone(), value.trim().to_owned());
        }
        let text: String = next.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
        super::save(&self.path, &text)?;
        super::native_labels::changed(&next);
        self.labels = next;
        Ok(())
    }
}

#[test]
fn f2_labels_follow_slots_and_leave_original_versions_intact() {
    use super::*;
    use std::fs;
    const CHILD: &str = "JAXE_TEST_STORY_LABELS";
    let Some(dir) = std::env::var_os(CHILD) else {
        let dir = std::env::temp_dir().join(format!("jaxe-labels-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "settings::menu::labels::f2_labels_follow_slots_and_leave_original_versions_intact",
            ])
            .env(CHILD, &dir)
            .env("JAXE_MNK_BINDINGS", dir.join("bindings.ini"))
            .output()
            .unwrap();
        fs::remove_dir_all(dir).unwrap();
        let out = String::from_utf8_lossy(&result.stdout);
        assert!(
            result.status.success() && out.contains("1 passed"),
            "{out} {}",
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    };
    let dir = PathBuf::from(dir);
    let slot = slots::fixture(&dir);
    let header = fs::read(slot.join("v2/0")).unwrap();
    let manifest = fs::read(slot.join("v2/manifest")).unwrap();
    crate::settings::load(dir.join("settings.ini"));
    let tap = |key, vk| {
        input_with_keys(key, true, &[vk]);
        input_with_keys(0, false, &[]);
    };
    tap(TOGGLE, 0x79);
    tap(NEXT_PAGE, 9);
    let row = control_rows()
        .iter()
        .position(|&r| r == ControlRow::SaveSlots)
        .unwrap();
    tap(UP, 0x26);
    for _ in row + 1..control_rows().len() {
        tap(UP, 0x26);
    }
    let enter = || tap(CONFIRM, 0x0d);
    let f2 = || tap(0, 0x71);
    let back = || tap(BACK, 0x1b);
    let choice = || {
        let guard = state();
        let s = guard.as_ref().unwrap();
        assert_eq!(s.menu.labels.slots.len(), 2);
        let i = s.menu.edit.unwrap();
        assert!(s.menu.labels.details(i).contains("Original"));
        control_edit_choice_text(s, ControlRow::SaveSlots, i)
    };
    enter();
    assert_eq!(choice(), "SARC0001");
    f2();
    tap(0, b'A');
    back();
    assert_eq!(choice(), "SARC0001");
    f2();
    for &vk in b"TRIP 1" {
        tap(0, vk);
    }
    enter();
    assert_eq!(choice(), "0001 TRIP 1");
    assert_eq!(fs::read(slot.join("v2/0")).unwrap(), header);
    assert_eq!(fs::read(slot.join("v2/1")).unwrap(), b"original");
    assert_eq!(fs::read(slot.join("v2/manifest")).unwrap(), manifest);
    tap(RIGHT, 0x27);
    assert_eq!(choice(), "SARC0015");
    back();
    enter();
    assert_eq!(choice(), "0001 TRIP 1");
    f2();
    for _ in 0..6 {
        tap(0, 8);
    }
    enter();
    assert_eq!(choice(), "SARC0001");
    assert_eq!(fs::read_to_string(dir.join("slot-labels.ini")).unwrap(), "");
    assert_eq!(fs::read(slot.join("v2/manifest")).unwrap(), manifest);
    assert_eq!(fs::read(slot.join("v2/0")).unwrap(), header);
    assert_eq!(fs::read(slot.join("v2/1")).unwrap(), b"original");
    assert!(slot.join("v1").exists() && slot.join("v3.new").exists());
}
