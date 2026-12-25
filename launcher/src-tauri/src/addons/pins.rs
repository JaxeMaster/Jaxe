//! What is fetched and from where: `schema/addons.json`, made from `release/jaxe.ps1` and
//! `release/launcher/mod-catalog.ps1` by `pnpm sync`.

use std::sync::OnceLock;

use serde::Deserialize;

/// A download that is only used when it is exactly this file.
#[derive(Clone, Debug, Deserialize)]
pub struct Pin {
    pub url: String,
    pub sha: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pins {
    pub vise: Vise,
    pub sixm: Sixm,
    pub kerosene: Kerosene,
    pub agility: Agility,
    pub radio: Pin,
    pub mod_check_hours: u64,
    pub mods: Vec<Mod>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Vise {
    pub repo: String,
    /// Files without which a copy is not whole.
    pub need: Vec<String>,
    /// Installed when the newest release cannot be had.
    pub first: Pin,
    /// Releases that break something, and the one used in their place.
    pub held_back: Vec<String>,
    pub instead: Pin,
    pub check_hours: u64,
}

#[derive(Deserialize)]
pub struct Sixm {
    pub repo: String,
    pub need: Vec<String>,
}

#[derive(Deserialize)]
pub struct Kerosene {
    pub tag: String,
    pub file: Pin,
}

#[derive(Deserialize)]
pub struct Agility {
    pub version: String,
    pub file: Pin,
}

/// One mod of the catalogue. The comments of `mod-catalog.ps1` say what each part means.
#[derive(Deserialize)]
pub struct Mod {
    /// The setting that turns it on.
    pub key: String,
    pub name: String,
    pub repo: String,
    pub asset: String,
    /// `Needed`, `Optional` or empty.
    pub vise: String,
    #[serde(default)]
    pub pre: bool,
    pub app: Option<String>,
    pub loses: Option<String>,
    #[serde(default)]
    pub made: Vec<String>,
    /// A pattern for the names in the zip, and where such a file goes.
    pub map: Vec<(String, String)>,
    pub pin: Option<ModPin>,
}

#[derive(Deserialize)]
pub struct ModPin {
    pub tag: String,
    pub name: String,
    /// The hash of `preinstalled\<key>.zip`.
    pub packed: String,
    pub url: String,
    pub sha: String,
}

pub fn pins() -> &'static Pins {
    static PINS: OnceLock<Pins> = OnceLock::new();
    PINS.get_or_init(|| {
        serde_json::from_str(include_str!("../../../schema/addons.json"))
            .expect("schema/addons.json is made by pnpm sync")
    })
}

/// A path as `jaxe.ps1` writes it, `sixm\sixm.dll`, with the separators of this system.
pub fn local(path: &str) -> std::path::PathBuf {
    path.split('\\').collect()
}
