//! A static rehydrate is reusable only while its original slab record is live.
//! A destination address alone is not an identity. Inspired by ReVIctory fc748cc.
use super::*;

// Attribute only the first rejected source in each candidate. The original
// aggregate counts candidates, not the number of sources or triangles.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SourceMiss {
    Mixed,
    PieceBusy,
    PieceMissing,
    PieceVertex,
    PieceOther,
    PieceUnuploaded,
    PieceWritten,
    PieceRefilled,
    PieceRange,
    Fed,
    Taken,
    Uploaded,
    Readback,
    Owned,
    Unwatched,
    GpuWritten,
    Pending,
}

#[cfg(feature = "bench")]
const REASONS: [&str; SourceMiss::Pending as usize + 1] = [
    "mixed", "piece_busy", "piece_missing", "piece_vertex", "piece_other",
    "piece_unuploaded", "piece_written", "piece_refilled", "piece_range",
    "fed", "taken", "uploaded", "readback", "owned", "unwatched", "gpu_written", "pending",
];
#[cfg(feature = "bench")]
static REJECTED: [AtomicU64; REASONS.len()] = [const { AtomicU64::new(0) }; REASONS.len()];
#[cfg(feature = "bench")]
static REJECTED_AFTER_FIRST: AtomicU64 = AtomicU64::new(0);

#[cfg(feature = "bench")]
pub(super) fn append_profile(counts: &mut String) {
    use std::fmt::Write;
    for (name, value) in REASONS.iter().zip(&REJECTED) {
        let _ = write!(counts, " rt_src_{name}={}", value.load(Ordering::Relaxed));
    }
    let _ = write!(counts, " rt_late_reject={}", REJECTED_AFTER_FIRST.load(Ordering::Relaxed));
}

pub(crate) fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    !cfg!(feature = "diagnostics")
        && crate::frame_work::enabled()
        && *ENABLED.get_or_init(|| jaxe_core::config::frame_feature("JAXE_STATIC_BLAS_REUSE"))
}

pub(super) fn epoch() -> Option<u64> {
    if !enabled() {
        return None;
    }
    crate::watch::static_epoch()
}

#[derive(PartialEq)]
struct Recipe {
    flags: u32,
    triangles: Vec<[u64; 8]>,
    decodes: Vec<(usize, (u64, u64), u32, bool)>,
    positions: Vec<(usize, (u64, u64), u32, u32)>,
    transforms: Vec<(usize, u64, [u32; 12])>,
    // IDs identify either individual static pieces or watched CPU shadows.
    placed: bool,
    // Allocation ID, title address, byte count. No resource ownership.
    sources: Vec<(u64, u64, u64)>,
}

pub(super) struct Built {
    recipe: Recipe,
    since: u64,
    pub(super) submitted: AtomicU64,
}

impl Recipe {
    fn capture(job: &Job, sources: Vec<(u64, u64, u64)>) -> Option<Self> {
        if job.top
            || job.flags & (PERFORM_UPDATE | ALLOW_UPDATE) != 0
            || !(1..=64).contains(&job.count)
            || job.count as usize != job.geometries.len()
            || !job.posts.is_empty()
            || sources.is_empty()
        {
            return None;
        }
        let mut triangles = Vec::with_capacity(job.geometries.len());
        for g in &job.geometries {
            if g.Type != D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES {
                return None;
            }
            // SAFETY: checked the active union variant. The transform matrix is
            // stored separately before place_transforms assigns a transient VA.
            let t = unsafe { g.Anonymous.Triangles };
            if t.Transform3x4 != 0 || t.VertexCount == 0 {
                return None;
            }
            triangles.push([
                g.Flags.0 as u64,
                t.IndexFormat.0 as u64,
                t.VertexFormat.0 as u64,
                t.IndexCount.into(),
                t.VertexCount.into(),
                t.IndexBuffer,
                t.VertexBuffer.StartAddress,
                t.VertexBuffer.StrideInBytes,
            ]);
        }
        Some(Self {
            flags: job.flags,
            triangles,
            sources,
            placed: false,
            decodes: job.decodes.clone(),
            positions: job.positions.clone(),
            transforms: job.transforms.clone(),
        })
    }
}

impl Built {
    fn reusable(
        &self,
        next: &Recipe,
        finished: u64,
        unchanged: impl FnOnce(u64, &[(u64, u64, u64)]) -> bool,
    ) -> bool {
        let submitted = self.submitted.load(Ordering::Acquire);
        let miss = if submitted == 0 || submitted > finished {
            &crate::work::STATIC_INFLIGHT
        } else if self.recipe != *next {
            &crate::work::STATIC_CHANGED
        } else if !next.placed && !unchanged(self.since, &next.sources) {
            &crate::work::STATIC_DIRTY
        } else {
            return true;
        };
        miss.fetch_add(1, Ordering::Relaxed);
        false
    }
}

pub(super) fn reuse_or_track(job: &mut Job, first: usize, since: u64) -> bool {
    let next = COPIES.with_borrow(|copies| {
        let src = &copies[first..];
        let placed = src.first().is_some_and(|(s, _, _)| s.pieces_buffer());
        // Most misses here are source rejections. Don't allocate a recipe's
        // source list before the first copy has a usable allocation identity.
        let mut sources = Vec::new();
        for (s, at, n) in src {
            let id = if placed != s.pieces_buffer() {
                Err(SourceMiss::Mixed)
            } else if placed {
                crate::pieces::static_input(*at, *n)
            } else {
                s.static_rt_source()
            };
            let id = match id {
                Ok(id) => id,
                Err(_reason) => {
                    #[cfg(feature = "bench")]
                    {
                        REJECTED[_reason as usize].fetch_add(1, Ordering::Relaxed);
                        if !sources.is_empty() {
                            REJECTED_AFTER_FIRST.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    crate::work::STATIC_SOURCE.fetch_add(1, Ordering::Relaxed);
                    return None;
                }
            };
            if sources.is_empty() {
                sources.reserve_exact(src.len());
            }
            sources.push((id, *at, *n));
        }
        let mut next = Recipe::capture(job, sources);
        if let Some(r) = &mut next {
            r.placed = placed;
        }
        if next.is_none() {
            crate::work::STATIC_INELIGIBLE.fetch_add(1, Ordering::Relaxed);
        }
        next
    });
    let Some(next) = next else { return false };
    crate::work::STATIC_CHECKS.fetch_add(1, Ordering::Relaxed);
    // Check under the destination map lock. Guard and journal contention fail
    // closed. Eviction, replacement and compaction discard the retained record.
    let hit = map()
        .as_ref()
        .and_then(|m| m.get(&job.dest))
        .filter(|s| !s.top && s.lease.is_some() && s.range.is_some())
        .and_then(|s| s.retained.as_ref())
        .map_or_else(
            || {
                crate::work::STATIC_COLD.fetch_add(1, Ordering::Relaxed);
                false
            },
            |s| {
                s.reusable(
                    &next,
                    crate::host::finished(),
                    crate::watch::static_unchanged,
                )
            },
        );
    if hit {
        COPIES.with_borrow_mut(|copies| copies.truncate(first));
        crate::work::STATIC_HITS.fetch_add(1, Ordering::Relaxed);
    } else {
        job.retained = Some(Arc::new(Built {
            recipe: next,
            since,
            submitted: AtomicU64::new(0),
        }));
    }
    hit
}

#[test]
fn normal_build_uses_the_default_unless_frame_work_or_reuse_is_disabled() {
    let expected = !cfg!(feature = "diagnostics")
        && crate::frame_work::enabled()
        && jaxe_core::config::frame_feature("JAXE_STATIC_BLAS_REUSE");
    assert_eq!(enabled(), expected);
    if !expected {
        assert!(epoch().is_none());
    }
}

#[test]
fn retained_recipe_needs_completion_and_unchanged_inputs() {
    let make = || Recipe {
        flags: 4,
        triangles: vec![[1; 8]],
        decodes: vec![],
        positions: vec![],
        transforms: vec![(0, 100, [0; 12])],
        sources: vec![(1, 200, 4096)],
        placed: false,
    };
    let built = Built {
        recipe: make(),
        since: 20,
        submitted: AtomicU64::new(0),
    };
    assert!(!built.reusable(&make(), 40, |_, _| true));
    built.submitted.store(42, Ordering::Release);
    assert!(!built.reusable(&make(), 41, |_, _| true));
    assert!(built.reusable(&make(), 42, |epoch, ranges| epoch == 20
        && ranges[0].2 == 4096));
    assert!(!built.reusable(&make(), 43, |_, _| false));
    let mut next = make();
    next.transforms[0].2[5] = 1;
    assert!(!built.reusable(&next, 43, |_, _| true));
    next = make();
    next.sources[0].0 += 1;
    assert!(!built.reusable(&next, 43, |_, _| true));
    built.submitted.store(44, Ordering::Release);
    assert!(!built.reusable(&make(), 43, |_, _| true));
}

#[test]
fn retained_recipe_excludes_updates_posts_and_incomplete_inputs() {
    let mut job = static_job();
    let capture = |j: &Job| Recipe::capture(j, vec![(3, 10, 128)]);
    assert!(capture(&job).is_none());
    job.geometries[0].Anonymous.Triangles.VertexCount = 3;
    assert!(Recipe::capture(&job, vec![]).is_none());
    let before = capture(&job).unwrap();
    job.geometries[0].Anonymous.Triangles.IndexBuffer = 123;
    assert!(before != capture(&job).unwrap());
    for flags in [PERFORM_UPDATE, ALLOW_UPDATE] {
        job.flags = flags;
        assert!(capture(&job).is_none());
    }
    job.flags = 0;
    job.top = true;
    assert!(capture(&job).is_none());
    job.top = false;
    job.posts.push(2);
    assert!(capture(&job).is_none());
}

#[test]
#[ignore = "isolated D3D12 ray tracing device with default frame settings"]
fn completed_blas_is_reused_until_a_piece_is_replaced_or_written() {
    let host = host().unwrap();
    let ready = make_ready().unwrap();
    let (vertices, data) = host
        .upload_buffer(crate::hostmem::Pool::RayTracing, 256)
        .unwrap();
    let triangle = [0f32, 0., 0., 1., 0., 0., 0., 1., 0.];
    let va = unsafe {
        std::ptr::copy_nonoverlapping(triangle.as_ptr(), data.cast(), triangle.len());
        vertices.GetGPUVirtualAddress()
    };
    let address = 0x10000;
    let source = Arc::new(crate::shadow::Shadow::pieces(vertices, address, 256));
    crate::pieces::test_static_piece(address, 7);
    assert_eq!(crate::pieces::static_input(address, 37), Err(SourceMiss::PieceRange));
    let attempt = || {
        let mut job = static_job();
        let t = unsafe { &mut job.geometries[0].Anonymous.Triangles };
        t.VertexCount = 3;
        t.VertexFormat = windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32G32B32_FLOAT;
        t.VertexBuffer.StartAddress = va;
        t.VertexBuffer.StrideInBytes = 12;
        COPIES.with_borrow_mut(|copies| copies.push((source.clone(), address, 36)));
        let hit = reuse_or_track(&mut job, 0, epoch().unwrap());
        COPIES.with_borrow_mut(|copies| {
            assert_eq!(copies.len(), usize::from(!hit));
            copies.clear();
        });
        (hit, job)
    };
    let (hit, mut first) = attempt();
    assert!(!hit && first.retained.is_some());
    let dest = first.dest;
    size_job(&ready, &mut first);
    let list = host.new_list().unwrap();
    list.note_gpu_work();
    record_jobs(&ready, &list, vec![first], true);
    assert!(!attempt().0);
    list.close();
    host.execute(&[&list]);
    unsafe { ready.device.GetDeviceRemovedReason() }.unwrap();
    assert!(attempt().0);
    crate::pieces::test_static_piece(address, 8);
    assert!(!attempt().0);
    crate::pieces::gpu_written(address, 36);
    let (hit, next) = attempt();
    assert!(!hit && next.retained.is_none());
    #[cfg(feature = "bench")]
    {
        let mut line = String::new();
        super::append_build_profile(&mut line);
        assert!(line.contains(" rt_src_piece_written=1 "), "{line}");
        assert!(line.contains(" rt_late_reject=0 "), "{line}");
        assert!(line.contains(" rt_blas_rehydrate=1 "), "{line}");
        assert!(line.contains(" rt_blas_refit=0 "), "{line}");
        assert_eq!(REJECTED.iter().map(|n| n.load(Ordering::Relaxed)).sum::<u64>(), 1);
    }
    gone(map().as_mut().unwrap(), dest);
}
