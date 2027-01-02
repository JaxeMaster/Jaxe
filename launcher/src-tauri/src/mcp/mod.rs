//! The launcher as an MCP server for coding assistants.

mod clients;
mod environment;
mod protocol;
pub mod serve;
mod tools;

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::actions::{Refusal, Reply, input, reply};
use crate::ctx::Ctx;
use crate::job;
use clients::Client;

/// What an assistant may do. Each one may also do what those before it may.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Level {
    /// Only look.
    Read,
    /// Change settings, by the same rules as the window.
    Settings,
    /// Start and stop the game.
    Play,
}

impl Level {
    pub const ALL: [Self; 3] = [Self::Read, Self::Settings, Self::Play];

    /// As it is written after `-Mcp`, in any case.
    pub fn parse(name: &str) -> Option<Self> {
        let mut all = Self::ALL.into_iter();
        all.find(|level| level.name().eq_ignore_ascii_case(name))
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Read => "Read",
            Self::Settings => "Settings",
            Self::Play => "Play",
        }
    }
}

/// Before the other areas work out their facts, which takes a while.
pub fn begin(ctx: &Arc<Ctx>) {
    clients::show(ctx);
}

pub fn refresh(ctx: &Arc<Ctx>) {
    clients::show(ctx);
}

/// The window knows how it is now before the job ends, so that the next one starts from there.
fn told<T>(ctx: &Ctx, done: T) -> T {
    clients::show(ctx);
    done
}

pub fn action(ctx: &Arc<Ctx>, name: &str, value: Value) -> Reply {
    #[derive(Deserialize)]
    struct Add {
        client: Client,
        level: Level,
    }
    #[derive(Deserialize)]
    struct Remove {
        client: Client,
    }
    #[derive(Deserialize)]
    struct Pick {
        level: Level,
    }
    match name {
        // The window came back: the player may have changed something with the assistant's own command.
        "look" => {
            clients::show(ctx);
            reply(())
        }
        "add" => {
            let Add { client, level } = input(value)?;
            let job = job::start(ctx, "mcp.add", move |ctx, ui| {
                told(ctx, clients::add(ctx, ui, client, level).map(Some))
            })?;
            Ok(job.into())
        }
        "remove" => {
            let Remove { client } = input(value)?;
            let job = job::start(ctx, "mcp.remove", move |ctx, ui| {
                told(ctx, clients::remove(ctx, ui, client).map(Some))
            })?;
            Ok(job.into())
        }
        "level" => {
            let Pick { level } = input(value)?;
            let job = job::start(ctx, "mcp.level", move |ctx, ui| {
                told(ctx, clients::set_level(ctx, ui, level))
            })?;
            Ok(job.into())
        }
        _ => Err(Refusal::Unknown),
    }
}
