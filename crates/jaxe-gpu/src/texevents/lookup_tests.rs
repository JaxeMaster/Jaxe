use super::*;

// No D3D device is required for registry decisions or stream publication.
pub(super) fn unmaterialized(shape: &Shape) -> Arc<Hosted> {
    Arc::new(Hosted {
        desc: Default::default(),
        title: shape.desc,
        made: OnceLock::new(),
        first_tiled: 0,
        paint_selected: AtomicBool::new(false),
        bound_at: AtomicU64::new(0),
        sampled_at: None,
        kind: MIP_HANDLE,
        ready: AtomicBool::new(false),
        sent: AtomicU64::new(0),
        queued: Default::default(),
        left: AtomicBool::new(false),
        entries: Default::default(),
        rest: SHADER_READ,
        #[cfg(feature = "diagnostics")]
        present: std::sync::atomic::AtomicU32::new(crate::texlevels::NEVER_READ),
    })
}

pub(super) fn view(at: u64, dimension: u32) -> View {
    let mut desc = [0; 16];
    desc[1] = dimension;
    desc[5] = 12;
    desc[10] = at as u32;
    desc[11] = (at >> 32) as u32;
    View::Placed(false, BC7_HANDLE_KEY, desc)
}

fn check_miss(view: &View, expected: Miss, count: Option<usize>) {
    assert_eq!(lookup(view).err(), Some(expected));
    let Hold::Make(None, found) = hold(9, 11, view, false) else {
        panic!("unexpected hold")
    };
    assert_eq!(found.miss, count);
    assert!(!found.clamped);
    assert_eq!(found.take().err(), Some(expected));
}

#[test]
fn hold_preserves_misses_and_matches_even_if_levels_are_invalid() {
    // The registry and held-slot queue are process global.
    const CHILD: &str = "JAXE_TEST_HOLD_LOOKUP";
    if std::env::var_os(CHILD).is_none() {
        let name = concat!(
            "texevents::lookup_tests::",
            "hold_preserves_misses_and_matches_even_if_levels_are_invalid"
        );
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && log.contains("test result: ok. 1 passed"),
            "{log}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        return;
    }
    let at = crate::mips::HANDLE | 123;
    check_miss(&View::Constant(0, 0), Miss::Other, None);
    check_miss(&view(0, 4), Miss::NoMemory, None);
    check_miss(&view(1024, 4), Miss::NoEntry, Some(NO_TEXTURE_NONE));
    check_miss(&view(at, 4), Miss::Creation, Some(CREATION_NULL));

    let shape = Arc::new(bc7_handle_shape(1, 3));
    let texture = unmaterialized(&shape);
    handle_shows(at, BC7_HANDLE_KEY, 3, shape.clone(), texture.clone());
    let mut stale = view(at, 4);
    if let View::Placed(_, key, _) = &mut stale {
        key[4] += 1;
    }
    check_miss(&stale, Miss::Other, Some(NO_TEXTURE_OTHER));

    let valid = view(at, 4);
    assert!(matches!(hold(9, 11, &valid, false), Hold::Keep));
    assert!(matches!(hold(9, 11, &valid, true), Hold::Keep));
    assert!(due().is_empty());
    texture.set_sent(1);
    assert_eq!(due(), [9]);
    let Hold::Make(Some(m), found) = hold(9, 11, &valid, false) else {
        panic!("ready texture still held")
    };
    assert_eq!(m.class, SHOWED_NOTHING);
    assert!(found.clamped);
    assert!(held().is_empty());
    let (shown, words) = found.take().unwrap();
    assert!(Arc::ptr_eq(&shown, &texture));
    assert_eq!(&words[4..6], &[2, 9]);
    assert_eq!(lookup(&valid).unwrap().1, words);
    let Hold::Make(Some(m), again) = hold(9, 11, &valid, true) else {
        panic!("draw lost the same view")
    };
    assert_eq!(m.class, SHOWED_SAME);
    assert_eq!(again.take().unwrap().1, words);

    // A matched entry can fail from_level. Its host still participates in hold.
    let bad = view(at, 0);
    let Hold::Make(Some(m), invalid) = hold(12, 13, &bad, false) else {
        panic!("lost matched entry")
    };
    assert_eq!(m.class, SHOWED_NOTHING);
    assert!(invalid.clamped);
    assert_eq!(invalid.miss, Some(NO_TEXTURE_OTHER));
    assert_eq!(invalid.take().err(), Some(Miss::Other));
    assert_eq!(lookup(&bad).err(), Some(Miss::Other));
    assert_eq!(slots_showing(at), [9]);

    // The unsent replacement remains behind the old texture until its drain.
    let next = texture.twin();
    handle_shows(at, BC7_HANDLE_KEY, 3, shape, next.clone());
    let Hold::Make(Some(m), old) = hold(9, 11, &valid, false) else {
        panic!("early swap")
    };
    assert_eq!(m.class, SHOWED_SAME);
    assert!(Arc::ptr_eq(&old.take().unwrap().0, &texture));
    next.set_sent(1);
    handle_sent(at, &next);
    let Hold::Make(Some(_), new) = hold(9, 11, &valid, false) else {
        panic!("missed swap")
    };
    assert!(Arc::ptr_eq(&new.take().unwrap().0, &next));
    handle_released(at);
    assert!(matches!(hold(9, 11, &valid, true), Hold::Keep));
    assert_eq!(lookup(&valid).err(), Some(Miss::Creation));
}
