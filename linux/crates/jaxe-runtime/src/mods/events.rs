use std::borrow::Cow;
use std::cell::Cell;
use std::sync::{Arc, Mutex};

use jaxe_mod::Utf8;
use jaxe_mod::events::{EVENT_DEFERRED as DEFERRED, EVENT_EXCLUDE_SELF as EXCLUDE_SELF, EventFn, EventsApi};

use super::Callbacks;

const MAX_NAME_LEN: usize = 128;
const MAX_PAYLOAD_LEN: usize = 32768;
const MAX_RECURSION_DEPTH: u8 = 16;
const MAX_QUEUED: usize = 256;

/// What this host's own events start with (`jaxe:hud.level`).
pub(super) const HOST: &str = "jaxe";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EmitError {
    Invalid,
    Unavailable,
}

struct Subscription {
    handle: u64,
    owner: Arc<Callbacks>,
    topic: Box<str>,
    listener: Box<dyn Fn(&str, &str) + Send + Sync>,
}

enum Message {
    Notify(String, String, bool),
    Hud(Option<i32>),
    Spawn(Option<(u64, [f32; 3], f32)>),
}

#[derive(Default)]
struct State {
    next: u64,
    listeners: Vec<Option<Arc<Subscription>>>,
    queue: Vec<(Option<Arc<Callbacks>>, Message)>,
}

#[derive(Clone, Default)]
pub(super) struct Bus(Arc<Mutex<State>>);

pub(super) struct Client {
    owner: Arc<Callbacks>,
    bus: Bus,
    /// What the mod calls its host: [`HOST`], unless it was built for another one.
    host: Arc<str>,
}

impl Bus {
    pub(super) fn client(&self, owner: Arc<Callbacks>) -> Client {
        Client {
            owner,
            bus: self.clone(),
            host: HOST.into(),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn post(&self, sender: Option<&Arc<Callbacks>>, message: Message, immediate: bool) -> Result<(), EmitError> {
        if immediate && sender.is_none_or(|owner| owner.active()) {
            self.dispatch(sender, message, false);
        } else {
            let mut state = self.state();
            if state.queue.len() == MAX_QUEUED || sender.is_some_and(|owner| owner.closed()) {
                return Err(EmitError::Unavailable);
            }
            state.queue.push((sender.cloned(), message));
        }
        Ok(())
    }

    pub(super) fn drain(&self) -> bool {
        let pending = std::mem::take(&mut self.state().queue);
        if pending.is_empty() {
            return false;
        }
        for (owner, message) in pending {
            self.dispatch(owner.as_ref(), message, true);
        }
        true
    }

    pub(super) fn drain_init(&self) {
        for _ in 0..8 {
            if !self.drain() {
                break;
            }
        }
    }

    pub(super) fn emit_host(&self, name: &str, payload: &str) {
        if valid(name, payload) {
            let _ = self.post(
                None,
                Message::Notify(name.into(), payload.into(), false),
                super::natives::on_script_thread(),
            );
        }
    }

    fn dispatch(&self, sender: Option<&Arc<Callbacks>>, message: Message, draining: bool) {
        let _sender = match sender {
            Some(owner) => match owner.enter() {
                Some(call) => Some(call),
                None => return,
            },
            None => None,
        };
        let (topic, payload) = match message {
            Message::Notify(name, payload, exclude) => {
                return self.deliver(&name, &payload, if exclude { sender } else { None });
            }
            Message::Hud(delta) => (
                "jaxe:hud.level",
                delta.map_or_else(crate::hud::level, crate::hud::step).label(),
            ),
            Message::Spawn(Some((key, at, heading))) => {
                return crate::script_hook::queue_mod_vehicle_spawn(key, at, heading);
            }
            Message::Spawn(None) => ("jaxe:spawn_vehicle_result", "err:invalid spawn_vehicle payload"),
        };
        if draining {
            self.deliver(topic, payload, None);
        } else {
            self.emit_host(topic, payload);
        }
    }

    fn deliver(&self, name: &str, payload: &str, exclude: Option<&Arc<Callbacks>>) {
        thread_local! { static DEPTH: Cell<u8> = const { Cell::new(0) }; }
        let depth = DEPTH.get();
        if depth >= MAX_RECURSION_DEPTH {
            return;
        }
        struct DepthGuard(u8);
        impl Drop for DepthGuard {
            fn drop(&mut self) {
                DEPTH.set(self.0);
            }
        }
        DEPTH.set(depth + 1);
        let _guard = DepthGuard(depth);
        let mut state = self.state();
        let last = state.next;
        let mut index = 0;
        while index < state.listeners.len() {
            let slot = &state.listeners[index];
            index += 1;
            let Some(sub) = slot else { continue };
            if sub.handle > last
                || exclude.is_some_and(|owner| Arc::ptr_eq(owner, &sub.owner))
                || (sub.topic.as_ref() != "*" && sub.topic.as_ref() != name)
            {
                continue;
            }
            let sub = sub.clone();
            drop(state);
            if let Some(_call) = sub.owner.enter() {
                (sub.listener)(name, payload);
            }
            state = self.state();
        }
    }
}

impl Client {
    /// The same for a mod that calls its host `host`: it sends and hears this host's events under
    /// that name (`<host>:hud.level`).
    pub(super) fn for_host(self, host: &str) -> Self {
        Self { host: host.into(), ..self }
    }

    pub(super) unsafe fn api(&self) -> EventsApi {
        EventsApi {
            ctx: std::ptr::from_ref(self) as usize,
            subscribe: subscribe_ffi,
            unsubscribe: unsubscribe_ffi,
            emit: emit_ffi,
        }
    }

    fn subscribe(&self, name: &str, listener: impl Fn(&str, &str) + Send + Sync + 'static) -> Option<u64> {
        if !valid_name(name) {
            return None;
        }
        let mut state = self.bus.state();
        if self.owner.closed() {
            return None;
        }
        state.next = state.next.checked_add(1)?;
        let handle = state.next;
        let (wanted, host) = (name.to_owned(), self.host.clone());
        let subscription = Some(Arc::new(Subscription {
            handle,
            owner: self.owner.clone(),
            topic: rehosted(name, &self.host, HOST).into(),
            listener: Box::new(move |event, payload| {
                let event = if wanted == "*" { rehosted(event, HOST, &host) } else { Cow::Borrowed(&*wanted) };
                listener(&event, payload);
            }),
        }));
        if let Some(slot) = state.listeners.iter_mut().find(|s| s.is_none()) {
            *slot = subscription;
        } else {
            state.listeners.push(subscription);
        }
        Some(handle)
    }

    pub(super) unsafe fn listen(&self, name: Utf8, listener: impl Fn(&str, &str) + Send + Sync + 'static) -> u64 {
        unsafe { name.text(MAX_NAME_LEN) }
            .and_then(|s| self.subscribe(s, listener))
            .unwrap_or(0)
    }

    fn unsubscribe(&self, handle: u64) -> bool {
        let mut state = self.bus.state();
        let Some(slot) = state.listeners.iter_mut().find(|s| {
            s.as_ref()
                .is_some_and(|sub| sub.handle == handle && Arc::ptr_eq(&sub.owner, &self.owner))
        }) else {
            return false;
        };
        *slot = None;
        true
    }

    fn emit(&self, name: &str, payload: &str, flags: u32) -> Result<(), EmitError> {
        if flags & !(DEFERRED | EXCLUDE_SELF) != 0 || !valid(name, payload) {
            return Err(EmitError::Invalid);
        }
        let name = rehosted(name, &self.host, HOST);
        let message = match &*name {
            "jaxe:hud.step" => Message::Hud(Some(
                payload
                    .trim()
                    .trim_matches('"')
                    .parse()
                    .map_err(|_| EmitError::Invalid)?,
            )),
            "jaxe:hud.query" => Message::Hud(None),
            "jaxe:spawn_vehicle" => Message::Spawn(super::parse_spawn_vehicle(payload)),
            _ => {
                if !payload.is_empty() && serde_json::from_str::<serde::de::IgnoredAny>(payload).is_err() {
                    return Err(EmitError::Invalid);
                }
                Message::Notify(name.into(), payload.into(), flags & EXCLUDE_SELF != 0)
            }
        };
        let invalid = matches!(message, Message::Spawn(None));
        let immediate =
            flags & DEFERRED == 0 && (!matches!(message, Message::Notify(..)) || super::natives::on_script_thread());
        self.bus.post(Some(&self.owner), message, immediate)?;
        if invalid { Err(EmitError::Invalid) } else { Ok(()) }
    }

    pub(super) fn close(&self) -> bool {
        if !self.owner.stop() {
            return false;
        }
        let mut state = self.bus.state();
        for slot in &mut state.listeners {
            if slot.as_ref().is_some_and(|sub| Arc::ptr_eq(&sub.owner, &self.owner)) {
                *slot = None;
            }
        }
        state
            .queue
            .retain(|(sender, _)| sender.as_ref().is_none_or(|s| !Arc::ptr_eq(s, &self.owner)));
        true
    }
}

/// `name` as an event of the host `to`, if it is one of the host `from`; any other name as it is.
fn rehosted<'a>(name: &'a str, from: &str, to: &str) -> Cow<'a, str> {
    match name.strip_prefix(from) {
        Some(event) if from != to && event.starts_with(':') => Cow::Owned(format!("{to}{event}")),
        _ => Cow::Borrowed(name),
    }
}

fn valid(name: &str, payload: &str) -> bool {
    valid_name(name) && name != "*" && payload.len() <= MAX_PAYLOAD_LEN && !payload.contains('\0')
}

fn valid_name(name: &str) -> bool {
    (1..=MAX_NAME_LEN).contains(&name.len()) && !name.contains('\0')
}

unsafe fn client_ref<'a>(ctx: usize) -> Option<&'a Client> {
    unsafe { (ctx as *const Client).as_ref() }
}

unsafe extern "C" fn subscribe_ffi(ctx: usize, name: Utf8, callback: EventFn, user: usize) -> u64 {
    let Some(client) = (unsafe { client_ref(ctx) }) else {
        return 0;
    };
    unsafe {
        client.listen(name, move |event, payload| {
            callback(user, Utf8::new(event), Utf8::new(payload))
        })
    }
}

unsafe extern "C" fn unsubscribe_ffi(ctx: usize, raw: u64) -> bool {
    unsafe { client_ref(ctx) }.is_some_and(|c| c.unsubscribe(raw))
}

unsafe extern "C" fn emit_ffi(ctx: usize, name: Utf8, payload: Utf8, flags: u32) -> bool {
    let Some(c) = (unsafe { client_ref(ctx) }) else {
        return false;
    };
    let (Some(name), Some(payload)) = (unsafe { name.text(MAX_NAME_LEN) }, unsafe {
        payload.text(MAX_PAYLOAD_LEN)
    }) else {
        return false;
    };
    c.emit(name, payload, flags).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mods::natives;
    use jaxe_mod::events::Events;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn events_dispatch_synchronously_in_tick_and_defer_otherwise_with_wildcard_and_self_exclusion() {
        unsafe extern "C" fn record(user: usize, name: Utf8, payload: Utf8) {
            let log = unsafe { &mut *(user as *mut Vec<(String, String)>) };
            let name = unsafe { name.text(MAX_NAME_LEN) }.unwrap();
            let payload = unsafe { payload.text(MAX_PAYLOAD_LEN) }.unwrap();
            log.push((name.to_owned(), payload.to_owned()));
        }

        let bus = Bus::default();
        let client_a = bus.client(Arc::default());
        let client_b = bus.client(Arc::default());
        let api_a = Events::new(unsafe { client_a.api() });
        let api_b = Events::new(unsafe { client_b.api() });

        let mut seen_a = Vec::<(String, String)>::new();
        let mut seen_b = Vec::<(String, String)>::new();
        let ptr_a = std::ptr::from_mut(&mut seen_a) as usize;
        let ptr_b = std::ptr::from_mut(&mut seen_b) as usize;

        let h_a_topic = api_a.subscribe("topic.a", record, ptr_a).unwrap();
        let h_a_wild = api_a.subscribe("*", record, ptr_a).unwrap();
        let _h_b_wild = api_b.subscribe("*", record, ptr_b).unwrap();

        assert!(api_a.emit("topic.a", "{\"v\":1}", 0));
        assert!(seen_a.is_empty() && seen_b.is_empty());

        natives::during_tick(|| {
            bus.drain();
            assert_eq!(
                seen_a,
                [
                    ("topic.a".to_owned(), "{\"v\":1}".to_owned()),
                    ("topic.a".to_owned(), "{\"v\":1}".to_owned()),
                ]
            );
            assert_eq!(seen_b, [("topic.a".to_owned(), "{\"v\":1}".to_owned())]);

            assert!(api_a.emit("topic.a", "", EXCLUDE_SELF));
            assert_eq!(seen_a.len(), 2);
            assert_eq!(seen_b.last().unwrap(), &("topic.a".to_owned(), String::new()));

            assert!(api_a.emit("topic.b", "42", DEFERRED));
            assert_eq!(seen_a.len(), 2);
            assert_eq!(seen_b.len(), 2);

            bus.drain();
            assert_eq!(seen_a.last().unwrap(), &("topic.b".to_owned(), "42".to_owned()));
            assert_eq!(seen_b.last().unwrap(), &("topic.b".to_owned(), "42".to_owned()));
        });

        assert!(!api_b.unsubscribe(h_a_topic));
        assert!(api_a.unsubscribe(h_a_wild));
        assert!(!api_a.unsubscribe(h_a_wild));
        let replacement = api_a.subscribe("other", record, ptr_a).unwrap();
        assert_ne!(replacement, h_a_wild);
        assert!(!api_a.unsubscribe(h_a_wild));
    }

    #[test]
    fn a_mod_for_another_host_sends_and_hears_this_host_s_events_under_that_host_s_name() {
        let bus = Bus::default();
        let own = bus.client(Arc::default());
        let other = bus.client(Arc::default()).for_host("other");
        let heard = Arc::new(Mutex::new(Vec::new()));
        for (client, topic) in [(&own, "jaxe:hud.level"), (&own, "*"), (&other, "other:hud.level"), (&other, "jaxe:hud.level"), (&other, "*")] {
            let heard = heard.clone();
            client.subscribe(topic, move |name, _| heard.lock().unwrap().push(format!("{topic} {name}"))).unwrap();
        }
        let heard = || {
            bus.drain();
            std::mem::take(&mut *heard.lock().unwrap())
        };
        let level = ["jaxe:hud.level jaxe:hud.level", "* jaxe:hud.level", "other:hud.level other:hud.level", "jaxe:hud.level jaxe:hud.level", "* other:hud.level"];

        bus.emit_host("jaxe:hud.level", "Off");
        assert_eq!(heard(), level);
        other.emit("other:hud.query", "", 0).unwrap();
        assert_eq!(heard(), level);
        // What mods tell each other, and what only looks like that host's.
        for topic in ["wear:ready", "otherwise:ready", "other"] {
            other.emit(topic, "", 0).unwrap();
            assert_eq!(heard(), [format!("* {topic}"), format!("* {topic}")]);
        }
    }

    #[test]
    fn invalid_names_payloads_and_flags_are_rejected_at_boundaries() {
        unsafe extern "C" fn noop(_: usize, _: Utf8, _: Utf8) {}

        let bus = Bus::default();
        let client = bus.client(Arc::default());
        let api = Events::new(unsafe { client.api() });

        let max_name = "x".repeat(MAX_NAME_LEN);
        let over_name = "x".repeat(MAX_NAME_LEN + 1);
        for bad_sub in ["", "a\0b", over_name.as_str()] {
            assert_eq!(api.subscribe(bad_sub, noop, 0), None, "sub {bad_sub:?}");
        }
        assert_eq!(
            unsafe {
                subscribe_ffi(
                    std::ptr::from_ref(&client) as usize,
                    Utf8 {
                        data: std::ptr::null(),
                        len: 1,
                    },
                    noop,
                    0,
                )
            },
            0
        );
        assert_eq!(unsafe { subscribe_ffi(0, Utf8::new("ok"), noop, 0) }, 0);
        assert!(!unsafe { unsubscribe_ffi(0, 1) });
        assert!(!unsafe { emit_ffi(0, Utf8::new("ok"), Utf8::empty(), 0) });

        assert!(api.subscribe(&max_name, noop, 0).is_some());
        assert!(api.subscribe("*", noop, 0).is_some());

        let max_payload = format!("\"{}\"", "y".repeat(MAX_PAYLOAD_LEN - 2));
        let over_payload = format!("\"{}\"", "y".repeat(MAX_PAYLOAD_LEN - 1));
        let bad_emits = [
            ("", "1", 0),
            ("*", "1", 0),
            ("a\0b", "1", 0),
            (over_name.as_str(), "1", 0),
            ("ok", "{", 0),
            ("ok", "\"a\0b\"", 0),
            ("ok", over_payload.as_str(), 0),
            ("ok", "1", 1 << 2),
            ("ok", "1", u32::MAX),
        ];
        for (name, payload, flags) in bad_emits {
            assert_eq!(
                client.emit(name, payload, flags),
                Err(EmitError::Invalid),
                "emit name={name:?} flags={flags}"
            );
            assert!(!api.emit(name, payload, flags));
        }

        assert!(api.emit(&max_name, &max_payload, 0));
        assert!(unsafe { emit_ffi(std::ptr::from_ref(&client) as usize, Utf8::new("ok"), Utf8::empty(), 0,) });
    }

    #[test]
    fn recursion_cap_queue_limit_and_client_close_enforce_isolation() {
        let bus = Bus::default();
        let sender = bus.client(Arc::default());
        let peer = bus.client(Arc::default());

        let hits = Arc::new(AtomicUsize::new(0));
        let hits_cl = Arc::clone(&hits);
        let reentrant = bus.client(Arc::default());
        let reentrant_ref = Arc::new(reentrant);
        let reentrant_cb = Arc::clone(&reentrant_ref);
        reentrant_ref
            .subscribe("ping", move |_, _| {
                hits_cl.fetch_add(1, Ordering::Relaxed);
                let _ = reentrant_cb.emit("ping", "0", 0);
            })
            .unwrap();

        natives::during_tick(|| {
            sender.emit("ping", "0", 0).unwrap();
            assert_eq!(hits.load(Ordering::Relaxed), usize::from(MAX_RECURSION_DEPTH));
            sender.emit("ping", "0", 0).unwrap();
            assert_eq!(hits.load(Ordering::Relaxed), usize::from(MAX_RECURSION_DEPTH) * 2);
        });
        reentrant_ref.close();

        let drained = Arc::new(Mutex::new(Vec::new()));
        let drained_peer = Arc::clone(&drained);
        peer.subscribe("q", move |_, payload| {
            drained_peer.lock().unwrap().push(payload.to_owned());
        })
        .unwrap();

        let doomed = bus.client(Arc::default());
        let doomed_hits = Arc::new(AtomicUsize::new(0));
        let doomed_hits_cl = Arc::clone(&doomed_hits);
        doomed
            .subscribe("q", move |_, _| {
                doomed_hits_cl.fetch_add(1, Ordering::Relaxed);
            })
            .unwrap();

        for i in 0..MAX_QUEUED {
            assert_eq!(sender.emit("q", &i.to_string(), 0), Ok(()));
        }
        assert_eq!(sender.emit("q", "256", 0), Err(EmitError::Unavailable));

        doomed.close();
        assert!(doomed.subscribe("q", |_, _| {}).is_none());
        assert_eq!(doomed.emit("q", "1", 0), Err(EmitError::Unavailable));

        bus.drain();
        assert_eq!(doomed_hits.load(Ordering::Relaxed), 0);
        let log = drained.lock().unwrap();
        assert_eq!(log.len(), MAX_QUEUED);
        assert_eq!(log.first().map(String::as_str), Some("0"));
        assert_eq!(log.last().map(String::as_str), Some("255"));
        drop(log);

        assert_eq!(sender.emit("q", "0", 0), Ok(()));
    }

    #[test]
    fn drain_init_completes_two_hop_addon_handshake_in_both_load_orders() {
        for host_first in [true, false] {
            let bus = Bus::default();
            let host = Arc::new(bus.client(Arc::default()));
            let addon = Arc::new(bus.client(Arc::default()));
            let order = Arc::new(Mutex::new(Vec::<&'static str>::new()));

            let setup_host = || {
                let order_reg = Arc::clone(&order);
                host.subscribe("villain_wear:register_addon", move |_, payload| {
                    assert!(payload.contains("0x1234"));
                    let mut g = order_reg.lock().unwrap();
                    if !g.contains(&"addon_registered") {
                        g.push("addon_registered");
                    }
                })
                .unwrap();
                let host_bar = Arc::clone(&host);
                let order_bar = Arc::clone(&order);
                host.subscribe("villain_wear:startup_barrier", move |_, payload| match payload {
                    "1" => {
                        host_bar.emit("villain_wear:startup_barrier", "2", 0).unwrap();
                    }
                    "2" => {
                        order_bar.lock().unwrap().push("catalog_started");
                    }
                    _ => {}
                })
                .unwrap();
                host.emit("villain_wear:ready", "", EXCLUDE_SELF).unwrap();
                host.emit("villain_wear:startup_barrier", "1", 0).unwrap();
            };

            let setup_addon = || {
                let addon_cb = Arc::clone(&addon);
                addon
                    .subscribe("villain_wear:ready", move |_, _| {
                        addon_cb
                            .emit(
                                "villain_wear:register_addon",
                                r#"{"init":"0x1234","dir":"/mods/WearAddon"}"#,
                                0,
                            )
                            .unwrap();
                    })
                    .unwrap();
                addon
                    .emit(
                        "villain_wear:register_addon",
                        r#"{"init":"0x1234","dir":"/mods/WearAddon"}"#,
                        0,
                    )
                    .unwrap();
            };

            if host_first {
                setup_host();
                setup_addon();
            } else {
                setup_addon();
                setup_host();
            }

            bus.drain_init();
            assert_eq!(
                *order.lock().unwrap(),
                vec!["addon_registered", "catalog_started"],
                "host_first={host_first}"
            );
        }
    }
}
