//! Adapter for the title's script constructor and interpreter. Interpreter
//! register conventions and handlers from the EngineHook authors (GPL-3.0-or-later).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use anyhow::{Context, Result, ensure};
use jaxe_game::hooks::{CallSite, ScriptSites};

use super::{PLAN, Plan, Selection, clock, data};

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

type Construct = extern "system" fn(*mut u8, usize) -> *mut u8;
type Update = extern "system" fn(u64) -> u64;

static CONSTRUCT: OnceLock<Construct> = OnceLock::new();
static TIMER: OnceLock<Timer> = OnceLock::new();

struct Timer {
    step: usize,
    update: Update,
    clock: Mutex<clock::Clock>,
}

extern "system" fn construct(program: *mut u8, context: usize) -> *mut u8 {
    // SAFETY: installed only for the verified constructor call. Its result
    // stays private until this call returns to the program store.
    unsafe {
        link(
            PLAN.get().unwrap(),
            *CONSTRUCT.get().unwrap(),
            program,
            context,
        )
    }
}

/// # Safety
/// The constructor must produce a valid program in the supplied object.
/// On success its code is contiguous and exclusively owned until return.
pub(super) unsafe fn link(
    plan: &Plan<'_>,
    original: Construct,
    program: *mut u8,
    context: usize,
) -> *mut u8 {
    let made = original(program, context);
    if made.is_null() || program.is_null() || made != program {
        return made;
    }
    // SAFETY: fixed program layout of the supported title, after construction.
    let script = unsafe { program.add(0x10).cast::<u32>().read_unaligned() };
    let entries = plan.find(script);
    if entries.is_empty() {
        return made;
    }
    // SAFETY: as above. Only borrow code for a known length.
    let (ptr, len) = unsafe {
        (
            program.add(0xe8).cast::<*mut u8>().read_unaligned(),
            program.add(0xf8).cast::<u32>().read_unaligned() as usize,
        )
    };
    let code = if !ptr.is_null() && len == entries[0].row.size {
        // SAFETY: the title has not published the newly constructed program.
        Some(unsafe { std::slice::from_raw_parts_mut(ptr, len) })
    } else {
        None
    };
    plan.apply(entries, code);
    made
}

extern "system" fn update(flag: u64) -> u64 {
    let timer = TIMER.get().unwrap();
    // SAFETY: read the title's published simulation step before script execution.
    let step = unsafe { (timer.step as *const f32).read_volatile() };
    clock::advance(&timer.clock, step);
    (timer.update)(flag)
}

static SHORT_NEXT: AtomicUsize = AtomicUsize::new(0);
static LONG_NEXT: AtomicUsize = AtomicUsize::new(0);

// Entered by an interpreter jump. The decoded operand at rsp+30h is a
// byte, hence bounded by VALUES. r13 points to the VM stack cursor.
// Only rax, rcx and flags are scratch. The short form pushes a full cell.
#[unsafe(naked)]
extern "system" fn short() {
    core::arch::naked_asm!(
        "movzx eax, byte ptr [rsp + 0x30]",
        "lea rcx, [rip + {values}]",
        "mov eax, dword ptr [rcx + rax*4]",
        "mov rcx, qword ptr [r13]",
        "mov qword ptr [rcx], rax",
        "add qword ptr [r13], 8",
        "jmp qword ptr [rip + {resume}]",
        values = sym clock::VALUES,
        resume = sym SHORT_NEXT,
    )
}

// A six-byte instruction writes the low 32 bits. Its verified continuation
// advances the cursor, so doing that here would push an extra cell.
#[unsafe(naked)]
extern "system" fn long() {
    core::arch::naked_asm!(
        "movzx eax, byte ptr [rsp + 0x30]",
        "lea rcx, [rip + {values}]",
        "mov eax, dword ptr [rcx + rax*4]",
        "mov rcx, qword ptr [r13]",
        "mov dword ptr [rcx], eax",
        "jmp qword ptr [rip + {resume}]",
        values = sym clock::VALUES,
        resume = sym LONG_NEXT,
    )
}

struct Image {
    base: usize,
    size: usize,
}

impl Image {
    fn contains(&self, rva: usize, n: usize) -> bool {
        rva.checked_add(n).is_some_and(|end| end <= self.size)
    }

    /// # Safety
    /// The listed spans in this known mapped image must be readable.
    unsafe fn matches(&self, (rva, bytes): (usize, &[u8])) -> bool {
        self.contains(rva, bytes.len())
            && unsafe {
                std::slice::from_raw_parts((self.base + rva) as *const u8, bytes.len()) == bytes
            }
    }

    unsafe fn callee(&self, site: CallSite) -> Option<usize> {
        if site.bytes[0] != 0xe8 || !unsafe { self.matches((site.rva, &site.bytes)) } {
            return None;
        }
        let delta = i32::from_le_bytes(site.bytes[1..].try_into().ok()?) as isize;
        let dest = (site.rva + 5).checked_add_signed(delta)?;
        self.contains(dest, 1).then_some(self.base + dest)
    }

    unsafe fn timing(&self, sites: ScriptSites) -> Option<usize> {
        let update = unsafe { self.callee(sites.update) }?;
        if !self.contains(sites.step, 4) || (self.base + sites.step) % 4 != 0 {
            return None;
        }
        for ((rva, bytes), target) in sites.references.into_iter().zip([sites.table, sites.step]) {
            let disp = bytes.last_chunk::<4>()?;
            if !unsafe { self.matches((rva, bytes)) }
                || (rva + bytes.len()).checked_add_signed(i32::from_le_bytes(*disp) as isize)
                    != Some(target)
            {
                return None;
            }
        }
        for load in sites.loads {
            let at = sites.table + load.index * 8;
            let expected = (self.base + load.original.0).to_le_bytes();
            // SAFETY: these are static probes for the selected image, checked before any write.
            if !unsafe {
                self.matches(load.original)
                    && self.matches(load.resume)
                    && self.matches((at, &expected))
            } {
                return None;
            }
        }
        Some(update)
    }
}

/// # Safety
/// The image identified by hash must be mapped and bound at base, with no
/// title threads running. An installation error must prevent startup.
pub(crate) unsafe fn install(hash: &str, base: usize, size: usize) -> Result<()> {
    let value = match std::env::var("JAXE_SCRIPT_FIXES") {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => "1".to_owned(),
        Err(std::env::VarError::NotUnicode(_)) => return Ok(()),
    };
    // SAFETY: inherited from the startup caller.
    unsafe { install_selected(hash, base, size, &value, jaxe_coop::on()) }
}

pub(super) unsafe fn install_selected(
    hash: &str,
    base: usize,
    size: usize,
    value: &str,
    coop: bool,
) -> Result<()> {
    let selected = match Selection::parse(value, coop) {
        Ok(Some(selection)) => selection,
        Ok(None) => return Ok(()),
        Err(error) => {
            tracing::warn!(%error, "gameplay scripts: disabled");
            return Ok(());
        }
    };
    let Some(sites) = jaxe_game::hooks::hooks(hash).and_then(|h| h.scripts) else {
        tracing::warn!("gameplay scripts: unsupported image");
        return Ok(());
    };
    let image = Image { base, size };
    let plan = Plan::new(data::ROWS, selected);
    // SAFETY: preflight all sites against the supported image while it is idle.
    let Some(link_target) = (unsafe { image.callee(sites.link) }) else {
        tracing::warn!("gameplay scripts: constructor mismatch, disabled");
        return Ok(());
    };
    let timing = if plan.timing {
        let Some(target) = (unsafe { image.timing(sites) }) else {
            tracing::warn!("gameplay scripts: interpreter mismatch, disabled");
            return Ok(());
        };
        Some(target)
    } else {
        None
    };

    // No script edit can run before its interpreter and clock are ready.
    // Once we begin installing, any writer failure propagates to run().
    let count = plan.entries.len();
    let audit = plan.audit;
    ensure!(
        PLAN.set(plan).is_ok(),
        "script corrections already installed"
    );
    // SAFETY: checked original call targets have these signatures. Nothing
    // executes in the mapped image until this whole function succeeds.
    unsafe {
        let ctor = std::mem::transmute::<usize, Construct>(link_target);
        ensure!(
            CONSTRUCT.set(ctor).is_ok(),
            "script constructor already installed"
        );
        if let Some(target) = timing {
            let timer = Timer {
                step: base + sites.step,
                update: std::mem::transmute::<usize, Update>(target),
                clock: clock::initialize(),
            };
            ensure!(TIMER.set(timer).is_ok(), "script clock already installed");
            SHORT_NEXT.store(base + sites.loads[0].resume.0, Ordering::Release);
            LONG_NEXT.store(base + sites.loads[1].resume.0, Ordering::Release);
            let handlers = [short as *const () as usize, long as *const () as usize];
            for (load, handler) in sites.loads.into_iter().zip(handlers) {
                jaxe_loader::patch(
                    base + sites.table + load.index * 8,
                    &(base + load.original.0).to_le_bytes(),
                    &handler.to_le_bytes(),
                )
                .context("installing the script clock operand")?;
            }
            jaxe_loader::call_site(
                base + sites.update.rva,
                &sites.update.bytes,
                update as *const () as usize,
            )
            .context("installing the script clock")?;
        }
        jaxe_loader::call_site(
            base + sites.link.rva,
            &sites.link.bytes,
            construct as *const () as usize,
        )
        .context("installing the script constructor")?;
    }
    tracing::info!(
        count,
        audit,
        timing = timing.is_some(),
        "gameplay scripts: installed"
    );
    Ok(())
}
