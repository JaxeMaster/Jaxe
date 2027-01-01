use super::*;
use crate::script_fixes::{Edit, Group, Row, report};
use std::collections::{BTreeMap, BTreeSet};

fn selected(value: &str) -> Plan<'static> {
    Plan::new(data::ROWS, Selection::parse(value, false).unwrap().unwrap())
}

#[test]
fn disabled_coop_and_invalid_settings_never_enable_a_partial_plan() {
    for s in [
        "",
        "0",
        "off",
        "  ",
        "-script_time",
        "stuck_moments,-stuck_moments",
    ] {
        assert!(Selection::parse(s, false).unwrap().is_none());
    }
    for s in ["1", "audit", "middle_lift"] {
        assert!(Selection::parse(s, true).unwrap().is_none());
    }
    for s in ["1,bad", "audit,1", "1,", "all", "stunt_jumps,1"] {
        assert!(Selection::parse(s, false).is_err());
    }
    let audit = selected("audit");
    assert!(audit.audit && !audit.timing);
    assert_eq!(audit.entries.len(), 165);
    let common = selected("1");
    assert!(common.timing && !common.audit);
    assert_eq!(common.entries.len(), 113);
    assert_eq!(common.counts(Group::MissionMixups), [17, 0, 0]);
    assert_eq!(common.counts(Group::MiddleLift), [0; 3]);
    assert_eq!(common.counts(Group::ScriptTime), [42, 0, 0]);
    let logic = selected("1, mission_mixups, -fix_script_time");
    assert!(!logic.timing);
    assert_eq!(logic.entries.len(), 72);
    assert_eq!(selected("fix_minigame_controls").entries.len(), 2);
    assert_eq!(selected("tiring_prompt").entries.len(), 1);
    assert!(selected("tiring_prompt").timing);
    for &group in Group::ALL {
        let plan = selected(group.name());
        assert!(!plan.entries.is_empty());
        assert!(plan.entries.iter().all(|e| e.row.group == group));
    }
}

#[test]
fn compiled_rows_have_consistent_functions_nonoverlapping_edits_and_reachable_slots() {
    let mut scripts = BTreeMap::new();
    let mut functions = BTreeMap::new();
    let mut occupied = BTreeSet::new();
    let mut operands = BTreeMap::new();
    for row in data::ROWS {
        assert_eq!(*scripts.entry(row.script).or_insert(row.size), row.size);
        assert!(row.function.end <= row.size && !row.function.is_empty());
        let id = (row.script, row.function.start);
        let value = (row.function.end, row.digest);
        assert_eq!(*functions.entry(id).or_insert(value), value);
        assert!(blake3::Hash::from_hex(row.digest).is_ok());
        assert!(!row.edits.is_empty());
        for edit in row.edits {
            let end = edit.offset + edit.bytes.len();
            assert!(end <= row.function.len() && !edit.bytes.is_empty());
            for offset in edit.offset..end {
                assert!(occupied.insert((row.script, row.function.start + offset)));
            }
            if let Some(slot) = edit.slot {
                let b = edit.bytes;
                assert!(matches!(
                    b,
                    [0xe8, 0x5e, _] | [0xef, 0x4d, _, 0x94, 0xa7, 0xb6]
                ));
                assert!((slot as usize) < data::RULES.len());
                assert_eq!(*operands.entry(slot).or_insert(b[2]), b[2]);
            }
        }
    }
    assert_eq!((scripts.len(), functions.len()), (88, 155));
    assert_eq!(operands.len(), data::RULES.len());
    assert_eq!(operands.values().collect::<BTreeSet<_>>().len(), 44);
}

// Disposable program with the constructor's real layout. No game files involved.
extern "system" fn fixture(program: *mut u8, context: usize) -> *mut u8 {
    if context == 0 {
        return std::ptr::null_mut();
    }
    // SAFETY: the test supplies a complete program and a six-byte script.
    unsafe {
        program.add(0x10).cast::<u32>().write_unaligned(7);
        program.add(0xe8).cast::<usize>().write_unaligned(context);
        program.add(0xf8).cast::<u32>().write_unaligned(6);
    }
    program
}

fn example(edits: &'static [Edit], original: &[u8]) -> Row {
    Row {
        group: Group::MinigameControls,
        script: 7,
        size: 6,
        function: 1..5,
        // BLAKE3 of the fixture's four-byte function [1, 2, 3, 4].
        digest: "63781d171425a36312fa058d8712d5d05135a991ec20351ce9d65cdb19a05432",
        original: u64::from_le_bytes(blake3::hash(original).as_bytes()[..8].try_into().unwrap()),
        extra: false,
        edits,
    }
}

#[test]
fn constructor_checks_every_row_before_writing_and_rechecks_after_reload() {
    let input = [9u8, 1, 2, 3, 4, 8];
    let rows = [
        example(
            &[Edit {
                offset: 0,
                bytes: &[5],
                slot: None,
            }],
            &[1],
        ),
        example(
            &[Edit {
                offset: 3,
                bytes: &[6],
                slot: None,
            }],
            &[4],
        ),
        // Correct function, wrong original byte. Must refuse only this edit.
        example(
            &[Edit {
                offset: 1,
                bytes: &[7],
                slot: None,
            }],
            &[0],
        ),
        example(
            &[Edit {
                offset: 4,
                bytes: &[7],
                slot: None,
            }],
            &[8],
        ),
    ];
    let run = |plan: &Plan<'_>, code: &mut [u8; 6]| {
        let mut object = [0u8; 0x100];
        let ptr = object.as_mut_ptr();
        // SAFETY: fixture constructs exactly the layout read by link().
        unsafe {
            assert!(link(plan, fixture, ptr, 0).is_null());
            assert_eq!(link(plan, fixture, ptr, code.as_mut_ptr() as usize), ptr);
        }
    };
    let audit = Plan::new(&rows, Selection::parse("audit", false).unwrap().unwrap());
    let mut code = input;
    run(&audit, &mut code);
    assert_eq!(code, input);
    assert_eq!(audit.counts(Group::MinigameControls), [0, 2, 2]);
    let plan = Plan::new(
        &rows,
        Selection::parse("minigame_controls", false)
            .unwrap()
            .unwrap(),
    );
    assert!(plan.find(8).is_empty());
    assert!(!rows[0].matches(&input[..5]));
    let mut short = input[..5].to_vec();
    plan.apply(plan.find(7), Some(&mut short));
    assert_eq!(short, input[..5]);
    assert_eq!(plan.counts(Group::MinigameControls), [0, 0, 4]);
    for _ in 0..2 {
        code = input;
        run(&plan, &mut code);
        assert_eq!(code, [9, 5, 2, 3, 6, 8]);
        assert_eq!(plan.counts(Group::MinigameControls), [0, 2, 2]);
        run(&plan, &mut code);
        assert_eq!(code, [9, 5, 2, 3, 6, 8]);
        assert_eq!(plan.counts(Group::MinigameControls), [0, 0, 4]);
    }
    let mut changed = input;
    changed[3] = 77;
    run(&plan, &mut changed);
    assert_eq!(changed, [9, 1, 2, 77, 4, 8]);
}

// The two tests below share the real dispatch globals.
static SERIAL: Mutex<()> = Mutex::new(());

#[unsafe(naked)]
unsafe extern "system" fn dispatch(_slot: u32, _cursor: *mut *mut u64, _handler: usize) {
    // Reproduce the interpreter contract with our own stack and continuation.
    core::arch::naked_asm!(
        "push r13",
        "sub rsp, 0x40",
        "mov r13, rdx",
        "mov byte ptr [rsp + 0x28], cl",
        "call r8",
        "add rsp, 0x40",
        "pop r13",
        "ret",
    )
}

#[unsafe(naked)]
extern "system" fn finish_short() {
    core::arch::naked_asm!("ret")
}

#[unsafe(naked)]
extern "system" fn finish_long() {
    core::arch::naked_asm!("add qword ptr [r13], 8", "ret")
}

#[test]
fn both_interpreter_loads_use_the_simulation_step_and_advance_one_cell() {
    let _guard = SERIAL.lock().unwrap();
    let clock = clock::initialize();
    let rows = [Row {
        group: Group::ScriptTime,
        ..example(
            &[
                Edit {
                    offset: 0,
                    bytes: &[5],
                    slot: Some(0),
                },
                Edit {
                    offset: 3,
                    bytes: &[6],
                    slot: Some(3),
                },
            ],
            &[1, 4],
        )
    }];
    let mut object = [0u8; 0x100];
    let mut code = [9u8, 1, 2, 3, 4, 8];
    for mode in ["audit", "script_time"] {
        let plan = Plan::new(&rows, Selection::parse(mode, false).unwrap().unwrap());
        // SAFETY: the fixture owns both the program object and its code.
        unsafe {
            link(
                &plan,
                fixture,
                object.as_mut_ptr(),
                code.as_mut_ptr() as usize,
            )
        };
        if plan.audit {
            assert_eq!(code, [9, 1, 2, 3, 4, 8]);
            clock::advance(&clock, 1.0 / 60.0);
            assert_eq!(
                clock::VALUES[3].load(Ordering::Relaxed),
                0.001_f32.to_bits()
            );
        } else {
            assert_eq!(code, [9, 5, 2, 3, 6, 8]);
        }
    }
    for _ in 0..60 {
        clock::advance(&clock, 1.0 / 60.0);
    }
    SHORT_NEXT.store(finish_short as *const () as usize, Ordering::Release);
    LONG_NEXT.store(finish_long as *const () as usize, Ordering::Release);
    let mut cells = [u64::MAX; 3];
    let mut cursor = cells.as_mut_ptr();
    // SAFETY: private VM stack, matching test continuations and one slot per call.
    unsafe {
        dispatch(0, &mut cursor, short as *const () as usize);
        dispatch(3, &mut cursor, long as *const () as usize);
    }
    assert_eq!(cursor, cells.as_mut_ptr().wrapping_add(2));
    assert_eq!(
        cells,
        [
            20,
            0xffff_ffff_0000_0000 | u64::from(0.0005_f32.to_bits()),
            u64::MAX
        ]
    );
}

#[test]
#[ignore = "requires JAXE_GAME_DIR, run separately for each JAXE_SCRIPT_FIXES setting"]
fn offline_mapping_installs_only_requested_sites_and_refuses_mismatches() {
    let _guard = SERIAL.lock().unwrap();
    let path = std::path::PathBuf::from(std::env::var_os("JAXE_GAME_DIR").unwrap())
        .join("game_scarlett_master.exe");
    let prepared = jaxe_loader::prepare(&std::fs::read(path).unwrap()).unwrap();
    let hash = prepared.original_hash.to_hex();
    let sites = jaxe_game::hooks::hooks(&hash).unwrap().scripts.unwrap();
    let dir = std::env::temp_dir().join(format!("jaxe-script-test-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let image = jaxe_loader::load(&prepared, &dir).unwrap();
    let base = image.base();
    let size = image.info().size_of_image as usize;
    // SAFETY: this test owns a supported, private, unstarted mapping.
    let result = std::panic::catch_unwind(|| unsafe {
        let read = |s: CallSite| ((base + s.rva) as *const [u8; 5]).read();
        let pointers = || {
            sites
                .loads
                .map(|l| ((base + sites.table + l.index * 8) as *const usize).read())
        };
        let original = sites.loads.map(|l| base + l.original.0);
        let unchanged = || {
            assert_eq!(read(sites.link), sites.link.bytes);
            assert_eq!(read(sites.update), sites.update.bytes);
            assert_eq!(pointers(), original);
            assert!(PLAN.get().is_none());
        };
        unchanged();
        install_selected("unknown", base, size, "1", false).unwrap();
        install_selected(&hash, base, size, "1", true).unwrap();
        install_selected(&hash, base, sites.link.rva + 4, "1", false).unwrap();
        unchanged();
        let at = base + sites.table + sites.loads[1].index * 8;
        jaxe_loader::patch(at, &original[1].to_le_bytes(), &original[0].to_le_bytes()).unwrap();
        install_selected(&hash, base, size, "1", false).unwrap();
        assert_eq!(read(sites.link), sites.link.bytes);
        assert_eq!(read(sites.update), sites.update.bytes);
        assert_eq!(pointers(), [original[0]; 2]);
        jaxe_loader::patch(at, &original[0].to_le_bytes(), &original[1].to_le_bytes()).unwrap();
        unchanged();
        install(&hash, base, size).unwrap();
        if jaxe_coop::on() {
            unchanged();
            return;
        }
        let choice = std::env::var("JAXE_SCRIPT_FIXES").unwrap_or_else(|_| {
            let plan = PLAN.get().expect("single-player installs fixes by default");
            assert!(plan.timing && !plan.audit);
            assert_eq!(plan.entries.len(), 113);
            assert_eq!(plan.counts(Group::ScriptTime), [42, 0, 0]);
            assert_eq!(plan.counts(Group::MissionMixups), [17, 0, 0]);
            assert!(!plan.entries.iter().any(|e| e.row.extra));
            "1".to_owned()
        });
        let Ok(Some(selection)) = Selection::parse(&choice, false) else {
            unchanged();
            return;
        };
        let expected = Plan::new(data::ROWS, selection);
        let actual = PLAN.get().unwrap();
        assert_eq!(actual.audit, expected.audit);
        assert_eq!(actual.timing, expected.timing);
        for &group in Group::ALL {
            assert_eq!(actual.counts(group), expected.counts(group));
        }
        let check = |site: CallSite, handler: usize| {
            let call = read(site);
            assert_eq!(call[0], 0xe8);
            let delta = i32::from_le_bytes(call[1..].try_into().unwrap());
            let to = (base + site.rva + 5).wrapping_add_signed(delta as isize);
            if to != handler {
                assert_eq!((to as *const [u8; 6]).read(), [0xff, 0x25, 0, 0, 0, 0]);
                assert_eq!(((to + 6) as *const usize).read_unaligned(), handler);
            }
        };
        check(sites.link, construct as *const () as usize);
        if expected.timing {
            check(sites.update, update as *const () as usize);
            assert_eq!(
                pointers(),
                [short as *const () as usize, long as *const () as usize]
            );
            assert_eq!(
                SHORT_NEXT.load(Ordering::Acquire),
                base + sites.loads[0].resume.0
            );
            assert_eq!(
                LONG_NEXT.load(Ordering::Acquire),
                base + sites.loads[1].resume.0
            );
        } else {
            assert_eq!(read(sites.update), sites.update.bytes);
            assert_eq!(pointers(), original);
        }
        report();
    });
    // SAFETY: no title thread ran. No access to this mapping after unload.
    unsafe { image.unload() };
    std::fs::remove_file(dir.join(prepared.file_name())).unwrap();
    std::fs::remove_dir(dir).unwrap();
    if let Err(payload) = result {
        std::panic::resume_unwind(payload);
    }
}
