//! A tracer for the title's own native calls, for finding out how its
//! scripts use a native: `JAXE_COOP_TRACE=NAME,NAME,...` (names of
//! `natives.tsv`) logs each call's argument cells, and for the last cell,
//! read as a task type token, the hash of that type in the calling script
//! program. Off unless the variable is set; at most 32 hooks, added and removed while the game runs with the debug commands `hook` / `unhook` / `hooks`. An
//! argument the handler takes as a pointer (`a` in its params) is dumped too:
//! 0x60 bytes, and 0x40 bytes behind each pointer found in those.

use std::sync::RwLock;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use jaxe_abi::regs::{Before, Regs};

use crate::game::{peek_bytes, peek_u32, peek_u64, title_tls_block};
use crate::natives::NativeContext;

/// Calls logged per native, at most.
const MOST: u32 = 400;

struct Point {
    name: String,
    cells: usize,
    /// The cells that are pointers to the caller's memory.
    pointers: Vec<usize>,
    seen: AtomicU32,
    /// `@RVA`: a function of the title, not a native: logs its registers and what they point at.
    raw: bool,
    /// The hooked address.
    entry: usize,
}

/// Hook slots: one thunk each (t0..t31). A slot is taken by `add` and freed by `remove`,
/// both at start (`JAXE_COOP_TRACE`) and while the game runs (debug `hook` / `unhook`).
const SLOTS_N: usize = 32;
#[allow(clippy::declare_interior_mutable_const)]
const FREE: RwLock<Option<Point>> = RwLock::new(None);
static SLOTS: [RwLock<Option<Point>>; SLOTS_N] = [FREE; SLOTS_N];
static HOOKS: [Before; SLOTS_N] = [
    t0, t1, t2, t3, t4, t5, t6, t7, t8, t9, t10, t11, t12, t13, t14, t15, t16, t17, t18, t19, t20,
    t21, t22, t23, t24, t25, t26, t27, t28, t29, t30, t31,
];
static BASE: AtomicUsize = AtomicUsize::new(0);
static END: AtomicUsize = AtomicUsize::new(0);

/// Hooks the handlers of the natives named in `JAXE_COOP_TRACE`.
///
/// # Safety
/// As `game::install`: the title is mapped at `base` and none of its code runs yet.
pub unsafe fn install(base: usize, end: usize, all: &Natives) {
    BASE.store(base, Ordering::Relaxed);
    END.store(end, Ordering::Relaxed);
    let Ok(names) = std::env::var("JAXE_COOP_TRACE") else {
        return;
    };
    for name in names.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        // SAFETY: the caller's promise.
        match unsafe { add(name, all) } {
            Ok(said) => tracing::info!("coop: trace: {said}"),
            Err(e) => tracing::warn!("coop: trace: {name}: {e}"),
        }
    }
}

/// The natives by name: (hash, rva, params, namespace).
pub type Natives = std::collections::HashMap<String, (u64, u32, String, String)>;

/// Where `spec` is: `@RVA` (any function of the title) or a native's name.
fn resolve(spec: &str, all: &Natives) -> Result<(usize, Option<String>), String> {
    let base = BASE.load(Ordering::Relaxed);
    if base == 0 {
        return Err("the title is not mapped yet".into());
    }
    if let Some(hex) = spec.strip_prefix('@') {
        let rva = usize::from_str_radix(hex.trim_start_matches("0x"), 16)
            .map_err(|_| "@RVA in hex".to_owned())?;
        let entry = base + rva;
        if entry >= END.load(Ordering::Relaxed) {
            return Err("outside the title".into());
        }
        return Ok((entry, None));
    }
    let (_, rva, params, _) = all.get(spec).ok_or("not in natives.tsv")?;
    Ok((base + *rva as usize, Some(params.clone())))
}

/// Hooks `spec` (`@RVA` or a native's name) and logs its calls.
///
/// # Safety
/// The title is mapped and its code is the build the table is for.
pub unsafe fn add(spec: &str, all: &Natives) -> Result<String, String> {
    let (entry, params) = resolve(spec, all)?;
    if SLOTS.iter().any(|s| {
        s.read()
            .ok()
            .is_some_and(|p| p.as_ref().is_some_and(|p| p.entry == entry))
    }) {
        return Err("already hooked".into());
    }
    let (mut cells, mut pointers) = (0usize, Vec::new());
    for c in params.as_deref().unwrap_or("").chars() {
        if c == 'a' {
            pointers.push(cells);
        }
        cells += if c == 'e' || c == 'v' { 2 } else { 1 };
    }
    let i = SLOTS
        .iter()
        .position(|s| s.read().ok().is_some_and(|p| p.is_none()))
        .ok_or(format!("all {SLOTS_N} hooks in use"))?;
    let point = Point {
        name: spec.to_owned(),
        cells: cells.min(16),
        pointers,
        seen: AtomicU32::new(0),
        raw: params.is_none(),
        entry,
    };
    *SLOTS[i].write().map_err(|_| "poisoned")? = Some(point);
    // SAFETY: the caller's promise; with no prologue given, `hook_entry` takes the first
    // instructions it can move (and refuses, writing nothing, if there are none).
    if let Err(e) = unsafe { crate::host::hook_entry(entry, &[], HOOKS[i]) } {
        *SLOTS[i].write().map_err(|_| "poisoned")? = None;
        return Err(e);
    }
    Ok(format!(
        "watching {spec} at title+{:#x} (hook {i})",
        entry - BASE.load(Ordering::Relaxed)
    ))
}

/// Unhooks `spec`, or every hook with `*`.
pub fn remove(spec: &str, all: &Natives) -> Result<String, String> {
    let entry = if spec == "*" {
        None
    } else {
        Some(resolve(spec, all)?.0)
    };
    let mut gone = Vec::new();
    for slot in &SLOTS {
        let Ok(mut p) = slot.write() else { continue };
        if let Some(point) = p.as_ref().filter(|p| entry.is_none_or(|e| e == p.entry)) {
            crate::host::unhook(point.entry);
            gone.push(point.name.clone());
            *p = None;
        }
    }
    if gone.is_empty() {
        Err("not hooked".into())
    } else {
        Ok(format!("unhooked {}", gone.join(", ")))
    }
}

/// The hooks in place, with how many calls each has seen.
pub fn list() -> String {
    let rows: Vec<String> = SLOTS
        .iter()
        .enumerate()
        .filter_map(|(i, s)| {
            s.read()
                .ok()?
                .as_ref()
                .map(|p| format!("{i}: {} ({} calls)", p.name, p.seen.load(Ordering::Relaxed)))
        })
        .collect();
    if rows.is_empty() {
        "no hooks".into()
    } else {
        rows.join(" | ")
    }
}

/// The hash of the type `token` names in the script program of this thread.
fn type_hash(token: u32) -> Option<u64> {
    let block = title_tls_block()?;
    let context = peek_u64(block + 0x1478).filter(|&c| c != 0)? as usize;
    let vtable = peek_u64(context)? as usize;
    let getter = peek_u64(vtable + 0x20)? as usize;
    if !(BASE.load(Ordering::Relaxed)..END.load(Ordering::Relaxed)).contains(&getter) {
        return None;
    }
    // SAFETY: the title's own virtual call on its own object, on its own script thread.
    let program = unsafe {
        let getter: unsafe extern "C" fn(usize) -> usize = std::mem::transmute(getter);
        getter(context)
    };
    if program == 0 {
        return None;
    }
    let count = peek_u32(program + 0x144)?;
    let ranges = peek_u64(program + 0x148)? as usize;
    for i in 0..count.min(64) as usize {
        let mut entry = [0u8; 24];
        if !peek_bytes(ranges + i * 24, &mut entry) {
            continue;
        }
        let module = u64::from_le_bytes(entry[0..8].try_into().ok()?) as usize;
        let first = u32::from_le_bytes(entry[16..20].try_into().ok()?);
        let end = u32::from_le_bytes(entry[20..24].try_into().ok()?);
        if (first..end).contains(&token) {
            let types = peek_u64(module + 0x30)? as usize;
            return peek_u64(types + (token - first) as usize * 136 + 0x10);
        }
    }
    None
}

/// `len` bytes at `at` as 8-byte words, when `at` looks like a pointer and can be read.
fn dump(at: usize, len: usize) -> Option<Vec<u64>> {
    if !(0x10000..0x7FFF_FFFF_0000).contains(&at) || at % 8 != 0 {
        return None;
    }
    let mut bytes = vec![0u8; len];
    peek_bytes(at, &mut bytes).then(|| {
        bytes
            .chunks(8)
            .map(|c| u64::from_le_bytes(c.try_into().unwrap_or([0; 8])))
            .collect()
    })
}

fn seen(i: usize, regs: *mut Regs) {
    let Ok(guard) = SLOTS[i].try_read() else {
        return;
    };
    let Some(point) = guard.as_ref() else { return };
    let n = point.seen.fetch_add(1, Ordering::Relaxed);
    if n >= MOST {
        return;
    }
    if point.raw {
        // SAFETY: the thunk's saved registers.
        let r = unsafe { &*regs };
        let base = BASE.load(Ordering::Relaxed);
        let from = r.ret.wrapping_sub(base as u64);
        tracing::info!(
            "coop: trace: {} #{n} from title+{from:#x} rcx {:#x} rdx {:#x} r8 {:#x} r9 {:#x}",
            point.name,
            r.rcx,
            r.rdx,
            r.r8,
            r.r9
        );
        for (reg, at) in [("rcx", r.rcx), ("rdx", r.rdx), ("r8", r.r8)] {
            if let Some(words) = dump(at as usize, 0xC0) {
                tracing::info!("coop: trace: {} #{n} {reg} -> {words:x?}", point.name);
            }
        }
        return;
    }
    // SAFETY: the thunk's saved registers; rcx is the native's context.
    let ctx = unsafe { (*regs).rcx } as *const NativeContext;
    if ctx.is_null() {
        return;
    }
    // SAFETY: the context the title's script VM passes its natives.
    let (args, argc) = unsafe { ((*ctx).args as usize, (*ctx).argc) };
    if argc < 0 {
        return;
    }
    let cells: Vec<u64> = (0..point.cells)
        .map(|k| peek_u64(args + k * 8).unwrap_or(0))
        .collect();
    let last = cells.last().copied().unwrap_or(0) as u32;
    let hash = if last < 0x8000_0000 {
        type_hash(last)
    } else {
        None
    };
    tracing::info!(
        "coop: trace: {} #{n} argc {argc} cells {cells:x?} last cell as a type token: {}",
        point.name,
        hash.map_or("none".to_owned(), |h| format!("{h:#018x}"))
    );
    for &k in &point.pointers {
        let Some(&at) = cells.get(k) else { continue };
        let Some(words) = dump(at as usize, 0x60) else {
            continue;
        };
        tracing::info!(
            "coop: trace: {} #{n} cell {k} -> {at:#x}: {words:x?}",
            point.name
        );
        for (i, &w) in words.iter().enumerate() {
            if let Some(inner) = dump(w as usize, 0x40) {
                let mut text = [0u8; 0x40];
                let printable = peek_bytes(w as usize, &mut text)
                    .then(|| {
                        text.iter()
                            .take_while(|&&b| (0x20..0x7f).contains(&b))
                            .map(|&b| b as char)
                            .collect::<String>()
                    })
                    .unwrap_or_default();
                tracing::info!(
                    "coop: trace: {} #{n}   +{:#x} -> {w:#x}: {inner:x?} text {printable:?}",
                    point.name,
                    i * 8
                );
            }
        }
    }
}

macro_rules! hooks {
    ($($name:ident $i:literal),*) => {$(
        unsafe extern "C" fn $name(regs: *mut Regs) {
            let _ = std::panic::catch_unwind(|| seen($i, regs));
        }
    )*};
}
hooks!(t0 0, t1 1, t2 2, t3 3, t4 4, t5 5, t6 6, t7 7, t8 8, t9 9, t10 10, t11 11, t12 12, t13 13, t14 14, t15 15,
       t16 16, t17 17, t18 18, t19 19, t20 20, t21 21, t22 22, t23 23, t24 24, t25 25, t26 26, t27 27, t28 28, t29 29, t30 30, t31 31);
