//! Offline gameplay script corrections. Adapted from the EngineHook authors'
//! script_fixes module (GPL-3.0-or-later). See docs/script-fixes.md.

mod clock;
mod data;
mod hooks;

use std::ops::Range;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

use anyhow::{Result, bail};

pub(super) use hooks::install;

macro_rules! groups {
    ($($kind:ident => $name:literal),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        enum Group { $($kind),+ }
        impl Group {
            const ALL: &[Self] = &[$(Self::$kind),+];
            fn name(self) -> &'static str {
                match self { $(Self::$kind => $name),+ }
            }
        }
    };
}

groups! {
    StuntJumps => "stunt_jumps",
    LostLines => "lost_lines",
    MissionMixups => "mission_mixups",
    MinigameControls => "minigame_controls",
    FullPicks => "full_picks",
    StuckMoments => "stuck_moments",
    ScriptTime => "script_time",
    SleepScene => "sleep_scene",
    SoftTriggers => "soft_triggers",
    HideoutRemark => "hideout_remark",
    MiddleLift => "middle_lift",
    ThirdMood => "third_mood",
    WaterLevel => "water_level",
    MovedFurniture => "moved_furniture",
    TvCall => "tv_call",
    WantedLimit => "wanted_limit",
    HideoutTalks => "hideout_talks",
    SecondGroup => "second_group",
    OwnDispute => "own_dispute",
    UnsureTiming => "unsure_timing",
    TiringPrompt => "tiring_prompt",
}

struct Selection {
    groups: Vec<Group>,
    extra: bool,
    audit: bool,
}

impl Selection {
    // Invalid lists never activate a subset accidentally.
    fn parse(value: &str, coop: bool) -> Result<Option<Self>> {
        use Group::*;
        let value = value.trim();
        if coop || matches!(value, "" | "0" | "off") {
            return Ok(None);
        }
        let mut selection = Self {
            groups: Vec::new(),
            extra: false,
            audit: value == "audit",
        };
        if selection.audit {
            selection.groups.extend_from_slice(Group::ALL);
            selection.extra = true;
            return Ok(Some(selection));
        }
        for (index, token) in value.split(',').map(str::trim).enumerate() {
            if index == 0 && token == "1" {
                selection.groups.extend([
                    StuntJumps,
                    LostLines,
                    MissionMixups,
                    MinigameControls,
                    FullPicks,
                    StuckMoments,
                    ScriptTime,
                ]);
                continue;
            }
            let name = token.strip_prefix('-').unwrap_or(token);
            let name = name.strip_prefix("fix_").unwrap_or(name);
            let Some(&group) = Group::ALL.iter().find(|g| g.name() == name) else {
                bail!("unknown script fix, see docs/script-fixes.md");
            };
            selection.groups.retain(|&g| g != group);
            if !token.starts_with('-') {
                selection.groups.push(group);
                // The larger mission correction is absent in Mandy. Require an explicit selection.
                if group == MissionMixups {
                    selection.extra = true;
                }
            }
        }
        Ok((!selection.groups.is_empty()).then_some(selection))
    }
}

struct Edit {
    offset: usize,
    bytes: &'static [u8],
    slot: Option<u8>,
}

struct Row {
    group: Group,
    script: u32,
    size: usize,
    function: Range<usize>,
    digest: &'static str,
    original: u64,
    extra: bool,
    edits: &'static [Edit],
}

impl Row {
    fn matches(&self, code: &[u8]) -> bool {
        let Some(function) = code.get(self.function.clone()) else {
            return false;
        };
        if self.size != code.len()
            || blake3::Hash::from_hex(self.digest).ok() != Some(blake3::hash(function))
        {
            return false;
        }
        // Also bind the offsets to the original bytes. A transcription error
        // in an edit offset would pass the whole-function check alone.
        let mut hash = blake3::Hasher::new();
        for edit in self.edits {
            let Some(end) = edit.offset.checked_add(edit.bytes.len()) else {
                return false;
            };
            let Some(bytes) = function.get(edit.offset..end) else {
                return false;
            };
            hash.update(bytes);
        }
        let digest = hash.finalize();
        digest.as_bytes()[..8] == self.original.to_le_bytes()
    }

    fn write(&self, code: &mut [u8]) {
        let f = &mut code[self.function.clone()];
        for edit in self.edits {
            f[edit.offset..edit.offset + edit.bytes.len()].copy_from_slice(edit.bytes);
            if let Some(slot) = edit.slot {
                clock::activate(slot);
            }
        }
    }
}

const UNSEEN: u8 = 0;
const MATCH: u8 = 1;
const DIFFERENT: u8 = 2;

struct Entry<'a> {
    row: &'a Row,
    last: AtomicU8,
}

struct Plan<'a> {
    entries: Vec<Entry<'a>>,
    audit: bool,
    timing: bool,
}

impl<'a> Plan<'a> {
    fn new(rows: &'a [Row], selected: Selection) -> Self {
        let mut entries: Vec<_> = rows
            .iter()
            .filter(|r| selected.groups.contains(&r.group) && (!r.extra || selected.extra))
            .map(|row| Entry {
                row,
                last: AtomicU8::new(UNSEEN),
            })
            .collect();
        entries.sort_unstable_by_key(|e| e.row.script);
        let timing = !selected.audit
            && entries
                .iter()
                .any(|e| e.row.edits.iter().any(|x| x.slot.is_some()));
        Self {
            entries,
            audit: selected.audit,
            timing,
        }
    }

    fn find(&self, script: u32) -> &[Entry<'a>] {
        let start = self.entries.partition_point(|e| e.row.script < script);
        let rest = &self.entries[start..];
        &rest[..rest.partition_point(|e| e.row.script == script)]
    }

    fn apply(&self, entries: &[Entry<'_>], mut code: Option<&mut [u8]>) {
        // Several groups can touch the same function. Verify every row
        // against the freshly linked program before making the first edit.
        let matches: Vec<_> = entries
            .iter()
            .map(|e| code.as_deref().is_some_and(|c| e.row.matches(c)))
            .collect();
        for (entry, matches) in entries.iter().zip(matches) {
            if matches
                && !self.audit
                && let Some(bytes) = code.as_deref_mut()
            {
                entry.row.write(bytes);
            }
            let outcome = if matches { MATCH } else { DIFFERENT };
            if entry.last.swap(outcome, Relaxed) != outcome {
                let action = match (matches, self.audit) {
                    (false, _) => "skipped mismatch",
                    (true, true) => "matched",
                    (true, false) => "applied",
                };
                tracing::info!(group = entry.row.group.name(), action, "gameplay scripts");
            }
        }
    }

    fn counts(&self, group: Group) -> [usize; 3] {
        let mut n = [0; 3];
        for e in self.entries.iter().filter(|e| e.row.group == group) {
            n[e.last.load(Relaxed) as usize] += 1;
        }
        n
    }
}

static PLAN: OnceLock<Plan<'static>> = OnceLock::new();

pub(crate) fn report() {
    let Some(plan) = PLAN.get() else { return };
    for &group in Group::ALL {
        let [waiting, matched, rejected] = plan.counts(group);
        if waiting + matched + rejected != 0 {
            tracing::info!(
                group = group.name(),
                audit = plan.audit,
                waiting,
                matched,
                rejected,
                "gameplay scripts: last result per selected row"
            );
        }
    }
}
