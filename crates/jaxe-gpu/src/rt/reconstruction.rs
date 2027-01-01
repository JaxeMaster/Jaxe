//! Preserve validated triangle layouts across standby. Never pin a title
//! mapping, a transform, or a stale GPU address. Reconstruction always
//! goes through geometry() with the current source ranges and a full build.
use super::*;

const LIMIT: usize = 256;
const MAX_GEOMETRIES_PER_JOB: u32 = 64;
type Template = (TriangleInputs, Described);
#[derive(Default)]
struct Stored {
    suspended: bool,
    shapes: Vec<Template>,
}

static TABLE: std::sync::Mutex<BTreeMap<u64, Stored>> = std::sync::Mutex::new(BTreeMap::new());

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::automatic(&ON, "JAXE_RETAIN_GEOMETRY") && standby_enabled()
}

fn table() -> std::sync::MutexGuard<'static, BTreeMap<u64, Stored>> {
    TABLE.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn suspend(dest: u64, top: bool) {
    if !enabled() {
        return;
    }
    let mut entries = table();
    if top {
        entries.remove(&dest);
    } else if let Some(entry) = entries.get_mut(&dest) {
        entry.suspended = true;
    }
}

pub(super) fn forget(from: u64, last: u64) {
    if enabled() {
        let mut entries = table();
        if from == last {
            entries.remove(&from);
        } else {
            entries.retain(|&key, _| key < from || key > last);
        }
    }
}

pub(super) struct Recipe {
    saved: Vec<Template>,
    current: Vec<Template>,
}

pub(super) fn begin(dest: u64, flags: u32, count: u32) -> Option<Recipe> {
    if !enabled() {
        return None;
    }
    let old = table().remove(&dest);
    if flags & ALLOW_UPDATE == 0 || count > MAX_GEOMETRIES_PER_JOB {
        return None;
    }
    let saved = old
        .filter(|r| r.suspended && r.shapes.len() == count as usize)
        .map_or_else(Vec::new, |r| r.shapes);
    Some(Recipe {
        saved,
        current: Vec::with_capacity(count as usize),
    })
}

impl Recipe {
    pub(super) fn describe(&mut self, input: TriangleInputs) -> Result<Described, Refusal> {
        let shape = TriangleInputs {
            transform: 0,
            ib: 0,
            vb: 0,
            ..input
        };
        let mut d = match self.saved.get(self.current.len()) {
            Some((prior, template)) if *prior == shape => *template,
            _ => describe_inputs(shape, 0)?,
        };
        self.current.push((shape, d));
        d.transform = input.transform;
        d.ib = input.ib;
        d.vb = input.vb;
        Ok(d)
    }

    pub(super) fn finish(self, dest: u64) {
        let mut entries = table();
        if entries.len() >= LIMIT {
            entries.pop_first();
        }
        entries.insert(
            dest,
            Stored {
                suspended: false,
                shapes: self.current,
            },
        );
    }
}

#[test]
fn suspended_shapes_rebind_addresses_and_reject_invalid_new_formats() {
    let input = TriangleInputs {
        vertex_format: 6,
        vertices: 3,
        stride_word: 12,
        vb: 128,
        ib: 12,
        transform: 7,
        ..Default::default()
    };
    let mut first = Recipe {
        saved: vec![],
        current: vec![],
    };
    first.describe(input).ok().unwrap();
    let (key, saved) = first.current[0];
    assert_eq!((key.vb, saved.vb, saved.ib, saved.transform), (0, 0, 0, 0));
    let mut next = Recipe {
        saved: first.current,
        current: vec![],
    };
    let fresh = next
        .describe(TriangleInputs {
            vb: 99,
            ib: 10,
            transform: 88,
            ..input
        })
        .ok()
        .unwrap();
    assert_eq!((fresh.vb, fresh.ib, fresh.transform), (99, 10, 88));
    next.current.clear();
    assert!(
        next.describe(TriangleInputs {
            index_format: 999,
            ..input
        })
        .is_err()
    );
}

#[test]
#[ignore = "isolated process with RT standby and geometry retention"]
fn suspended_recipe_is_consumed_once_and_dropped_on_retirement() {
    let dest = 0x10000;
    let input = TriangleInputs {
        vertex_format: 6,
        vertices: 3,
        stride_word: 12,
        vb: 128,
        ..Default::default()
    };
    let mut first = begin(dest, ALLOW_UPDATE, 1).unwrap();
    first.describe(input).ok().unwrap();
    first.finish(dest);
    suspend(dest, false);
    let mut next = begin(dest, ALLOW_UPDATE, 1).unwrap();
    assert_eq!(next.saved.len(), 1);
    let fresh = next
        .describe(TriangleInputs { vb: 512, ..input })
        .ok()
        .unwrap();
    assert_eq!(fresh.vb, 512);
    next.finish(dest);
    assert!(begin(dest, ALLOW_UPDATE, 1).unwrap().saved.is_empty());
    let mut last = begin(dest, ALLOW_UPDATE, 1).unwrap();
    last.describe(input).ok().unwrap();
    last.finish(dest);
    suspend(dest, false);
    forget(dest, dest);
    assert!(begin(dest, ALLOW_UPDATE, 1).unwrap().saved.is_empty());

    // Exercise the real job decoder and the suspension path. A zero-vertex
    // triangle needs no backing vertex allocation, but still reads its matrix.
    let decode = |matrix: &[u32; 12], flags| {
        let geometry = TriangleInputs {
            vertex_format: 6,
            stride_word: 12,
            transform: matrix.as_ptr() as u64,
            ..Default::default()
        };
        let build = BuildInputs {
            kind: 1,
            flags,
            count: 1,
            descs: (&raw const geometry) as u64,
            ..Default::default()
        };
        job(dest, (&raw const build) as u64).unwrap()
    };
    let original = [1; 12];
    let moved = [2; 12];
    assert_eq!(decode(&original, ALLOW_UPDATE).transforms[0].2, original);
    suspend_destination(dest, false);
    assert!(table()[&dest].suspended);
    let next = decode(&moved, ALLOW_UPDATE | PERFORM_UPDATE);
    assert_eq!(next.transforms, [(0, moved.as_ptr() as u64, moved)]);
    assert!(!table()[&dest].suspended);
    let top = BuildInputs::default();
    assert!(job(dest, (&raw const top) as u64).unwrap().top);
    assert!(!table().contains_key(&dest));
}
