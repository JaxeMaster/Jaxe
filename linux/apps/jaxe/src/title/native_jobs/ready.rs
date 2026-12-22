mod worker;

pub(super) use worker::{identify, objects};

use std::arch::x86_64::{_MM_HINT_T0, _mm_prefetch};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicPtr, AtomicU16, AtomicU32, Ordering};

use jaxe_loader::replace::{Entry, ReplaceError, replace_all};

const SLOTS: usize = 2048;
const GROUP: usize = 1024;
const BATCH: usize = 16;
const SIM_WORKERS: u32 = 8;
const RENDER_WORKERS: u32 = 5;

#[repr(C)]
struct Ring {
    tail: AtomicU32,
    head: AtomicU32,
    turns: [AtomicU32; SLOTS],
    jobs: [*mut Job; SLOTS],
}

#[repr(C)]
struct Job {
    run: usize,
    pending: AtomicU16,
    successors: u8,
    queue: u8,
    priority: u8,
    weight: u8,
}

#[repr(C)]
struct Queue {
    workers: usize,
    rings: *mut Ring,
    index: u32,
    count: u32,
    highest: u32,
    weight: AtomicU32,
    running: AtomicU32,
    helpers: AtomicPtr<Queue>,
    source: AtomicPtr<Queue>,
}

const _: () = {
    assert!(size_of::<Job>() == 16);
    assert!(size_of::<Ring>() == 0x6008);
    assert!(std::mem::offset_of!(Ring, jobs) == 0x2008);
    assert!(std::mem::offset_of!(Queue, weight) == 0x1c);
    assert!(std::mem::offset_of!(Queue, helpers) == 0x28);
    assert!(std::mem::offset_of!(Queue, source) == 0x30);
    assert!(std::mem::offset_of!(Job, priority) == 0xc);
};

impl Ring {
    #[inline(always)]
    unsafe fn push(ring: *mut Self, mut jobs: *const *mut Job, mut count: usize) {
        unsafe {
            let tail = &(*ring).tail;
            while count != 0 {
                let pos = tail.load(Ordering::Relaxed);
                let slot = pos as usize & (SLOTS - 1);
                let mut n = 0;
                while n < count.min(SLOTS - slot)
                    && (*ring).turns[slot + n].load(Ordering::Acquire) == pos.wrapping_add(n as u32)
                {
                    n += 1;
                }
                if n == 0 {
                    std::hint::spin_loop();
                    continue;
                }
                if tail
                    .compare_exchange_weak(
                        pos,
                        pos.wrapping_add(n as u32),
                        Ordering::Relaxed,
                        Ordering::Relaxed,
                    )
                    .is_err()
                {
                    continue;
                }
                for i in 0..n {
                    (*ring).jobs[slot + i] = jobs.add(i).read();
                    (*ring).turns[slot + i]
                        .store(pos.wrapping_add(i as u32 + 1), Ordering::Release);
                }
                jobs = jobs.add(n);
                count -= n;
            }
        }
    }
}

type Wake = unsafe extern "win64" fn(*mut Queue, u32);

struct Signals {
    base: usize,
    split: bool,
    queue: Wake,
    workers: Wake,
}

static SIGNALS: OnceLock<Signals> = OnceLock::new();

fn split_workers() -> bool {
    use jaxe_linux::cpu::{self, Why};
    let plan = jaxe_gpu::topology::plan();
    let (Why::Domains { .. }, Some(sim), Some(render)) = (plan.why, plan.sim, plan.render) else {
        return false;
    };
    let host = &cpu::host().0;
    sim.and(&render).is_empty() && host.cores_in(&sim) == 8 && host.cores_in(&render) >= 8
}

unsafe fn backlog(queue: *mut Queue, limit: u32) -> u32 {
    unsafe {
        let mut ready = 0;
        for priority in (0..=(*queue).highest as i32).rev() {
            let ring = (*queue).rings.add(priority as usize);
            let tail = (*ring).tail.load(Ordering::Relaxed);
            let head = (*ring).head.load(Ordering::Relaxed);
            let n = tail.wrapping_sub(head);
            if n <= SLOTS as u32 {
                ready += n;
            }
            ready += worker::waiting(queue, priority as usize);
            if ready >= limit {
                return limit;
            }
        }
        ready
    }
}

unsafe extern "win64" fn wake(queue: *mut Queue, weight: u32) {
    unsafe {
        let signal = SIGNALS.get().unwrap().workers;
        let wanted = weight.wrapping_add(15) >> 4;
        let count = (*queue).count;
        let sim = (*queue).index == 0 && count == SIM_WORKERS;
        let queued = (sim && wanted < count).then(|| backlog(queue, count + RENDER_WORKERS));
        let active = wanted.max(queued.unwrap_or(0).min(count));
        signal(queue, active);
        if active < count {
            return;
        }
        let helpers = (*queue).helpers.load(Ordering::Acquire);
        if helpers.is_null() {
            return;
        }
        let mut overflow = active - count;
        if sim
            && overflow < (*helpers).count
            && (*helpers).index == 1
            && (*helpers).count == RENDER_WORKERS
            && (*helpers).source.load(Ordering::Acquire) == queue
            && (*helpers).weight.load(Ordering::Acquire) == 0
        {
            let pending = queued.unwrap_or_else(|| backlog(queue, count + (*helpers).count));
            let spare = pending.saturating_sub(count);
            let extra = if wanted >= count {
                pending.min(2).max(spare)
            } else {
                spare
            };
            overflow = overflow.max(extra);
        }
        if overflow != 0 {
            signal(helpers, overflow);
        }
    }
}

unsafe extern "win64" fn publish(queue: *mut Queue, jobs: *const *mut Job, count: u32) {
    unsafe {
        if jaxe_probe::attached() && !jaxe_probe::bare() {
            for i in 0..count as usize {
                worker::ready(jobs.add(i).read());
            }
        }
        if count == 1 {
            let job = jobs.read();
            let weight = (*job).weight as u32;
            worker::single(queue, job);
            let old = (*queue).weight.fetch_add(weight, Ordering::SeqCst);
            (SIGNALS.get().unwrap().queue)(queue, old.wrapping_add(weight));
            return;
        }
        let mut first = 0;
        loop {
            let end = (first + GROUP).min(count as usize);
            let mut weight = 0;
            while first < end {
                let job = jobs.add(first).read();
                let priority = (*job).priority;
                let ring = (*queue).rings.add(priority as usize);
                weight += (*job).weight as u32;
                if first + 1 == end || (*jobs.add(first + 1).read()).priority != priority {
                    Ring::push(ring, &raw const job, 1);
                    first += 1;
                    continue;
                }
                weight += (*jobs.add(first + 1).read()).weight as u32;
                let mut next = first + 2;
                while next < end.min(first + BATCH) {
                    let other = jobs.add(next).read();
                    if (*other).priority != priority {
                        break;
                    }
                    if next + 4 < end {
                        _mm_prefetch::<_MM_HINT_T0>(jobs.add(next + 4).read().cast());
                    }
                    weight += (*other).weight as u32;
                    next += 1;
                }
                Ring::push(ring, jobs.add(first), next - first);
                first = next;
            }
            let old = (*queue).weight.fetch_add(weight, Ordering::SeqCst);
            (SIGNALS.get().unwrap().queue)(queue, old.wrapping_add(weight));
            if first == count as usize {
                break;
            }
        }
    }
}

unsafe extern "win64" fn issue(rings: *mut Ring, job: *mut Job) {
    unsafe {
        if jaxe_probe::attached() && !jaxe_probe::bare() {
            worker::ready(job);
        }
        Ring::push(rings.add((*job).priority as usize), &raw const job, 1);
    }
}

unsafe extern "win64" fn publish_rows(queue: *mut Queue, rows: *mut u8, count: u32, stride: u32) {
    unsafe {
        if count == 1 {
            let job = rows.cast::<Job>();
            return publish(queue, &raw const job, 1);
        }
        let mut first = 0;
        let mut jobs = [std::ptr::null_mut::<Job>(); BATCH];
        let trace = jaxe_probe::attached() && !jaxe_probe::bare();
        let signals = SIGNALS.get().unwrap();
        loop {
            let end = (first + GROUP).min(count as usize);
            let mut weight = 0u32;
            while first < end {
                let mut n = 0;
                let mut priority = 0;
                while n < BATCH && first < end {
                    let job = rows
                        .add((first as u32).wrapping_mul(stride) as usize)
                        .cast::<Job>();
                    if n != 0 && priority != (*job).priority {
                        break;
                    }
                    if trace {
                        worker::ready(job);
                    }
                    priority = (*job).priority;
                    weight += (*job).weight as u32;
                    jobs[n] = job;
                    first += 1;
                    n += 1;
                }
                Ring::push((*queue).rings.add(priority as usize), jobs.as_ptr(), n);
            }
            let old = (*queue).weight.fetch_add(weight, Ordering::SeqCst);
            (signals.queue)(queue, old.wrapping_add(weight));
            if first == count as usize {
                break;
            }
        }
    }
}

pub(super) unsafe fn install(base: usize) -> Result<(), ReplaceError> {
    let at = base + 0x4da_4110;
    let body = unsafe { std::slice::from_raw_parts(at as *const u8, 0x1c6) };
    let consumer = unsafe { std::slice::from_raw_parts((base + 0x4d9_da50) as *const u8, 0x51) };
    if blake3::hash(body).to_hex().as_str()
        != "c8f6cb71c4f70406d2ebc68e9949ac118da8b9ba85bebd9230dfc86826f9f1a9"
        || blake3::hash(consumer).to_hex().as_str()
            != "83d59f8f5f5ffb9f8c7ae69c79705e3590716ba79b005ed7d4efc6cabe88160a"
    {
        tracing::warn!("job queue: keeping the title's publisher, queue instructions differ");
        return Ok(());
    }
    let signal = base + 0x4da_4200;
    let split = split_workers();
    let publisher = body[..16].to_vec();
    let dispatcher = body[0xf0..0x101].to_vec();
    let rows = unsafe { std::slice::from_raw_parts((base + 0x527_18e0) as *const u8, 0x92) };
    if blake3::hash(rows).to_hex().as_str()
        != "86d190d9a2aa8cc76db3748494a1e5b9787a3a38c6fede6d0d6c298afa5cc6b8"
    {
        tracing::warn!("job queue: keeping the title's worker, row instructions differ");
        return Ok(());
    }
    let rows = rows[..16].to_vec();
    let entries = [
        Entry {
            name: "publish_job_rows",
            at: base + 0x527_18e0,
            expected: &rows,
            with: publish_rows as *const () as usize,
        },
        Entry {
            name: "issue_ready_job",
            at: base + 0x4da_41a0,
            expected: &body[0x90..0x9e],
            with: issue as *const () as usize,
        },
        Entry {
            name: "publish_jobs",
            at,
            expected: &publisher,
            with: publish as *const () as usize,
        },
        Entry {
            name: "wake_helpers",
            at: signal,
            expected: &dispatcher,
            with: wake as *const () as usize,
        },
    ];
    let signals = Signals {
        base,
        split,
        queue: if split {
            wake
        } else {
            unsafe { std::mem::transmute::<usize, Wake>(signal) }
        },
        workers: unsafe { std::mem::transmute::<usize, Wake>(base + 0x4da_4240) },
    };
    if SIGNALS.set(signals).is_err() {
        return Ok(());
    }
    match unsafe { replace_all(&entries[..3 + usize::from(split)], &[]) } {
        Ok(_) => {
            tracing::info!(split, "job queue: publishing ready jobs by priority");
            unsafe { worker::install(base) }?;
        }
        Err(error @ ReplaceError::NotPutBack { .. }) => return Err(error),
        Err(error) => tracing::warn!(%error, "job queue: keeping the title's publisher"),
    }
    Ok(())
}
