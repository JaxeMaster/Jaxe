//! Play's setups, as on the Windows launcher: a profile per graphics card series, and five saved setups.
use std::path::{Path, PathBuf};
use std::rc::Rc;

use jaxe_gui::slint::ComponentHandle;
use jaxe_gui::{SeriesItem, Setups, SlotItem};

use super::view::{refill, s};
use super::{Activity, App};
use crate::settings;

/// The card series profiles: the name shown, the config profile it writes, what it sets, and the values.
const SERIES: [(&str, &str, &str, &[(&str, &str)]); 4] = [
    ("RX 9000", "rx9000", "FSR 4 Quality, Series X detail, 60 fps, Anti-Lag 2.", RDNA),
    ("RX 7000", "rx7000", "FSR 4 Quality, Series X detail, 60 fps, Anti-Lag 2.", RDNA),
    ("RX 6000", "rx6000", "FSR 4 Quality, Series X detail, 60 fps, Anti-Lag 2.", RDNA),
    ("Other graphics card", "other", "NVIDIA, Intel and other cards: FSR 3.1 Quality, Series X detail, 60 fps.", OTHER),
];
const RDNA: &[(&str, &str)] = &[
    ("display.upscaler", "\"fsr4\""),
    ("display.upscaler_quality", "\"quality\""),
    ("title.console", "\"series-x\""),
    ("display.frame_interval", "16.667"),
    ("display.frame_start", "\"anti_lag\""),
];
const OTHER: &[(&str, &str)] = &[
    ("display.upscaler", "\"fsr3\""),
    ("display.upscaler_quality", "\"quality\""),
    ("title.console", "\"series-x\""),
    ("display.frame_interval", "16.667"),
];
const SLOTS: usize = 5;

/// Which series a card's name belongs to, by its "RX n" number: 0 RX 9000, 1 RX 7000, 2 RX 6000, 3 any other.
pub(super) fn series_of(name: &str) -> usize {
    let digit = name.find("RX ").and_then(|at| name[at + 3..].chars().next());
    match digit {
        Some('9') => 0,
        Some('7') => 1,
        Some('6') => 2,
        _ => 3,
    }
}

fn slot_file(config: &Path, slot: usize) -> PathBuf {
    config.parent().unwrap_or(Path::new(".")).join("slots").join(format!("slot{}.toml", slot + 1))
}

impl App {
    pub(super) fn fill_setups(&self) {
        let setups = self.ui.global::<Setups>();
        let state = self.state.borrow();
        let yours = jaxe_gui::slint::Model::row_data(&self.app().get_gpus(), state.gpu).map_or(3, |name| series_of(&name));
        setups.set_series(refill(setups.get_series(), SERIES.iter().enumerate().map(|(i, (name, profile, detail, _))| SeriesItem {
            name: s(name),
            detail: s(detail),
            yours: i == yours,
            active: state.profile.as_deref() == Some(profile),
        }).collect::<Vec<_>>()));
        let config = state.snapshot.as_ref().map(|snapshot| snapshot.file());
        setups.set_slots(refill(setups.get_slots(), (0..SLOTS).map(|slot| {
            let saved = config.as_ref().and_then(|config| std::fs::metadata(slot_file(config, slot)).ok());
            let when = saved.as_ref().and_then(|meta| meta.modified().ok()).and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok()).map(|since| {
                let at = crate::run::clock::journal(libc::time_t::try_from(since.as_secs()).unwrap_or_default());
                at.get(..16).unwrap_or(&at).replacen(' ', "  ", 1)
            });
            SlotItem {
                name: s(format!("Slot {}", slot + 1)),
                state: s(match (&saved, when) {
                    (None, _) => "Empty".to_owned(),
                    (Some(_), Some(when)) => format!("Saved {when}"),
                    (Some(_), None) => "Saved".to_owned(),
                }),
                full: saved.is_some(),
            }
        }).collect::<Vec<_>>()));
        setups.set_free(state.activity == Activity::Idle);
    }

    /// Switches to the series' profile, made on first use with the series' settings, and saves keep their place.
    fn pick_series(&self, index: usize) {
        let Some((_, profile, _, values)) = SERIES.get(index) else { return };
        let file = {
            let state = self.state.borrow();
            let Some(snapshot) = state.snapshot.as_ref().filter(|_| state.activity == Activity::Idle) else { return };
            snapshot.file()
        };
        let made = !std::fs::read_to_string(&file).is_ok_and(|text| text.contains(&format!("[profile.{profile}")));
        let result = settings::add_profile(&file, profile, None).and_then(|()| {
            if !made {
                return Ok(());
            }
            let parsed: Vec<(&str, toml::Value)> = values
                .iter()
                .map(|(key, raw)| settings::parsed(key, raw).map(|value| (*key, value)).map_err(crate::run::failure::Failure::Config))
                .collect::<Result<_, _>>()?;
            let changes: Vec<(&str, Option<&toml::Value>)> = parsed.iter().map(|(key, value)| (*key, Some(value))).collect();
            settings::write_all(&file, Some(profile), &changes)
        });
        match result {
            Ok(()) => {
                self.state.borrow_mut().profile = Some((*profile).to_owned());
                self.remember_profile();
                self.refresh();
            }
            Err(failure) => self.app().set_message(s(failure.message())),
        }
    }

    fn save_slot(&self, slot: usize) {
        let resolved = match self.profile_now() {
            Ok(resolved) => resolved,
            Err(failure) => return self.app().set_message(s(failure.message())),
        };
        let path = slot_file(&resolved.file, slot);
        let written = settings::transfer::export(&settings::transfer::exported(&resolved)).and_then(|text| {
            std::fs::create_dir_all(path.parent().unwrap_or(Path::new("."))).map_err(|error| error.to_string())?;
            std::fs::write(&path, text).map_err(|error| error.to_string())
        });
        match written {
            Ok(()) => self.success(format!("Saved the current setup to Slot {}.", slot + 1)),
            Err(why) => self.app().set_message(s(format!("Couldn’t save Slot {}: {why}", slot + 1))),
        }
        self.fill_setups();
    }

    /// Loading shows what the slot changes in the open profile first, as an import does.
    fn load_slot(&self, slot: usize) {
        let Some(config) = self.state.borrow().snapshot.as_ref().map(|snapshot| snapshot.file()) else { return };
        self.open_import(&slot_file(&config, slot));
    }

    pub(super) fn wire_setups(self: &Rc<Self>) {
        let setups = self.ui.global::<Setups>();
        let me = self.clone();
        setups.on_pick_series(move |index| me.pick_series(usize::try_from(index).unwrap_or(usize::MAX)));
        let me = self.clone();
        setups.on_detect(move || {
            let yours = jaxe_gui::slint::Model::iter(&me.ui.global::<Setups>().get_series()).position(|item| item.yours);
            if let Some(index) = yours {
                me.pick_series(index);
                if me.app().get_message().is_empty() {
                    me.success(format!("Picked the {} profile for this PC.", SERIES[index].0));
                }
            }
        });
        let me = self.clone();
        setups.on_save_slot(move |slot| me.save_slot(usize::try_from(slot).unwrap_or(0)));
        let me = self.clone();
        setups.on_load_slot(move |slot| me.load_slot(usize::try_from(slot).unwrap_or(0)));
    }
}

#[cfg(test)]
mod tests {
    use super::series_of;

    #[test]
    fn a_card_name_picks_its_series_profile() {
        assert_eq!(series_of("AMD Radeon RX 9070 XT (RADV GFX1201)"), 0);
        assert_eq!(series_of("AMD Radeon RX 7900 XTX"), 1);
        assert_eq!(series_of("RX 6700 XT"), 2);
        assert_eq!(series_of("NVIDIA GeForce RTX 3060"), 3);
    }

    #[test]
    fn every_series_value_is_a_valid_setting() {
        for (name, _, _, values) in super::SERIES {
            for (key, raw) in values {
                assert!(crate::settings::parsed(key, raw).is_ok(), "{name}: {key} = {raw}");
            }
        }
    }
}
