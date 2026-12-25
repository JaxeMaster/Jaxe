//! Shaders and the pipeline cache: compiling, updating, repairing, moving.

mod archive;
mod cache;
mod compile;
mod folder;
mod inventory;
mod merge;
mod packs;
mod repair;

use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::actions::{Refusal, Reply, input, reply};
use crate::ctx::Ctx;
use crate::job;
use crate::launch::Run;
use crate::process;
use crate::start;

pub use archive::{read as read_archive, tag as archive_tag, write as write_archive};
pub use cache::initialize_cache;
pub use compile::{compile, compiling};
pub use inventory::{Group, groups};
pub use packs::check as check_pack;

/// Every program of jaxe's that uses the cache, the older engines of earlier releases included.
const PROGRAMS: [&str; 4] = [
    "jaxe.exe",
    "jaxe-rx6000.exe",
    "jaxe-rx6000-auto.exe",
    "jaxe-irradiance-limit.exe",
];

/// The launcher's own check of the graphics card runs the engine too, for about this long.
const GPU_CHECK: Duration = Duration::from_secs(2);

/// Whether no engine runs, so that its files and the cache can be changed.
pub(crate) fn idle() -> bool {
    // Tests run beside each other, some with a stand-in for the engine.
    #[cfg(test)]
    if let Some(idle) = tests::IDLE.get() {
        return idle;
    }
    let check: Vec<u32> = process::gpu_check().into_iter().collect();
    process::running(&PROGRAMS).is_empty() && process::wait_gone(&check, GPU_CHECK)
}

/// What the window knows about shaders: the `shaders` fact.
#[derive(Serialize)]
struct Fact {
    /// The next launch uses the older engine for RX 6000 cards, which has no shader optimizer.
    rx6000: bool,
}

pub fn begin(_: &Arc<Ctx>) {}

pub fn refresh(ctx: &Arc<Ctx>) {
    let settings = ctx.settings();
    let hardware = ctx.machine.for_rules(&settings);
    let engine = start::select_engine(&ctx.install, &hardware, &settings, Run::Preview);
    let rx6000 = engine == ctx.install.rx6000_engine();
    ctx.fact("shaders", &Fact { rx6000 });
}

#[derive(Deserialize)]
struct Which {
    group: usize,
}

pub fn action(ctx: &Arc<Ctx>, name: &str, value: Value) -> Reply {
    let id = match name {
        "inventory" => return reply(inventory::measure(ctx)?),
        "compile" => job::start(ctx, "shaders.compile", |ctx, ui| {
            compile(ctx, ui).map(|()| None)
        }),
        "archive" => job::start(ctx, "shaders.archive", |ctx, ui| {
            archive::transfer(ctx, ui).map(|()| None)
        }),
        "update" => job::start(ctx, "shaders.update", |ctx, ui| {
            packs::update(ctx, ui).map(Some)
        }),
        "install" => job::start(ctx, "shaders.install", |ctx, ui| {
            packs::install_folder(ctx, ui).map(Some)
        }),
        "rollback" => job::start(ctx, "shaders.rollback", |ctx, ui| {
            packs::roll_back(ctx, ui).map(Some)
        }),
        "recycle" => {
            let Which { group } = input(value)?;
            let group = inventory::name(group).ok_or(Refusal::Unknown)?;
            job::start(ctx, "shaders.recycle", move |ctx, ui| {
                inventory::recycle(ctx, ui, group).map(|()| None)
            })
        }
        "repair" => job::start(ctx, "shaders.repair", |ctx, ui| {
            repair::pipelines(ctx, ui).map(|()| None)
        }),
        "reset" => job::start(ctx, "shaders.reset", |ctx, ui| {
            cache::reset(ctx, ui).map(|()| None)
        }),
        "folder" => job::start(ctx, "shaders.folder", |ctx, ui| {
            folder::change(ctx, ui).map(|()| None)
        }),
        _ => return Err(Refusal::Unknown),
    };
    Ok(id?.into())
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::testing;
    use crate::ui::{Done, Pick, Question, Script, Stop, Ui};
    use crate::{text, transfer};

    thread_local! {
        /// What `idle` says to a test; `None` looks at this PC.
        pub static IDLE: Cell<Option<bool>> = const { Cell::new(Some(true)) };
    }

    #[test]
    fn nothing_touches_the_cache_or_the_engine_while_the_game_runs() {
        let t = testing::ctx("shaders-busy");
        t.file("local/jaxe/cache/shaders/x", "");
        IDLE.set(Some(false));
        let ui = Script::default();
        let busy = |text: text::Text| Err(Stop::from(text));
        let close = || busy(text!("shaders.closeGame"));
        assert_eq!(compile(&t.ctx, &ui), close());
        assert_eq!(folder::change(&t, &ui), close());
        assert_eq!(
            cache::reset(&t, &ui),
            busy(text!("shaders.closeBeforeReset"))
        );
        t.file("local/jaxe/cache/pipelines/created-pipelines.bin", "");
        t.file(
            "local/jaxe/cache/images/jaxe-image-0123456789abcdef.dll",
            "",
        );
        let cache = std::fs::canonicalize(t.dir().join("local/jaxe/cache")).unwrap();
        t.ctx
            .change(&[("CacheDir", cache.to_str().unwrap())])
            .unwrap();
        let ask = Script::answering(&[Some(0)]);
        assert_eq!(inventory::recycle(&t, &ask, "images"), close());
        let repair = || busy(text!("msg.repairBusy"));
        assert_eq!(repair::pipelines(&t, &ui), repair());
        assert_eq!(archive::transfer(&t, &ui), repair());
        assert_eq!(transfer::transfer_profile(&t, &ui), repair());
        assert_eq!(transfer::transfer_bindings(&t, &ui), repair());
        let switch = || Err(Stop::from(text!("shaders.closeBeforeSwitch")));
        assert_eq!(packs::roll_back(&t, &ui), switch());
        assert_eq!(packs::install_folder(&t, &ui), switch());
        assert_eq!(packs::update(&t, &ui), switch());
        assert_eq!(ui.told(), Vec::<String>::new());
    }

    /// Takes the first answer to every question. The game starts while the player looks for a file.
    struct StartsGame(std::path::PathBuf);

    impl Ui for StartsGame {
        fn step(&self, _: text::Text, _: Option<f64>) {}

        fn ask(&self, _: Question) -> Option<usize> {
            Some(0)
        }

        fn toast(&self, _: &'static str, _: text::Text) {}

        fn pick(&self, _: Pick) -> Option<std::path::PathBuf> {
            IDLE.set(Some(false));
            Some(self.0.clone())
        }

        fn cancelled(&self) -> bool {
            false
        }
    }

    #[test]
    fn a_game_that_starts_while_a_file_is_picked_stops_the_work() {
        let t = testing::ctx("shaders-picker");
        let list = t.file("local/jaxe/cache/pipelines/created-pipelines.bin", "x");
        let ui = StartsGame(t.dir().join("picked"));
        let ended = |work: &dyn Fn() -> Done, text: text::Text| {
            IDLE.set(Some(true));
            assert_eq!(work(), Err(Stop::from(text)));
        };
        ended(&|| folder::change(&t, &ui), text!("shaders.closeGame"));
        ended(&|| archive::transfer(&t, &ui), text!("msg.repairBusy"));
        ended(
            &|| transfer::transfer_profile(&t, &ui),
            text!("msg.repairBusy"),
        );
        ended(
            &|| transfer::transfer_bindings(&t, &ui),
            text!("msg.repairBusy"),
        );
        let install = || packs::install_folder(&t, &ui).map(drop);
        ended(&install, text!("shaders.closeBeforeSwitch"));
        assert!(list.exists() && !ui.0.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_running_engine_is_noticed() {
        let t = testing::ctx("shaders-idle");
        let engine = t.ctx.install.engine();
        testing::program(&engine, "sleep 30\nexit 0");
        let mut game = std::process::Command::new(&engine).spawn().unwrap();
        IDLE.set(None);
        while !process::running(&PROGRAMS).contains(&game.id()) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!idle());
        let _ = game.kill();
        let _ = game.wait();
    }

    #[test]
    fn an_unknown_action_or_part_of_the_cache_is_refused() {
        let t = testing::ctx("shaders-unknown");
        for (name, value) in [
            ("nope", Value::Null),
            ("recycle", serde_json::json!({ "group": 4 })),
            ("recycle", serde_json::json!({ "group": "..\\.." })),
            ("recycle", Value::Null),
        ] {
            assert_eq!(action(&t.ctx, name, value), Err(Refusal::Unknown));
        }
    }
}
