//! Hand control to the installed Classic window only after a separate system dialog.
//! The player chooses Play or the tool there. No settings are sent as command arguments.
use super::compat::{Action, needs_classic};
use crate::{
    ctx::Ctx,
    text,
    ui::{Done, Ui},
};

pub(crate) fn offer(ctx: &Ctx, ui: &dyn Ui, action: Action) -> Done<bool> {
    let s = ctx.store.known().ok_or_else(|| text!("app.unreadable"))?;
    if !needs_classic(action, |k| s.get(k)) {
        return Ok(false);
    }
    if ctx.options.no_gui
        || ctx.options.irradiance_limit
        || ctx.options.mesh_guard_test
        || ctx.options.mesh_lane_test
        || ctx.options.rx6700_test
    {
        return Err(text!("start.requiresClassic").into());
    }
    if ctx.game.running() {
        return Err(text!("shaders.closeGame").into());
    }
    ui.check()?;
    if !ctx.window.allows(&text!("start.offerClassic")) {
        return Ok(true);
    }
    ui.check()?;
    if ctx.store.known().as_ref() != Some(&s) || ctx.game.running() {
        return Err(text!("start.requiresClassic").into());
    }
    open(ctx, ui)?;
    ctx.window.exit();
    Ok(true)
}

#[cfg(not(windows))]
fn open(_: &Ctx, _: &dyn Ui) -> Done {
    Err(text!("start.requiresClassic").into())
}

#[cfg(windows)]
fn open(ctx: &Ctx, ui: &dyn Ui) -> Done {
    use crate::{files, process, updates::ready};
    use std::{
        fs::OpenOptions,
        io::Read,
        os::windows::fs::OpenOptionsExt,
        time::{Duration, Instant},
    };
    const SOURCE: &[u8] = include_bytes!("../../../../release/jaxe.ps1");
    let root = &ctx.install.root;
    let script = root.join("jaxe.ps1");
    let program = std::env::current_exe()?;
    if !root.is_absolute()
        || root.ancestors().any(files::is_link)
        || program.parent() != Some(root.as_path())
        || files::is_link(&script)
    {
        return Err(text!("start.requiresClassic").into());
    }
    // Hold a read-only sharing lock until the matching window answers.
    let mut lock = OpenOptions::new().read(true).share_mode(1).open(&script)?;
    let meta = lock.metadata()?;
    if !meta.is_file() || meta.len() > 2 * SOURCE.len() as u64 {
        return Err(text!("start.requiresClassic").into());
    }
    let mut actual = Vec::new();
    lock.read_to_end(&mut actual)?;
    if !super::compat::same_script(SOURCE, &actual) {
        return Err(text!("start.requiresClassic").into());
    }
    let shell = process::system32(r"WindowsPowerShell\v1.0\powershell.exe");
    if !shell.is_absolute() || !shell.is_file() {
        return Err(text!("start.requiresClassic").into());
    }
    let signal = ready::Ready::new()?;
    ui.check()?;
    let mut child = process::hidden(&shell)
        .current_dir(root)
        .env(ready::VARIABLE, &signal.name)
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-File"])
        .arg(&script)
        .arg("-Classic")
        .spawn()?;
    let began = Instant::now();
    loop {
        if signal.wait(Duration::from_millis(100)) {
            return Ok(());
        }
        if child.try_wait()?.is_some() || began.elapsed() >= Duration::from_secs(45) {
            return Err(text!("start.requiresClassic").into());
        }
    }
}
