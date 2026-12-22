//! Keep commands private to their owner until entry succeeds and the live runtime is installed.

use std::sync::atomic::Ordering;
use std::sync::{Mutex, RwLock};

use jaxe_core::console::{self, Error, Outcome};
use jaxe_mod::Utf8;
use jaxe_mod::commands::{CommandDesc, CommandFn};
use serde_json::Value;

use super::{ModRuntime, mod_ctx};

const MAX_KEY_BYTES: usize = 128;
const MAX_DESC_BYTES: usize = 1024;
const MAX_SCHEMA: usize = 16 * 1024;
const MAX_REPLY: usize = 64 * 1024;

pub(super) type Pending = Mutex<Option<Vec<Command>>>;

pub(super) struct Command {
    name: String,
    help: String,
    arguments: Value,
    callback: RwLock<Option<Callback>>,
}

struct Callback {
    call: CommandFn,
    user: usize,
    release: Option<unsafe extern "C" fn(usize)>,
}

impl Drop for Callback {
    fn drop(&mut self) {
        if let Some(release) = self.release {
            // SAFETY: only accepted descriptors transfer ownership. No call can outlive the guard.
            unsafe { release(self.user) };
        }
    }
}

fn component(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub(super) unsafe extern "C" fn register(ctx: usize, desc: *const CommandDesc) -> bool {
    let Some(owner) = (unsafe { mod_ctx(ctx) }) else {
        return false;
    };
    if desc.is_null() || !desc.is_aligned() || !component(&owner.identity.id) {
        return false;
    }
    // SAFETY: read only the size until we know the descriptor covers the v1.5 fields.
    if unsafe { (&raw const (*desc).size).read() } < size_of::<CommandDesc>() as u32 {
        return false;
    }
    let desc = unsafe { &*desc };
    // SAFETY: the mod lends all three views until this call returns.
    let (Some(name), Some(help), Some(schema), Some(call)) = (unsafe {
        (
            desc.name.text(MAX_KEY_BYTES),
            desc.help.text(MAX_DESC_BYTES),
            desc.arguments.text(MAX_SCHEMA),
            desc.callback,
        )
    }) else {
        return false;
    };
    if !component(name) || help.trim().is_empty() || help.contains(['\n', '\r']) {
        return false;
    }
    let Ok(Value::Array(arguments)) = serde_json::from_str(schema) else {
        return false;
    };
    if !arguments.iter().all(|arg| {
        ["name", "type"].iter().all(|&key| {
            arg.get(key)
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty())
        })
    }) {
        return false;
    }
    let name = format!("mod.{}.{name}", owner.identity.id);
    let mut pending = owner.commands.lock().unwrap_or_else(|e| e.into_inner());
    let Some(entries) = pending.as_mut() else {
        return false;
    };
    if entries.iter().any(|c| c.name == name) {
        return false;
    }
    entries.push(Command {
        name,
        help: help.to_owned(),
        arguments: Value::Array(arguments),
        callback: RwLock::new(Some(Callback {
            call,
            user: desc.user,
            release: desc.release,
        })),
    });
    true
}

impl Command {
    pub(super) fn publish(&'static self, runtime: &'static ModRuntime) {
        if let Err(error) = console::register_mod(
            self.name.clone(),
            self.help.clone(),
            self.arguments.clone(),
            move |args| {
                let _guard = runtime.dispatch.read().unwrap_or_else(|e| e.into_inner());
                if runtime.stopped.load(Ordering::Acquire) {
                    return Err(Error::new("mod_unavailable", &self.name));
                }
                self.invoke(args)
            },
        ) {
            tracing::warn!(command = %self.name, %error.code, "mods: console registration failed");
        }
    }

    pub(super) fn close(&self) {
        // Wait for any in-flight call, then release mod-owned state outside the lock.
        let callback = self
            .callback
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        drop(callback);
    }

    fn invoke(&self, args: &[String]) -> Outcome {
        let guard = self.callback.read().unwrap_or_else(|e| e.into_inner());
        let Some(callback) = guard.as_ref() else {
            return Err(Error::new("mod_unavailable", &self.name));
        };
        let argv: Vec<_> = args.iter().map(|s| Utf8::new(s)).collect();
        let mut result: Option<Outcome> = None;
        // SAFETY: the read guard pins user until the callback returns. The mod may reply only
        // synchronously, and neither its arguments nor its reply storage escape the call.
        unsafe {
            (callback.call)(
                callback.user,
                argv.as_ptr(),
                argv.len(),
                reply,
                std::ptr::from_mut(&mut result) as usize,
            )
        };
        result.unwrap_or_else(|| Err(Error::new("invalid_mod_reply", &self.name)))
    }
}

unsafe extern "C" fn reply(ctx: usize, ok: bool, text: Utf8) {
    // SAFETY: invoke lends this slot exclusively for each synchronous reply.
    let slot = unsafe { &mut *(ctx as *mut Option<Outcome>) };
    *slot = Some(match unsafe { text.text(MAX_REPLY) } {
        _ if slot.is_some() => Err(Error::new("invalid_mod_reply", "Multiple replies")),
        Some(value) if ok => Ok(Value::String(value.to_owned())),
        Some(message) => Err(Error::new("mod_error", message)),
        None => Err(Error::new(
            "invalid_mod_reply",
            "Invalid or oversized reply",
        )),
    });
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::sync::Arc;

    use super::*;
    use crate::mods::tests::discovered;
    use crate::mods::{Entry, HostServices, InitEnv, input};
    use jaxe_mod::{Host, HostApi, ModCallbacks};
    use serde_json::json;

    thread_local! {
        // What the entry under test keeps alive in its handlers: entries take no captures.
        static MARKER: RefCell<Option<Arc<()>>> = const { RefCell::new(None) };
    }

    fn marker() -> Arc<()> {
        MARKER.with_borrow(|marker| marker.clone().expect("a marker set by the test"))
    }

    #[test]
    fn entry_owns_the_namespace_and_handlers_end_with_the_mod() {
        unsafe extern "C" fn entry(api: *const HostApi, _: *mut ModCallbacks) -> bool {
            let host = unsafe { Host::from_raw(api) }.unwrap();
            let schema = json!([{"name":"track","type":"string"}]).to_string();
            let state = marker();
            assert!(
                host.register_command("play", "Play a track", &schema, move |args| {
                    let _keep = &state;
                    match args {
                        [] => Err("missing".into()),
                        _ => Ok(args.join("/")),
                    }
                })
            );
            for (name, help, schema) in [
                ("play", "Duplicate", "[]"),
                ("other.play", "Foreign", "[]"),
                ("test", "Two\nlines", "[]"),
                ("test", "Bad metadata", "{}"),
                ("test", "Missing type", r#"[{"name":"track"}]"#),
            ] {
                let rejected = marker();
                assert!(!host.register_command(name, help, schema, move |_| {
                    let _keep = &rejected;
                    Ok(String::new())
                }));
            }
            true
        }

        let dir = tempfile::tempdir().unwrap();
        let mut env = InitEnv::new(
            dir.path(),
            0,
            0,
            0,
            HostServices::noop(),
            input::InputState::new(),
        );
        let marker = Arc::new(());
        MARKER.set(Some(marker.clone()));
        let loaded = env
            .init(&discovered("radio-x", &dir.path().join("radio-x")), Entry::Native(entry))
            .unwrap();
        MARKER.set(None);

        let host = unsafe { Host::from_raw(&*loaded._host_api.0) }.unwrap();
        assert!(!host.register_command("late", "Too late", "[]", |_| unreachable!()));
        assert_eq!(Arc::strong_count(&marker), 2);
        let runtime = env.finish(vec![loaded], false, |_| Ok(())).unwrap();
        let command = &runtime.loaded[0].commands[0];
        assert_eq!(command.name, "mod.radio-x.play");
        assert_eq!(command.arguments, json!([{"name":"track","type":"string"}]));
        let args = ["a b".into(), "♫".into()];
        assert_eq!(command.invoke(&args).unwrap(), json!("a b/♫"));
        assert_eq!(command.invoke(&[]).unwrap_err().code, "mod_error");
        let oversized = ["a".repeat(MAX_REPLY + 1)];
        assert_eq!(
            command.invoke(&oversized).unwrap_err().code,
            "invalid_mod_reply"
        );

        runtime.shutdown(false);
        assert_eq!(Arc::strong_count(&marker), 1);
        assert_eq!(command.invoke(&args).unwrap_err().code, "mod_unavailable");
    }

    #[test]
    fn rejected_entry_releases_accepted_commands() {
        unsafe extern "C" fn entry(api: *const HostApi, _: *mut ModCallbacks) -> bool {
            let host = unsafe { Host::from_raw(api) }.unwrap();
            let state = marker();
            assert!(host.register_command("test", "Try it", "[]", move |_| {
                let _keep = &state;
                Ok(String::new())
            }));
            false
        }

        let dir = tempfile::tempdir().unwrap();
        let mut env = InitEnv::new(
            dir.path(),
            0,
            0,
            0,
            HostServices::noop(),
            input::InputState::new(),
        );
        let state = Arc::new(());
        let weak = Arc::downgrade(&state);
        MARKER.set(Some(state));
        let failed = env.init(&discovered("refused", &dir.path().join("refused")), Entry::Native(entry));
        MARKER.set(None);
        assert!(failed.is_err());
        assert!(weak.upgrade().is_none());
        env.session.log_worker.shutdown();
    }
}
