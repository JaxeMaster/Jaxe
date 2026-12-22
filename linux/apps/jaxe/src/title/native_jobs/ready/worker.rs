use super::{Job, Queue, RENDER_WORKERS, Ring, SIGNALS, SLOTS};
use jaxe_loader::{
    near,
    replace::{ReplaceError, patch_group},
};
use std::cell::Cell;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};

const LOCAL: usize = 16;
const PRIORITIES: usize = 7;
const SINGLE: u32 = 1 << LOCAL;
static CONSUMER: AtomicBool = AtomicBool::new(false);

#[repr(align(64))]
struct Lanes {
    ready: AtomicU32,
    last_single: AtomicU32,
    jobs: [AtomicPtr<Job>; LOCAL + 1],
}

static LANES: [[Lanes; PRIORITIES]; 2] = [const {
    [const {
        Lanes {
            ready: AtomicU32::new(0),
            last_single: AtomicU32::new(u32::MAX),
            jobs: [const { AtomicPtr::new(ptr::null_mut()) }; LOCAL + 1],
        }
    }; PRIORITIES]
}; 2];

#[derive(Default, Clone, Copy)]
struct Trace {
    task: usize,
    family: usize,
    objects: u32,
    reused: u32,
}

thread_local! {
    static ACTIVE: Cell<Trace> = const { Cell::new(Trace { task: 0, family: 0, objects: 0, reused: 0 }) };
    static LOCAL_ID: Cell<usize> = const { Cell::new(LOCAL) };
}

#[inline(always)]
pub(in crate::title::native_jobs) fn identify(family: usize) {
    if jaxe_probe::attached() {
        let mut t = ACTIVE.get();
        t.family = family;
        ACTIVE.set(t);
    }
}

#[inline(always)]
pub(in crate::title::native_jobs) fn objects(count: u32, reused: u32) {
    if jaxe_probe::attached() {
        let mut t = ACTIVE.get();
        t.objects = t.objects.saturating_add(count);
        t.reused = t.reused.saturating_add(reused);
        ACTIVE.set(t);
    }
}

#[inline(always)]
pub(super) fn ready(job: *mut Job) {
    jaxe_probe::emit!(TaskReady {
        task: job.addr(),
        parent: ACTIVE.get().task
    });
}

impl Lanes {
    fn offer(&self, lane: usize, job: *mut Job) -> bool {
        let slot = &self.jobs[lane];
        if slot
            .compare_exchange(ptr::null_mut(), job, Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
        {
            return false;
        }
        self.ready.fetch_or(1 << lane, Ordering::Release);
        true
    }

    fn claim(&self, mut mask: u32) -> *mut Job {
        while mask != 0 {
            let i = mask.trailing_zeros();
            let bit = 1 << i;
            let prior = self.ready.fetch_and(!bit, Ordering::AcqRel);
            if prior & bit != 0 {
                return self.jobs[i as usize].swap(ptr::null_mut(), Ordering::Acquire);
            }
            mask = prior;
        }
        ptr::null_mut()
    }
}

impl Ring {
    #[inline(always)]
    unsafe fn pop(ring: *mut Ring) -> *mut Job {
        unsafe {
            let head = &(*ring).head;
            let mut pos = head.load(Ordering::Relaxed);
            loop {
                let slot = pos as usize & (SLOTS - 1);
                let turn = &(*ring).turns[slot];
                let next = pos.wrapping_add(1);
                let diff = turn.load(Ordering::Acquire).wrapping_sub(next) as i32;
                if diff < 0 {
                    return ptr::null_mut();
                }
                if diff > 0 {
                    pos = head.load(Ordering::Relaxed);
                    continue;
                }
                match head.compare_exchange_weak(pos, next, Ordering::Relaxed, Ordering::Relaxed) {
                    Ok(_) => {
                        let job = (*ring).jobs[slot];
                        turn.store(pos.wrapping_add(SLOTS as u32), Ordering::Release);
                        return job;
                    }
                    Err(new) => pos = new,
                }
            }
        }
    }
}

unsafe fn local(queue: *mut Queue, priority: usize) -> Option<&'static Lanes> {
    let s = SIGNALS.get()?;
    let index = queue.addr().wrapping_sub(s.base + 0x71b_fd00);
    if !s.split || index & 63 != 0 {
        return None;
    }
    LANES.get(index >> 6)?.get(priority)
}

pub(super) unsafe fn waiting(queue: *mut Queue, priority: usize) -> u32 {
    unsafe { local(queue, priority) }.map_or(0, |l| l.ready.load(Ordering::Relaxed).count_ones())
}

unsafe extern "win64" fn pop(queue: *mut Queue) -> *mut Job {
    unsafe {
        for priority in (0..=(*queue).highest as i32).rev() {
            let lanes = local(queue, priority as usize);
            let pending = lanes.map_or(0, |l| l.ready.load(Ordering::Acquire));
            if pending != 0 {
                let mine = pending & (SINGLE | (1 << LOCAL_ID.get()));
                if mine != 0 {
                    let job = lanes.unwrap().claim(mine);
                    if !job.is_null() {
                        jaxe_probe::total!("worker local continuations", 1);
                        return job;
                    }
                }
            }
            let job = Ring::pop((*queue).rings.add(priority as usize));
            if !job.is_null() {
                return job;
            }
            if pending != 0 {
                let job = lanes.unwrap().claim(pending);
                if !job.is_null() {
                    jaxe_probe::total!("worker stolen continuations", 1);
                    return job;
                }
            }
        }
        ptr::null_mut()
    }
}

unsafe fn higher(queue: *mut Queue, priority: u8) -> bool {
    unsafe {
        for i in (priority as i32 + 1..=(*queue).highest as i32).rev() {
            let ring = (*queue).rings.add(i as usize);
            if (*ring).tail.load(Ordering::Relaxed) != (*ring).head.load(Ordering::Relaxed)
                || local(queue, i as usize).is_some_and(|l| l.ready.load(Ordering::Relaxed) != 0)
            {
                return true;
            }
        }
        false
    }
}

unsafe fn family(job: *mut Job, base: usize) -> usize {
    unsafe {
        let run = (*job).run;
        let target = match run.wrapping_sub(base) {
            0x256_fa70 => {
                let group = job.cast::<u8>().add(0x18).cast::<*const u8>().read();
                group.add(0xb0).cast::<usize>().read()
            }
            0x257_0310 => {
                let group = job.cast::<u8>().add(0x18).cast::<*const u8>().read();
                let invoke = group.add(0x30).cast::<usize>().read();
                if invoke == base + 0x512_9810 {
                    group.add(group.align_offset(16) + 8).cast::<usize>().read()
                } else {
                    invoke
                }
            }
            0x257_05c0 => {
                let work = job.cast::<u8>().add(0x18).cast::<*const u8>().read();
                work.add(0x50).cast::<usize>().read()
            }
            0x48b_4670 if job.cast::<u8>().add(0x30).read() != 0 => {
                let callback = job
                    .cast::<u8>()
                    .add(0x20)
                    .cast::<*const *const usize>()
                    .read();
                callback.read().add(1).read()
            }
            0x4ea_a040 => job.cast::<u8>().sub(0x18).cast::<usize>().read(),
            _ => run,
        };
        target.wrapping_sub(base)
    }
}

pub(super) unsafe fn single(queue: *mut Queue, job: *mut Job) {
    unsafe {
        let priority = (*job).priority as usize;
        let ring = (*queue).rings.add(priority);
        if (*queue).index == 1 && CONSUMER.load(Ordering::Acquire) {
            let head = (*ring).head.load(Ordering::Relaxed);
            let depth = (*ring).tail.load(Ordering::Relaxed).wrapping_sub(head);
            if ((*queue).count..=SLOTS as u32).contains(&depth)
                && let Some(lanes) = local(queue, priority)
                && lanes.ready.load(Ordering::Relaxed) & SINGLE == 0
                && lanes.last_single.swap(head, Ordering::Relaxed) != head
                && lanes.offer(LOCAL, job)
            {
                jaxe_probe::total!("worker direct deliveries", 1);
                return;
            }
        }
        Ring::push(ring, &raw const job, 1);
    }
}

unsafe fn push(queue: *mut Queue, job: *mut Job, lane: usize) {
    unsafe {
        let priority = (*job).priority as usize;
        if lane < LOCAL && local(queue, priority).is_some_and(|l| l.offer(lane, job)) {
            return;
        }
        Ring::push((*queue).rings.add(priority), &raw const job, 1);
    }
}

#[cold]
fn bind_helper(lane: usize) {
    use jaxe_linux::cpu;
    let Some(render) = jaxe_gpu::topology::plan().render else {
        return;
    };
    if cpu::allowed() != render {
        return;
    }
    let mut cores = cpu::host()
        .0
        .cpus
        .iter()
        .filter_map(|c| {
            let siblings = c.siblings.and(&render);
            (siblings.first() == Some(c.id)).then_some((c.highest_perf, siblings))
        })
        .collect::<Vec<_>>();
    if cores.len() < RENDER_WORKERS as usize {
        return;
    }
    cores.sort_by_key(|&(perf, _)| std::cmp::Reverse(perf));
    let core = &cores[lane % RENDER_WORKERS as usize].1;
    if let Err(error) = cpu::pin_current(core) {
        tracing::debug!(%core, %error, "job queue: keeping the render worker on its group");
    }
}

unsafe extern "win64" fn execute(mut job: *mut Job, worker: *const u8, queues: *mut u8) {
    let signals = SIGNALS.get().unwrap();
    let trace = jaxe_probe::attached() && !jaxe_probe::bare();
    unsafe {
        let own = worker.add(8).cast::<*mut Queue>().read();
        let lane = (worker.add(0x20).cast::<u32>().read() as usize).min(LOCAL);
        if LOCAL_ID.replace(lane) == LOCAL && lane < LOCAL && signals.split {
            if own == queues.cast() {
                jaxe_linux::wait::enable_worker_handoffs();
            } else if own == queues.wrapping_add(64).cast() && (*own).count == RENDER_WORKERS
            {
                bind_helper(lane);
                jaxe_linux::wait::enable_worker_handoffs();
            }
        }
        loop {
            let queue = (*job).queue;
            let priority = (*job).priority;
            let weight = (*job).weight;
            let count = (*job).successors as usize;
            let mut children = std::mem::MaybeUninit::<[*mut Job; u8::MAX as usize]>::uninit();
            let dest = children.as_mut_ptr().cast::<*mut Job>();
            ptr::copy_nonoverlapping(job.add(1).cast::<*mut Job>(), dest, count);
            let children = std::slice::from_raw_parts(dest, count);
            for &child in children {
                std::arch::x86_64::_mm_prefetch::<{ std::arch::x86_64::_MM_HINT_T0 }>(child.cast());
            }
            let owner = queues.add(queue as usize * 64).cast::<Queue>();
            let (kind, began) = if trace {
                ACTIVE.set(Trace {
                    task: job.addr(),
                    ..Trace::default()
                });
                (family(job, signals.base), jaxe_probe::now())
            } else {
                (0, 0)
            };
            let run =
                std::mem::transmute::<usize, unsafe extern "win64" fn(*mut Job) -> u8>((*job).run);
            let done = run(job) != 0;
            if trace {
                let t = ACTIVE.take();
                jaxe_probe::emit!(TaskRun {
                    task: job.addr(),
                    family: if t.family == 0 { kind } else { t.family },
                    began,
                    queue,
                    priority,
                    done,
                    objects: t.objects,
                    reused: t.reused
                });
            }
            if !done {
                (*job).priority = (*job).priority.saturating_sub(1);
                if trace {
                    ready(job);
                }
                push(owner, job, LOCAL);
                return;
            }
            let mut delta = -(weight as i32);
            let mut forked = false;
            let mut best = ptr::null_mut::<Job>();
            let mut score = (0, 0, 0);
            for &child in children {
                if trace {
                    jaxe_probe::emit!(TaskEdge {
                        parent: job.addr(),
                        child: child.addr()
                    });
                }
                if (*child).pending.fetch_sub(1, Ordering::SeqCst) != 1 {
                    continue;
                }
                if trace {
                    jaxe_probe::emit!(TaskReady {
                        task: child.addr(),
                        parent: job.addr()
                    });
                }
                let cost = (*child).weight;
                if (*child).queue != queue {
                    let target = queues.add((*child).queue as usize * 64).cast::<Queue>();
                    single(target, child);
                    let old = (*target).weight.fetch_add(cost as u32, Ordering::SeqCst);
                    (signals.queue)(target, old.wrapping_add(cost as u32));
                    continue;
                }
                delta += cost as i32;
                let rank = ((*child).priority, (*child).successors, cost);
                let spill = if best.is_null() || rank > score {
                    score = rank;
                    std::mem::replace(&mut best, child)
                } else {
                    child
                };
                if !spill.is_null() {
                    forked = true;
                    push(owner, spill, if own == owner { lane } else { LOCAL });
                }
            }
            if !best.is_null() && higher(owner, score.0) {
                push(owner, best, LOCAL);
                best = ptr::null_mut();
            }
            let share = forked && signals.split && queue == 0;
            if delta != 0 {
                let old = (*owner).weight.fetch_add(delta as u32, Ordering::SeqCst);
                if delta > 0 || share {
                    (signals.queue)(owner, old.wrapping_add(delta as u32));
                }
            } else if share {
                (signals.queue)(owner, (*owner).weight.load(Ordering::Acquire));
            }
            if best.is_null() {
                return;
            }
            if trace {
                jaxe_probe::total!("worker chained successors", 1);
            }
            job = best;
        }
    }
}

pub(super) unsafe fn install(base: usize) -> Result<(), ReplaceError> {
    for (start, end, digest) in [
        (
            0x221_c246,
            0x221_c381,
            "b949eef701dd5c46aa65865496ac0c0dd6cbe79c9e7b7a0e7a563eae8def047d",
        ),
        (
            0x4d9_d9f0,
            0x4d9_daa1,
            "5fd5946abf7dbcfac8fa8852f32a30c7d95d1f8e935c24c7063a1118203da160",
        ),
    ] {
        let code = unsafe { std::slice::from_raw_parts((base + start) as *const u8, end - start) };
        if blake3::hash(code).to_hex().as_str() != digest {
            tracing::warn!("job queue: keeping the title's worker, instructions differ");
            return Ok(());
        }
    }
    let at = base + 0x221_c26d;
    let mut body = vec![
        0x48, 0x89, 0xd9, 0x48, 0x89, 0xf2, 0x4d, 0x89, 0xf8, 0x48, 0xb8,
    ];
    body.extend((execute as *const () as usize).to_le_bytes());
    body.extend([0xff, 0xd0, 0x31, 0xdb]);
    body.extend(near::jump(at + body.len(), base + 0x221_c254).unwrap());
    let take = near::absolute_jump(pop as *const () as usize);
    match unsafe {
        patch_group(
            "job_worker",
            [(at, body.as_slice()), (base + 0x4d9_d9f0, &take)],
        )
    } {
        Ok(()) => {
            CONSUMER.store(true, Ordering::Release);
            tracing::info!("job queue: chaining ready successors on the worker");
        }
        Err(error @ ReplaceError::NotPutBack { .. }) => return Err(error),
        Err(error) => tracing::warn!(%error, "job queue: keeping the title's worker"),
    }
    Ok(())
}
