use super::fake::{self, Memory, Said};
use super::*;

pub(super) struct ClassImage {
    pub(super) key: u32,
    pub(super) n: u32,
    pub(super) entries: u32,
    pub(super) late_view: bool,
    pub(super) offsets: [u16; 4],
    pub(super) pages: [u16; 4],
    pub(super) slices: u16,
    pub(super) stride: u16,
    pub(super) size: u32,
    pub(super) base: u16,
}

impl Default for ClassImage {
    fn default() -> Self {
        Self {
            key: 3,
            n: 2,
            entries: 4,
            late_view: false,
            offsets: [0, 4, 6, 7],
            pages: [8, 4, 2, 1],
            slices: 1,
            stride: 0,
            size: 8 << 12,
            base: 0,
        }
    }
}

impl ClassImage {
    pub(super) fn write(&self, t: &At) -> usize {
        let class = t.class_of(self.key).0;
        let d1 = self.entries & 7 | (self.n & 7) << 24 | u32::from(self.late_view) << 27;
        // SAFETY: the tests' class table, 56 bytes an entry.
        unsafe {
            put::<u32>(class, self.key);
            put::<u32>(class + 4, d1);
            for i in 0..4 {
                put::<u16>(class + 24 + 2 * i, self.offsets[i]);
                put::<u16>(class + 32 + 2 * i, self.pages[i]);
            }
            put::<u16>(class + 40, self.slices);
            put::<u16>(class + 42, self.stride);
            put::<u32>(class + 44, self.size);
            put::<u16>(class + 48, self.base);
        }
        class
    }
}

#[test]
fn a_class_entry_reads_as_the_title_lays_it_out() {
    let (_memory, t) = fake::title();
    let image = ClassImage {
        key: 0x1000_0005,
        n: 3,
        entries: 3,
        late_view: true,
        offsets: [0, 0x10, 0x14, 0x15],
        pages: [0x20, 0x10, 4, 1],
        slices: 6,
        stride: 0x30,
        size: 0x2_0000,
        base: 0x100,
    };
    let at = image.write(&t);
    let class = t.class(texinfo_of(0x1000_0005));
    assert_eq!(class.0, at, "the key's low 12 bits pick the entry");
    assert_eq!(class.key(), 0x1000_0005);
    assert_eq!(class.n(), 3);
    assert!(class.late_view());
    assert_eq!(
        class.entries(),
        4,
        "one more entry for a key of 0x10000000 or above"
    );
    assert_eq!(class.first(1), 3);
    assert_eq!(class.first(4), 0);
    assert_eq!(
        (class.offset(1), class.pages(1)),
        (0x10, 0x10),
        "word 24 + 2e and 32 + 2e"
    );
    assert_eq!((class.slices(), class.stride()), (6, 0x30));
    assert_eq!((class.size(), class.base()), (0x2_0000, 0x100));
    assert_eq!(class.desc(), at + 8);
    assert_eq!(class.qword() as u32, 0x1000_0005);
    let small = ClassImage {
        key: 7,
        entries: 3,
        ..Default::default()
    };
    small.write(&t);
    assert_eq!(t.class_of(7).entries(), 3);
    assert!(!t.class_of(7).late_view());
}

fn texinfo_of(key: u32) -> usize {
    let texinfo = Box::leak(Box::new([0u64; 2])).as_mut_ptr() as usize;
    // SAFETY: the leaked texinfo.
    unsafe { put::<u32>(texinfo, key) };
    texinfo
}

#[test]
fn a_slot_shows_from_the_fewer_of_its_requested_and_resident_levels() {
    let (mut memory, t) = fake::title();
    let class = t.class_of(ClassImage::default().key);
    ClassImage::default().write(&t);
    let slot = Slot(memory.alloc(16));
    slot.set_texture(0xABC0);
    slot.set_requested(3);
    slot.set_resident(2);
    assert_eq!(slot.texture(), 0xABC0);
    assert_eq!(slot.shown(class), 2, "two levels of four start at entry 2");
    slot.set_resident(0);
    assert_eq!(slot.shown(class), 15, "none: the coarsest only");
    slot.pending().fetch_add(2, Ordering::SeqCst);
    // SAFETY: the slot's bytes.
    assert_eq!(
        unsafe { get::<u8>(slot.0 + 11) },
        2,
        "the loads pending at +11"
    );
    assert_eq!(unsafe { get::<u8>(slot.0 + 12) }, 3, "requested at +12");
}

#[test]
fn a_job_entry_holds_the_texinfo_between_its_level_counts() {
    let mut memory = Memory::new();
    let entry = Entry(memory.alloc(16));
    let texinfo = 0x7654_3210u64;
    // SAFETY: the entry's 16 bytes.
    unsafe { put::<u64>(entry.0, 5 << 61 | texinfo | 2) };
    entry.set_memory(0x4000_0000_0000_0001);
    assert_eq!(entry.texinfo(), texinfo as usize);
    assert_eq!((entry.cur(), entry.wanted()), (2, 5));
    assert_eq!(entry.memory(), 0x4000_0000_0000_0001);
}

#[test]
fn a_block_gives_the_fourteen_dwords_of_a_description() {
    let mut block = Block::<56>::new();
    for i in 0..14 {
        block.u32(4 * i, i as u32 * 3);
    }
    assert_eq!(block.desc()[13], 39);
    assert_eq!(block.at() % 16, 0, "aligned as the game's stack blocks");
}

#[test]
fn a_read_goes_to_the_layers_destination() {
    let (_memory, t) = fake::title();
    let texinfo = texinfo_of(3);
    // SAFETY: the texinfo's file byte.
    unsafe { put::<u8>(texinfo + 4, 9) };
    fake::answer("file_offset", |_| 0x1000);
    fake::answer("file_object", |a| 0xF00 + a[0]);
    t.read(streamed::HANDLE | 1, texinfo, 2, 0x10, 0x3000, 0x2000);
    let said = fake::said();
    let Said::ReadInto(handle, offset, len) = said[0] else {
        panic!("the destination is asked first: {said:?}");
    };
    assert_eq!(
        (handle, offset, len),
        (streamed::HANDLE | 1, 0x3000, 0x2000)
    );
    assert_eq!(fake::calls_of("file_offset"), [vec![texinfo as u64, 2]]);
    assert_eq!(
        fake::calls_of("file_object"),
        [vec![9]],
        "the file of byte +4"
    );
    let read = &fake::calls_of("read")[0];
    assert_eq!(read[0], 0xF09);
    assert_eq!(read[1], 0x1010, "the entry's offset and the bytes into it");
    assert_ne!(read[2], 0, "the layer's destination");
    assert_eq!((read[3], read[4]), (0, 0x2000));
}

#[test]
fn only_a_live_loaded_handle_is_loaded() {
    let (_memory, t) = fake::title();
    fake::layer(|l| {
        l.kinds.insert(streamed::HANDLE | 1, Kind::Loaded);
        l.kinds.insert(streamed::HANDLE | 2, Kind::Whole);
    });
    assert!(t.is_loaded(streamed::HANDLE | 1));
    assert!(!t.is_loaded(streamed::HANDLE | 2));
    assert!(
        !t.is_loaded(streamed::HANDLE | 3),
        "a handle naming no record"
    );
    assert!(!t.is_loaded(0x1_0000), "a game address");
}

#[test]
fn the_group_covers_the_verified_builds_mip_entries_and_calls() {
    for hooks in crate::hooks::HOOKS {
        let Some(m) = &hooks.mips else { continue };
        let base = 0x1_4000_0000;
        let group = group_of(base, m);
        let mut placed: Vec<_> = group.entries.iter().map(|e| (e.at, e.expected))
            .chain(group.calls.iter().map(|c| (c.at, c.expected.as_slice())))
            .collect();
        let mut checked: Vec<_> = hooks.checks().into_iter().filter(|c| c.group == "mips")
            .map(|c| (base + c.rva, c.expect)).collect();
        placed.sort_unstable();
        checked.sort_unstable();
        assert_eq!(placed, checked);
    }
}

#[test]
fn the_group_is_refused_by_a_tls_index_other_than_0() {
    assert_eq!(refusal(Some(0)), None);
    let tls = refusal(Some(2)).expect("refused");
    assert!(tls.contains("index is 2, not 0"), "{tls}");
    assert!(refusal(None).is_some(), "an index not known");
}

#[test]
fn the_group_is_checked_before_the_facade_starts_and_written_after() {
    use std::cell::RefCell;
    let said = RefCell::new(Vec::new());
    let other = || ReplaceError::OtherCode {
        name: "residency".into(),
        at: 0x121C70,
        expected: vec![0x48],
        found: vec![0xCC],
    };
    let run = |check: Result<(), ReplaceError>,
               start: Result<(), String>,
               write: Result<usize, ReplaceError>| {
        said.borrow_mut().clear();
        let placed = place(
            || {
                said.borrow_mut().push("check");
                check
            },
            || {
                said.borrow_mut().push("start");
                start
            },
            |()| {
                said.borrow_mut().push("write");
                write
            },
        );
        (placed, said.borrow().clone())
    };

    let (placed, order) = run(Err(other()), Ok(()), Ok(25));
    assert_eq!(order, ["check"], "a group the checks refuse starts no facade");
    let Err(NotPlaced::Refused(why)) = placed else {
        panic!("{placed:?}")
    };
    assert!(why.ends_with("nothing of the group was written"), "{why}");

    let (placed, order) = run(Ok(()), Err("no compute retiler".into()), Ok(25));
    assert_eq!(order, ["check", "start"]);
    assert!(matches!(placed, Err(NotPlaced::Refused(why)) if why.contains("no compute retiler")));

    let (placed, order) = run(Ok(()), Ok(()), Ok(25));
    assert_eq!((placed, order), (Ok(25), vec!["check", "start", "write"]));

    let left = ReplaceError::NotPutBack {
        name: "commit".into(),
        at: 0x1220A0,
        source: std::io::Error::other("refused"),
        live: vec![("residency".into(), 0x121C70)],
        writable: vec![],
    };
    let (placed, _) = run(Ok(()), Ok(()), Err(left));
    assert!(matches!(placed, Err(NotPlaced::LeftIn(why)) if why.contains("residency at 0x121c70")));
    let (placed, _) = run(Ok(()), Ok(()), Err(other()));
    assert!(matches!(placed, Err(NotPlaced::Refused(_))));
}
