//! Compact immutable RX 6000 prebuilds in two phases. Both the build and
//! the compact copy must have executed, completed and ceased to be replayable.
//! The original remains visible until then, including to newly recorded TLASes.
use super::*;
use std::collections::VecDeque;
use std::sync::Weak;

const MAX_PENDING: usize = 4096;
const MAX_BATCH: u64 = 4 << 20;
const MAX_DUPLICATE: u64 = 16 << 20;
static REPORTED: AtomicBool = AtomicBool::new(false);

pub(super) fn prepare(j: &mut Job) {
    if eligible(j) {
        j.shrink = true;
        j.flags |= ALLOW_COMPACTION;
    }
}

fn eligible(j: &Job) -> bool {
    !j.top
        && j.count != 0
        && j.flags & (PERFORM_UPDATE | ALLOW_UPDATE | ALLOW_COMPACTION) == 0
        && j.posts.is_empty()
        && j.block.is_none()
}

pub(super) struct Candidate {
    name: u64,
    source: Weak<Lease>,
    slot: (Arc<PostBuild>, u32),
}

impl Candidate {
    pub(super) fn new(name: u64, source: &Arc<Lease>, slot: (Arc<PostBuild>, u32)) -> Self {
        Self {
            name,
            source: Arc::downgrade(source),
            slot,
        }
    }
}

#[derive(Clone)]
struct Fence {
    last: Arc<AtomicU64>,
    recording: Weak<()>,
}

impl Fence {
    fn new(l: &HostList) -> Self {
        let alive = Arc::new(());
        let recording = Arc::downgrade(&alive);
        let last = Arc::new(AtomicU64::new(0));
        let stamp = last.clone();
        l.defer_host(move || {
            let _keep = &alive;
            stamp.fetch_max(crate::host::started(), Ordering::Release);
        });
        Self { last, recording }
    }

    // None means pending. Some(false) is a discarded list.
    fn ready(&self, finished: u64) -> Option<bool> {
        if self.recording.upgrade().is_some() {
            return None;
        }
        let n = self.last.load(Ordering::Acquire);
        (n <= finished).then_some(n != 0)
    }
}

struct Pending {
    name: u64,
    source: Weak<Lease>,
    target: Arc<Lease>,
    bytes: u64,
    fence: Fence,
}

static BUILDS: Mutex<VecDeque<(Fence, Candidate)>> = Mutex::new(VecDeque::new());
static COPIES: Mutex<Vec<Pending>> = Mutex::new(Vec::new());
static FRAME: AtomicU64 = AtomicU64::new(u64::MAX);

pub(super) fn enqueue(l: &HostList, candidates: Vec<Candidate>) {
    let fence = Fence::new(l);
    let mut q = BUILDS.lock().unwrap_or_else(|e| e.into_inner());
    let room = MAX_PENDING.saturating_sub(q.len());
    q.extend(
        candidates
            .into_iter()
            .take(room)
            .map(|c| (fence.clone(), c)),
    );
}

fn matches_source<T>(current: Option<&Arc<T>>, expected: &Weak<T>) -> bool {
    current.is_some_and(|s| std::ptr::eq(Arc::as_ptr(s), expected.as_ptr()))
}

fn publish(p: &Pending) {
    let mut table = map();
    let Some(s) = table.as_mut().and_then(|m| m.get_mut(&p.name)) else {
        return;
    };
    if !matches_source(s.lease.as_ref(), &p.source) || s.top || s.size <= p.bytes {
        return;
    }
    // Existing top levels keep their leases. Only subsequent instance
    // tables resolve the new address. The position range is unchanged.
    let saved = s.size - p.bytes;
    s.size = p.bytes;
    s.gpu = p.target.gpu;
    s.resource = p.target.resource.clone();
    s.lease = Some(p.target.clone());
    BOTTOMS.fetch_add(1, Ordering::Relaxed);
    drop(table);
    if !REPORTED.swap(true, Ordering::Relaxed) {
        tracing::info!(
            saved,
            "RX 6000 first compact prebuilt structure published (bytes reduced)"
        );
    }
}

fn useful(full: u64, compact: u64, room: u64) -> bool {
    full <= MAX_BATCH && compact > 0 && compact <= room && full.saturating_sub(compact) >= 4096
}

pub(super) fn step(l: &HostList, cmd: &ID3D12GraphicsCommandList4) {
    let frame = crate::frame::current();
    if FRAME.load(Ordering::Relaxed) == frame || FRAME.swap(frame, Ordering::Relaxed) == frame {
        return;
    }
    let finished = crate::host::finished();
    let mut copies = COPIES.lock().unwrap_or_else(|e| e.into_inner());
    copies.retain(|p| match p.fence.ready(finished) {
        None => true,
        Some(ran) => {
            if ran {
                publish(p);
            }
            false
        }
    });
    let pending: u64 = copies.iter().map(|p| p.target.len).sum();
    let mut room = MAX_BATCH.min(MAX_DUPLICATE.saturating_sub(pending));
    if crate::cardmem::room().1.is_some_and(|n| n < 32 << 20) {
        // Release private readback references and allow in-place rebuilds.
        // Submitted lists independently hold their own post-build buffers.
        BUILDS.lock().unwrap_or_else(|e| e.into_inner()).clear();
        return;
    }
    if room < 4096 {
        return;
    }
    let mut work = Vec::new();
    {
        let mut builds = BUILDS.lock().unwrap_or_else(|e| e.into_inner());
        for _ in 0..builds.len().min(96) {
            let Some((fence, c)) = builds.pop_front() else {
                break;
            };
            match fence.ready(finished) {
                None => builds.push_back((fence, c)),
                Some(true) => work.push(c),
                Some(false) => {}
            }
            if work.len() == 24 {
                break;
            }
        }
    }
    let mut fence = None;
    for c in work {
        let Some(old) = c.source.upgrade() else {
            continue;
        };
        let bytes = Structure::qword(&c.slot);
        if !useful(old.len, bytes, room) {
            continue;
        }
        let current = map();
        let lease = current
            .as_ref()
            .and_then(|m| m.get(&c.name))
            .and_then(|s| s.lease.as_ref());
        if !matches_source(lease, &c.source) {
            continue;
        }
        drop(current);
        let Some(new) = Lease::take(bytes).map(Arc::new) else {
            break;
        };
        let stamp = fence.get_or_insert_with(|| {
            l.note_gpu_work();
            // SAFETY: the command list is recording and supports ray tracing.
            unsafe { cmd.ResourceBarrier(&[uav_barrier()]) };
            Fence::new(l)
        });
        room -= new.len;
        l.hold(Box::new(old.clone()));
        l.hold(Box::new(new.clone()));
        // SAFETY: the completed immutable build supplied this size. The
        // list retains both non-overlapping ranges throughout every replay.
        unsafe {
            cmd.CopyRaytracingAccelerationStructure(
                new.gpu,
                old.gpu,
                D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT,
            );
        }
        copies.push(Pending {
            name: c.name,
            source: c.source,
            target: new,
            bytes,
            fence: stamp.clone(),
        });
    }
    if fence.is_some() {
        // SAFETY: the compact writes above precede all later readers.
        unsafe { cmd.ResourceBarrier(&[uav_barrier()]) };
    }
}

#[test]
fn abandoned_replayed_and_replaced_structures_are_never_published_early() {
    let owner = Arc::new(());
    let f = Fence {
        recording: Arc::downgrade(&owner),
        last: Arc::new(AtomicU64::new(0)),
    };
    assert_eq!(f.ready(10), None);
    drop(owner);
    assert_eq!(f.ready(10), Some(false));
    f.last.store(12, Ordering::Release);
    assert_eq!(f.ready(11), None);
    assert_eq!(f.ready(12), Some(true));
    let old = Arc::new(1);
    let id = Arc::downgrade(&old);
    assert!(matches_source(Some(&old), &id));
    assert!(!matches_source(Some(&Arc::new(1)), &id));
    assert!(!matches_source(None, &id));
    assert!(useful(16384, 8192, 8192));
    for size in [0, 8193, u64::MAX] {
        assert!(!useful(16384, size, 8192));
    }
    let mut job = static_job();
    assert!(eligible(&job));
    let mut same = static_job();
    prepare(&mut same);
    prepare(&mut job);
    assert!(duplicate_static(&job, &same));
    job = static_job();
    for flag in [ALLOW_UPDATE, PERFORM_UPDATE, ALLOW_COMPACTION] {
        job.flags = flag;
        assert!(!eligible(&job));
    }
    job.flags = 0;
    job.top = true;
    assert!(!eligible(&job));
}

#[test]
#[ignore = "isolated D3D12 ray tracing adapter"]
fn immutable_build_moves_after_both_lists_retire_and_old_table_keeps_original() {
    let host = host().unwrap();
    let ready = make_ready().unwrap();
    let mut job = static_job();
    let dest = job.dest;
    let mut points = Vec::<f32>::new();
    for i in 0..4096 {
        let x = (i % 64) as f32;
        let y = (i / 64) as f32;
        points.extend([x, y, 0., x + 0.5, y, 0., x, y + 0.5, 0.]);
    }
    let (vertices, data) = host
        .upload_buffer(crate::hostmem::Pool::RayTracing, (points.len() * 4) as u64)
        .unwrap();
    // SAFETY: fresh upload of exactly the input length, held until execute returns.
    unsafe {
        std::ptr::copy_nonoverlapping(points.as_ptr(), data.cast(), points.len());
        let t = &mut job.geometries[0].Anonymous.Triangles;
        t.VertexCount = (points.len() / 3) as u32;
        t.VertexFormat = DXGI_FORMAT_R32G32B32_FLOAT;
        t.VertexBuffer.StartAddress = vertices.GetGPUVirtualAddress();
        t.VertexBuffer.StrideInBytes = 12;
    }
    assert!(eligible(&job));
    prepare(&mut job);
    assert!(job.shrink && job.flags & ALLOW_COMPACTION != 0);
    size_job(&ready, &mut job);
    let list = host.new_list().unwrap();
    record_jobs(&ready, &list, vec![job], true);
    list.close();
    host.execute(&[&list]);
    let old = map().as_ref().unwrap()[&dest].lease.clone().unwrap();
    let old_table = live();
    let run = || {
        FRAME.store(u64::MAX, Ordering::Relaxed);
        let copy = host.new_list().unwrap();
        step(&copy, &copy.list.cast().unwrap());
        copy.close();
        host.execute(&[&copy]);
        copy
    };
    drop(run());
    assert!(COPIES.lock().unwrap().is_empty());
    drop(list);
    let copy = run();
    assert_eq!(COPIES.lock().unwrap().len(), 1);
    assert_eq!(map().as_ref().unwrap()[&dest].gpu, old.gpu);
    drop(copy);
    drop(run());
    let new = map().as_ref().unwrap()[&dest].lease.clone().unwrap();
    eprintln!("BLAS {} -> {} bytes", old.len, new.len);
    assert_ne!(old.gpu, new.gpu);
    assert!(new.len < old.len);
    assert!(!Arc::ptr_eq(&old_table, &live()));
    assert!(Arc::strong_count(&old) >= 2);
    // SAFETY: device health query after the synchronous submissions.
    unsafe { ready.device.GetDeviceRemovedReason() }.unwrap();
    gone(map().as_mut().unwrap(), dest);
}
