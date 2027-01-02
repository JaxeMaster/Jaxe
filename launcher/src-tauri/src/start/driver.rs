//! Use the same reviewed driver manifest for Play and shader compilation.
use super::runtime;
use crate::{ctx::Ctx, files, settings::Settings, text, ui::Done};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
pub(crate) fn enabled(s: &Settings) -> bool {
    s.is("GraphicsDriver", "RADV (Experimental)")
}

pub(crate) fn prepare(ctx: &Ctx, s: &Settings, engine: &Path) -> Done<PathBuf> {
    let bin = ctx.install.bin();
    if !enabled(s) {
        if bin.join("vulkan_radeon.dll").is_file() && bin.join("d3d12.dll").is_file() {
            return Err(text!("msg.radvPackage").into());
        }
        return Ok(engine.to_owned());
    }
    if !ctx.machine.get().is_amd || engine != ctx.install.engine() || ctx.options.irradiance_limit {
        return Err(text!("msg.radvHardware").into());
    }
    let path = bin.join("radv/sha256.json");
    let bad = || text!("msg.radvPackage");
    if files::passes_link(&ctx.install.root, &path)
        || !path.is_file()
        || path.metadata()?.len() > 16 * 1024
    {
        return Err(bad().into());
    }
    let installed: BTreeMap<String, String> =
        serde_json::from_slice(&std::fs::read(path)?).map_err(|_| bad())?;
    let pins: BTreeMap<String, String> =
        serde_json::from_str(include_str!("../../../../tools/radv-windows/package.json"))
            .map_err(|_| bad())?;
    if installed.len() != runtime::DRIVERS.len() {
        return Err(bad().into());
    }
    let verified = runtime::stage(&bin, files::sha256, |file, actual| {
        let key = format!("bin/radv/{file}");
        pins.get(&key)
            .is_some_and(|pin| pin.eq_ignore_ascii_case(actual) && installed.get(file) == Some(pin))
    })
    .map_err(|_| bad())?;
    Ok(verified)
}
