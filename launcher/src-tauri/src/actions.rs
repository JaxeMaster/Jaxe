//! What the window can ask for: an action by its name, `area.action`, with plain data. Paths, addresses and command
//! lines are only known here, and every area checks what it gets.

use std::sync::Arc;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::ctx::Ctx;
use crate::job::Refused;
use crate::text::Text;
use crate::ui::Stop;
use crate::{
    addons, controls, fixes, hardware, launch, mcp, neural, play, reports, saves, shaders, start,
    themes, transfer, tune, updates,
};

/// Why an action was not done.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Refusal {
    /// Another job is running.
    Busy,
    /// There is no such action, or its input makes no sense.
    Unknown,
    Failed {
        lines: Vec<Text>,
    },
}

/// What the window gets back: `null` when there is nothing to say, or the number of the job that was started.
pub type Reply = Result<Value, Refusal>;

impl From<Refused> for Refusal {
    fn from(Refused::Busy: Refused) -> Self {
        Self::Busy
    }
}

impl From<Stop> for Refusal {
    fn from(stop: Stop) -> Self {
        match stop {
            Stop::Cancelled => Self::Failed { lines: vec![] },
            Stop::Failed(lines) => Self::Failed { lines },
        }
    }
}

impl From<std::io::Error> for Refusal {
    fn from(error: std::io::Error) -> Self {
        Stop::from(error).into()
    }
}

/// The input as `T`, `Refusal::Unknown` when it is something else.
pub fn input<T: DeserializeOwned>(value: Value) -> Result<T, Refusal> {
    serde_json::from_value(value).map_err(|_| Refusal::Unknown)
}

pub fn reply(value: impl Serialize) -> Reply {
    Ok(serde_json::to_value(value).expect("answers are plain data"))
}

macro_rules! areas {
    ($($area:ident),* $(,)?) => {
        pub fn run(ctx: &Arc<Ctx>, name: &str, value: Value) -> Reply {
            let (area, action) = name.split_once('.').ok_or(Refusal::Unknown)?;
            match area {
                $(stringify!($area) => $area::action(ctx, action, value),)*
                _ => Err(Refusal::Unknown),
            }
        }

        /// Once, when the window is up.
        pub fn begin(ctx: &Arc<Ctx>) {
            $($area::begin(ctx);)*
        }

        /// After `begin` and after every change of the settings.
        pub fn refresh(ctx: &Arc<Ctx>) {
            $($area::refresh(ctx);)*
        }
    };
}

// Hardware first: the others need it.
// In the order they begin and refresh: first an install that is half of an update, then what others build on.
areas!(
    updates, hardware, start, launch, play, fixes, addons, neural, saves, shaders, transfer,
    controls, tune, reports, themes, mcp,
);
