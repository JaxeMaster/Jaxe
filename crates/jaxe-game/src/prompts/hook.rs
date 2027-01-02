// Live prompts adapted from zeex64's work in SovietBearz0r/Blyatware (97a29c86), GPL-3.0-or-later.
//! Hands the redrawn icon movie to the title.
//!
//! The UI runtime asks one title function, through a pointer, for the address
//! of every movie it loads. [`install`] puts [`movie_address`] in that
//! pointer. The streaming store hands a movie over as an address in memory;
//! when that movie is the icon movie, a redrawn copy is kept. A movie that
//! later loads the icon movie by name is answered with the copy's address;
//! one that asks while the copy is still being drawn gets the original.
//! Nothing else about a request changes.

use std::cell::OnceCell;
use std::ffi::{CString, c_char, c_void};
use std::mem::offset_of;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use jaxe_formats::gfx;
use jaxe_loader::{LoadedImage, SlotError};

use super::{HookOffsets, Refusal, Style, font::Fonts};

/// The size of the buffer a string's text is read into: text of 511 bytes
/// and its NUL at most.
const TEXT_BUFFER_BYTES: usize = 512;
/// The largest movie copied: the icon movie is 28 KB (Series 1.0.2.1), and
/// a larger one costs a copy and a parse on the loading thread for nothing.
const LARGEST_MOVIE_BYTES: usize = 256 << 10;
/// The most distinct icon movies redrawn in one run; the title has one.
const MOST_DRAWN: usize = 8;
/// The most places in the store remembered at once; the oldest go first.
const MOST_STORED: usize = 64;
/// A UI runtime string is a pointer to a block, with flags in these bits
/// (seen in the strings the title passes, Series 1.0.2.1).
const STRING_FLAG_MASK: usize = 3;
/// Where the text starts in a string's block, after a size and a count
/// (seen there too).
const STRING_TEXT_OFFSET_BYTES: usize = 12;

/// A UI runtime string: a pointer to a block, with flags in its low bits.
#[repr(transparent)]
#[derive(Clone, Copy, Debug)]
struct UiString(usize);

/// The start of what the UI runtime passes to describe the movie it wants:
/// the kind of request and the movie's name. The parent's path follows, and
/// is not read.
#[repr(C)]
struct Location {
    kind: u32,
    name: UiString,
}

const _: () = assert!(offset_of!(Location, kind) == 0 && offset_of!(Location, name) == 8);

/// The requests the hook acts on, by the kind the record names (seen in the
/// title's requests while its first screen loads, Series 1.0.2.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Request {
    /// Kind 0: the streaming store has just read the movie into memory.
    HandedOver,
    /// Kind 3: a movie loads another movie by name.
    LoadedByAMovie,
}

impl TryFrom<u32> for Request {
    type Error = u32;

    fn try_from(kind: u32) -> Result<Self, u32> {
        match kind {
            0 => Ok(Self::HandedOver),
            3 => Ok(Self::LoadedByAMovie),
            other => Err(other),
        }
    }
}

type BuildAddress = unsafe extern "system" fn(*mut c_void, *mut UiString, *const Location);
type AssignString = unsafe extern "system" fn(*mut UiString, *const c_char);
type CreateCharacterInstance = unsafe extern "system" fn(
    *mut c_void,
    *mut c_void,
    *const c_void,
    *mut c_void,
    *const u32,
    i32,
) -> *mut c_void;
type SpriteDtor = unsafe extern "system" fn(*mut c_void, i32) -> *mut c_void;
type AdvanceFrame = unsafe extern "system" fn(*mut c_void, u8, f32);
type ExecuteFrame0 = unsafe extern "system" fn(*mut c_void);
type GotoFrame = unsafe extern "system" fn(*mut c_void, u32);
type SetPlayState = unsafe extern "system" fn(*mut c_void, u32);

/// The title's own functions, set once before the pointers are replaced.
struct Title {
    build_address: BuildAddress,
    assign_string: AssignString,
    create_character: Option<CreateCharacterInstance>,
    sprite_vtable: usize,
    sprite_def_vtable: usize,
    movie_data_def_vtable: usize,
    load_task_data_vtable: usize,
    sprite_dtor: Option<SpriteDtor>,
    advance_frame: Option<AdvanceFrame>,
    execute_frame0: Option<ExecuteFrame0>,
    goto_frame: Option<GotoFrame>,
    set_play_state: Option<SetPlayState>,
}

/// Verified `Scaleform::GFx::Sprite` & `SpriteDef` layout offsets (Series 1.0.2.1).
const SPRITE_AS_ROOT_OFFSET: usize = 0x20;
const AS_ROOT_MOVIE_IMPL_OFFSET: usize = 0x10;
const SPRITE_FLAGS_OFFSET: usize = 0x6a;
const SPRITE_DEF_OFFSET: usize = 0x110;
const SPRITE_PLAY_STATE_OFFSET: usize = 0x118;
const SPRITE_CURRENT_FRAME_OFFSET: usize = 0x11c;
const SPRITE_DEF_MOVIE_DATA_OFFSET: usize = 0x20;
const SPRITE_DEF_FRAME_COUNT_OFFSET: usize = 0x30;
const MOVIE_DATA_LOAD_TASK_OFFSET: usize = 0x40;
const LOAD_TASK_URL_OFFSET: usize = 0x48;
/// Auto sprites contain three device styles and five contextual keyboard frames.
const AUTO_ICON_FRAMES: u32 = 8;

/// Live multi-frame button icon sprites currently instantiated across all Scaleform
/// movies, paired with their owning `MovieImpl*` so each sprite is only
/// touched on its own movie's UI thread.
struct LiveSprite {
    sprite: usize,
    movie_impl: usize,
    last_frame: u32,
}

static LIVE_SPRITES: Mutex<Vec<LiveSprite>> = Mutex::new(Vec::new());
static LIVE_COUNT: AtomicUsize = AtomicUsize::new(0);
// All registered icons show this frame, or MAX if a movie still needs work.
static SYNCED: AtomicU8 = AtomicU8::new(u8::MAX);
static LOGGED_FIRST_SWAP: AtomicBool = AtomicBool::new(false);

static TITLE: OnceLock<Title> = OnceLock::new();

/// What the icon movie is redrawn as, set once with the hook; key caps
/// until then.
static STYLE: OnceLock<Style> = OnceLock::new();

/// Whether a movie has been answered with a copy yet, so that the first
/// answer is logged.
static SERVED: AtomicBool = AtomicBool::new(false);

/// Warnings logged once each, however often their cause comes back.
#[derive(Clone, Copy, Debug)]
enum Warning {
    Unreadable,
    NothingDrawn,
    TooManyMovies,
}

static WARNED: AtomicU8 = AtomicU8::new(0);

fn warn_once(warning: Warning) {
    let bit = 1 << warning as u8;
    if WARNED.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
        tracing::warn!(
            ?warning,
            "prompts: the icon movie keeps its gamepad pictures"
        );
    }
}

/// A movie the store handed over and our redrawn copy of it.
struct Drawn {
    original: Box<[u8]>,
    redrawn: &'static [u8],
}

/// Where the store keeps a movie we have a redrawn copy of.
struct Stored {
    tag: String,
    address: usize,
    len: usize,
    redrawn: &'static [u8],
}

/// The redrawn movies, one per distinct original; icon movies that could
/// not be redrawn; and where the store keeps each original. A redrawn movie
/// is never freed: the title may read it for as long as it runs.
struct Kept {
    drawn: Vec<Drawn>,
    refused: Vec<Box<[u8]>>,
    stored: Vec<Stored>,
}

/// Held only to look up or change an entry: never across a call into the
/// title, a redraw or a log line.
static KEPT: Mutex<Kept> = Mutex::new(Kept {
    drawn: Vec::new(),
    refused: Vec::new(),
    stored: Vec::new(),
});

fn kept() -> MutexGuard<'static, Kept> {
    KEPT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Why the hook was not placed.
#[derive(Debug, thiserror::Error)]
pub enum Refused {
    #[error("the pointer does not lead to code of the image")]
    NotATitlePointer,
    #[error("the hook is already placed")]
    AlreadyPlaced,
    #[error(transparent)]
    Slot(#[from] SlotError),
}

/// Replaces the title's movie address pointer with [`movie_address`], which
/// answers with the icon movie redrawn in `style`. The pointer is read and
/// checked, and the title's functions kept, before it is written.
///
/// # Safety
///
/// `image` is the mapped and bound image of the build `offsets` belong to,
/// and no title thread runs yet.
pub unsafe fn install(
    image: &LoadedImage,
    offsets: HookOffsets,
    style: Style,
) -> Result<(), Refused> {
    let assign_string = image.code_address(offsets.string_assign.0)?;
    let slot = offsets.movie_address_builder.0;
    // SAFETY: no title thread runs, per the caller.
    let build_address = unsafe { image.read_pointer(slot) }?;
    let builder_offset = build_address
        .checked_sub(image.base())
        .and_then(|offset| u32::try_from(offset).ok())
        .ok_or(Refused::NotATitlePointer)?;
    if image.code_address(builder_offset).is_err() {
        return Err(Refused::NotATitlePointer);
    }

    let read_code_slot = |slot: u32| -> Result<usize, Refused> {
        // SAFETY: no title thread runs, per the caller.
        let addr = unsafe { image.read_pointer(slot) }?;
        let offset = addr
            .checked_sub(image.base())
            .and_then(|offset| u32::try_from(offset).ok())
            .ok_or(Refused::NotATitlePointer)?;
        if image.code_address(offset).is_err() {
            return Err(Refused::NotATitlePointer);
        }
        Ok(addr)
    };

    let (
        create_character,
        sprite_vtable,
        sprite_def_vtable,
        movie_data_def_vtable,
        load_task_data_vtable,
        sprite_dtor,
        advance_frame,
        execute_frame0,
        goto_frame,
        set_play_state,
    ) = if style.uses_timeline() {
        let create_addr = read_code_slot(offsets.create_character_instance.0)?;
        let dtor_addr = read_code_slot(offsets.sprite_dtor.0)?;
        let adv_addr = read_code_slot(offsets.sprite_advance_frame.0)?;
        let f0_addr = read_code_slot(offsets.sprite_execute_frame0.0)?;
        let goto_addr = image.code_address(offsets.sprite_goto_frame.0)?;
        let play_addr = image.code_address(offsets.sprite_set_play_state.0)?;
        let vtable_addr = image.base().wrapping_add(offsets.sprite_dtor.0 as usize);
        let sprite_def_vt = image
            .base()
            .wrapping_add(offsets.sprite_def_vtable.0 as usize);
        let movie_data_vt = image
            .base()
            .wrapping_add(offsets.movie_data_def_vtable.0 as usize);
        let load_task_vt = image
            .base()
            .wrapping_add(offsets.load_task_data_vtable.0 as usize);
        // SAFETY: all addresses were verified inside the image's code sections
        // and match the Scaleform `AS3Support` / `GFx::Sprite` Win64 ABI.
        unsafe {
            (
                Some(std::mem::transmute::<usize, CreateCharacterInstance>(
                    create_addr,
                )),
                vtable_addr,
                sprite_def_vt,
                movie_data_vt,
                load_task_vt,
                Some(std::mem::transmute::<usize, SpriteDtor>(dtor_addr)),
                Some(std::mem::transmute::<usize, AdvanceFrame>(adv_addr)),
                Some(std::mem::transmute::<usize, ExecuteFrame0>(f0_addr)),
                Some(std::mem::transmute::<usize, GotoFrame>(goto_addr)),
                Some(std::mem::transmute::<usize, SetPlayState>(play_addr)),
            )
        }
    } else {
        (None, 0, 0, 0, 0, None, None, None, None, None)
    };

    // SAFETY: both addresses are code of the build the offsets belong to,
    // checked to lie in its code sections, and the types are those
    // functions' arguments.
    let title = unsafe {
        Title {
            build_address: std::mem::transmute::<usize, BuildAddress>(build_address),
            assign_string: std::mem::transmute::<usize, AssignString>(assign_string),
            create_character,
            sprite_vtable,
            sprite_def_vtable,
            movie_data_def_vtable,
            load_task_data_vtable,
            sprite_dtor,
            advance_frame,
            execute_frame0,
            goto_frame,
            set_play_state,
        }
    };
    TITLE.set(title).map_err(|_| Refused::AlreadyPlaced)?;
    STYLE.set(style).map_err(|_| Refused::AlreadyPlaced)?;
    let hook: BuildAddress = movie_address;
    if style.uses_timeline() {
        // Fixed keyboard icons need the seat frames too. Only Auto observes
        // physical device changes, so a connected pad cannot change this style.
        if style == Style::KeyCaps {
            super::select_device(super::Device::Keyboard);
        }
        let create_hook: CreateCharacterInstance = create_character_instance_hook;
        let dtor_hook: SpriteDtor = sprite_dtor_hook;
        let adv_hook: AdvanceFrame = sprite_advance_frame;
        let f0_hook: ExecuteFrame0 = sprite_execute_frame0;
        // SAFETY: no title thread runs, per the caller.
        unsafe {
            image.write_pointer(offsets.create_character_instance.0, create_hook as usize)?;
            image.write_pointer(offsets.sprite_dtor.0, dtor_hook as usize)?;
            image.write_pointer(offsets.sprite_advance_frame.0, adv_hook as usize)?;
            image.write_pointer(offsets.sprite_execute_frame0.0, f0_hook as usize)?;
        }
    }
    // Publish the replacement movie only once all its frame hooks are ready.
    // SAFETY: no title thread runs yet.
    unsafe { image.write_pointer(slot, hook as usize) }?;
    Ok(())
}

/// A movie in memory, as the title's address text names it:
/// `memory:$<address, hex>,<length>,<number>:<tag>`.
#[derive(Debug, PartialEq, Eq)]
struct InMemory<'a> {
    address: usize,
    len: usize,
    tag: &'a str,
}

impl<'a> InMemory<'a> {
    /// `None` when the text names no movie, or one shorter than a movie's
    /// header or larger than this module copies.
    fn parse(text: &'a str) -> Option<Self> {
        let (fields, tag) = text.strip_prefix("memory:$")?.split_once(':')?;
        let mut fields = fields.split(',');
        let address = usize::from_str_radix(fields.next()?, 16).ok()?;
        let len: usize = fields.next()?.parse().ok()?;
        (address != 0 && (gfx::HEADER_BYTES..=LARGEST_MOVIE_BYTES).contains(&len)).then_some(Self {
            address,
            len,
            tag,
        })
    }
}

/// The address text for one of our movies, tagged with the name the movie
/// was asked for by. With the store's own tag in the text instead, the
/// title's screen stayed black (Series 1.0.2.1, measured).
fn address_text(movie: &[u8], name: &str) -> Option<CString> {
    CString::new(format!(
        "memory:${:016X},{},0:jaxe:{name}",
        movie.as_ptr().addr(),
        movie.len()
    ))
    .ok()
}

/// The text of a UI runtime string, read into a buffer of our own.
struct UiText {
    bytes: [u8; TEXT_BUFFER_BYTES],
    len: usize,
}

impl UiText {
    fn as_str(&self) -> &str {
        self.bytes
            .get(..self.len)
            .and_then(|text| std::str::from_utf8(text).ok())
            .unwrap_or_default()
    }

    /// The text of `string`. `None` when it is empty, does not fit the
    /// buffer with its NUL, or is not UTF-8.
    ///
    /// # Safety
    ///
    /// `string` is a live UI runtime string that no other thread changes.
    unsafe fn read(string: UiString) -> Option<Self> {
        let block = string.0 & !STRING_FLAG_MASK;
        if !(0x10000..=0x0000_7FFF_FFFF_FFFF).contains(&block) {
            return None;
        }
        let from = block.checked_add(STRING_TEXT_OFFSET_BYTES)? as *const u8;
        let mut text = Self {
            bytes: [0; TEXT_BUFFER_BYTES],
            len: 0,
        };
        for at in 0..TEXT_BUFFER_BYTES {
            // SAFETY: the text ends in a NUL, and the read stops at it.
            let byte = unsafe { from.add(at).read() };
            if byte == 0 {
                text.len = at;
                let valid = std::str::from_utf8(text.bytes.get(..at)?).is_ok();
                return (valid && at > 0).then_some(text);
            }
            *text.bytes.get_mut(at)? = byte;
        }
        None
    }
}

/// A copy of the movie at `memory`; `None` when its header does not name
/// an uncompressed movie of that length.
///
/// # Safety
///
/// `memory` names bytes the title holds readable for this call.
unsafe fn copy_of(memory: &InMemory) -> Option<Box<[u8]>> {
    let from = memory.address as *const u8;
    // SAFETY: the first bytes of the ones the title names; `InMemory`
    // names at least a header's worth.
    let header = unsafe { from.cast::<[u8; gfx::HEADER_BYTES]>().read_unaligned() };
    if !gfx::names_movie(&header, memory.len) {
        return None;
    }
    let mut copy = Vec::with_capacity(memory.len);
    // SAFETY: the title names these bytes, and the copy has room for them;
    // they are copied, since the store reuses its buffer.
    unsafe {
        from.copy_to_nonoverlapping(copy.as_mut_ptr(), memory.len);
        copy.set_len(memory.len);
    }
    Some(copy.into_boxed_slice())
}

/// The redrawn copy of `original`, drawn once for each distinct original.
/// `None` when it is not the icon movie or cannot be drawn; an icon movie
/// that cannot be drawn is remembered, and not tried again.
fn redrawn(original: Box<[u8]>) -> Option<&'static [u8]> {
    let drawn_before = |kept: &Kept| {
        kept.drawn
            .iter()
            .find(|drawn| drawn.original == original)
            .map(|drawn| drawn.redrawn)
    };
    {
        let kept = kept();
        if let Some(redrawn) = drawn_before(&kept) {
            return Some(redrawn);
        }
        if kept.refused.contains(&original) {
            return None;
        }
        if kept.drawn.len() >= MOST_DRAWN {
            drop(kept);
            warn_once(Warning::TooManyMovies);
            return None;
        }
    }
    let fonts = OnceCell::new();
    let glyph = |character| fonts.get_or_init(Fonts::open).glyph(character);
    let style = STYLE.get().copied().unwrap_or(Style::KeyCaps);
    let warning = match style.redraw(&original, &glyph) {
        Ok(drawn) => {
            let drawn = drawn.into_boxed_slice();
            let mut kept = kept();
            if let Some(redrawn) = drawn_before(&kept) {
                return Some(redrawn);
            }
            let redrawn: &'static [u8] = Box::leak(drawn);
            kept.drawn.push(Drawn { original, redrawn });
            drop(kept);
            match style {
                Style::KeyCaps => tracing::info!(
                    bytes = redrawn.len(),
                    "prompts: key caps drawn into the icon movie"
                ),
                Style::PlayStation => tracing::info!(
                    bytes = redrawn.len(),
                    "prompts: PlayStation symbols drawn into the icon movie"
                ),
                Style::Auto => tracing::info!(
                    bytes = redrawn.len(),
                    initial_device = super::FIRST_DEVICE.get().copied(),
                    "prompts: dynamic 3-style (Xbox/PS/KBM) icon movie built"
                ),
            }
            return Some(redrawn);
        }
        Err(Refusal::NotIconMovie) => return None,
        Err(Refusal::Unreadable) => Warning::Unreadable,
        Err(Refusal::NothingDrawn) => Warning::NothingDrawn,
    };
    let mut kept = kept();
    if kept.refused.len() < MOST_DRAWN && !kept.refused.contains(&original) {
        kept.refused.push(original);
    }
    drop(kept);
    warn_once(warning);
    None
}

/// Keeps a redrawn copy of the movie at `memory` when it is the icon movie,
/// and forgets what the store kept under its tag before.
///
/// # Safety
///
/// `memory` names bytes the title holds readable for this call.
unsafe fn keep(memory: &InMemory) {
    // SAFETY: forwarded from the caller.
    let redrawn = unsafe { copy_of(memory) }.and_then(redrawn);
    let mut kept = kept();
    kept.stored.retain(|stored| stored.tag != memory.tag);
    let Some(redrawn) = redrawn else {
        return;
    };
    if kept.stored.len() >= MOST_STORED {
        kept.stored.remove(0);
    }
    kept.stored.push(Stored {
        tag: memory.tag.to_owned(),
        address: memory.address,
        len: memory.len,
        redrawn,
    });
}

/// The redrawn copy of the movie the store keeps at `memory`.
fn served(memory: &InMemory) -> Option<&'static [u8]> {
    kept()
        .stored
        .iter()
        .find(|stored| {
            stored.tag == memory.tag && stored.address == memory.address && stored.len == memory.len
        })
        .map(|stored| stored.redrawn)
}

/// Answers a movie that loads the icon movie by name with our copy.
fn serve(title: &Title, out: *mut UiString, name: UiString, memory: &InMemory) {
    let Some(movie) = served(memory) else {
        return;
    };
    // SAFETY: the name in the caller's record, owned by the caller.
    let Some(text) =
        unsafe { UiText::read(name) }.and_then(|name| address_text(movie, name.as_str()))
    else {
        return;
    };
    // SAFETY: the title's own string assignment on the answer string, the
    // way the title's function has just assigned it; the text is copied.
    unsafe { (title.assign_string)(out, text.as_ptr()) };
    if !SERVED.swap(true, Ordering::Relaxed) {
        match STYLE.get().copied().unwrap_or(Style::KeyCaps) {
            Style::KeyCaps => {
                tracing::info!("prompts: the title loads the icon movie with key caps");
            }
            Style::PlayStation => {
                tracing::info!("prompts: the title loads the icon movie with PlayStation symbols");
            }
            Style::Auto => {
                tracing::info!("prompts: the title loads the dynamic auto-switching icon movie");
            }
        }
    }
}

/// The title's movie address function, with the icon movie's address
/// replaced by our copy's.
///
/// The UI runtime calls it from any thread that loads a movie. It takes the
/// [`KEPT`] lock to look up or change an entry, and redraws a movie the
/// store hands over outside it.
extern "system" fn movie_address(this: *mut c_void, out: *mut UiString, location: *const Location) {
    let Some(title) = TITLE.get() else {
        return;
    };
    // SAFETY: the title's own function with the title's own arguments.
    unsafe { (title.build_address)(this, out, location) };
    if out.is_null() || location.is_null() {
        return;
    }
    // SAFETY: the caller's record and its answer string, which the caller
    // owns for this call.
    let (Location { kind, name }, answer) =
        unsafe { (location.read_unaligned(), out.read_unaligned()) };
    let Ok(request) = Request::try_from(kind) else {
        return;
    };
    // SAFETY: the answer the title has just assigned, owned by the caller.
    let Some(answer) = (unsafe { UiText::read(answer) }) else {
        return;
    };
    let Some(memory) = InMemory::parse(answer.as_str()) else {
        return;
    };
    match request {
        // SAFETY: the store has just read the movie into the bytes it names.
        Request::HandedOver => unsafe { keep(&memory) },
        Request::LoadedByAMovie => serve(title, out, name, &memory),
    }
}

/// Reads the `FileURL` string from a verified `GFx::MovieDataDef*`.
///
/// # Safety
///
/// `movie_data` is a live, valid pointer on the UI thread.
unsafe fn read_movie_data_url(movie_data: usize, title: &Title) -> Option<UiText> {
    if !(0x10000..=0x0000_7FFF_FFFF_FFFF).contains(&movie_data)
        || title.movie_data_def_vtable == 0
        || title.load_task_data_vtable == 0
    {
        return None;
    }
    // Verify `MovieDataDef` vtable before reading `+0x40`.
    // SAFETY: caller ensures `movie_data` is a live polymorphic Scaleform object.
    let vt = unsafe { *(movie_data as *const usize) };
    if vt != title.movie_data_def_vtable {
        return None;
    }
    // SAFETY: `MovieDataDef (+0x40) -> LoadTaskData*`.
    let load_task =
        unsafe { *(movie_data.wrapping_add(MOVIE_DATA_LOAD_TASK_OFFSET) as *const usize) };
    if !(0x10000..=0x0000_7FFF_FFFF_FFFF).contains(&load_task) {
        return None;
    }
    // Verify `LoadTaskData` vtable before reading `+0x48`.
    // SAFETY: `load_task` is a live `LoadTaskData*`.
    if unsafe { *(load_task as *const usize) } != title.load_task_data_vtable {
        return None;
    }
    // SAFETY: `LoadTaskData (+0x48) -> FileURL (UiString)`.
    let url = unsafe { *(load_task.wrapping_add(LOAD_TASK_URL_OFFSET) as *const UiString) };
    unsafe { UiText::read(url) }
}

/// Checks whether `sprite` is one of our auto-switching icon sprites.
///
/// Verifies `SpriteDef::vtable` before reading `SpriteDef::pMovieDef` (`+0x20`)
/// and `FrameCount` (`+0x30`), rejecting root sprites whose `pDef` is a
/// `MovieDataDef` rather than a `SpriteDef`.
///
/// # Safety
///
/// `sprite` is a live, non-null `Scaleform::GFx::Sprite*` on the UI thread.
unsafe fn is_our_icon_sprite(sprite: *mut c_void, title: &Title) -> bool {
    if title.sprite_def_vtable == 0 {
        return false;
    }
    let base = sprite.addr();
    // SAFETY: `Sprite::pDef` (`TimelineDef*`) at `+0x110`.
    let p_def = unsafe { *(base.wrapping_add(SPRITE_DEF_OFFSET) as *const usize) };
    if !(0x10000..=0x0000_7FFF_FFFF_FFFF).contains(&p_def) {
        return false;
    }
    // Only `SpriteDef` (`0x663_74b0`) has `pMovieDef` at `+0x20` and `FrameCount` at `+0x30`;
    // root sprites carry a `MovieDataDef*` here whose `+0x20` is a secondary vtable.
    // SAFETY: `p_def` is a live polymorphic `TimelineDef*`.
    if unsafe { *(p_def as *const usize) } != title.sprite_def_vtable {
        return false;
    }
    // Fast reject: 99%+ of sprites do not have exactly [`AUTO_ICON_FRAMES`] frames.
    // SAFETY: `SpriteDef::FrameCount` (`u32`) at `+0x30`.
    let frames = unsafe { *(p_def.wrapping_add(SPRITE_DEF_FRAME_COUNT_OFFSET) as *const u32) };
    if frames != AUTO_ICON_FRAMES {
        return false;
    }
    // Primary check: `SpriteDef::pMovieDef` (`MovieDataDef*`) at `pDef + 0x20`.
    // SAFETY: `SpriteDef` layout verified in `FUN_1417b3f90` / `FUN_1417b3ed0`.
    let movie_data = unsafe { *(p_def.wrapping_add(SPRITE_DEF_MOVIE_DATA_OFFSET) as *const usize) };
    // Movie addresses can be reused after unload, so check the live URL.
    // SAFETY: the live sprite definition owns its movie data.
    unsafe { read_movie_data_url(movie_data, title) }
        .is_some_and(|url| url.as_str().contains(":jaxe:"))
}

/// Returns the owning `MovieImpl*` of `sprite`, or `0` if unavailable.
///
/// # Safety
///
/// `sprite` is a live, non-null `Scaleform::GFx::Sprite*`.
unsafe fn sprite_movie_impl(sprite: *mut c_void) -> usize {
    let base = sprite.addr();
    // SAFETY: `Sprite::pASRoot` at `+0x20`, `ASRoot::pMovieImpl` at `+0x10`.
    let as_root = unsafe { *(base.wrapping_add(SPRITE_AS_ROOT_OFFSET) as *const usize) };
    if as_root < 0x10000 {
        return 0;
    }
    unsafe { *(as_root.wrapping_add(AS_ROOT_MOVIE_IMPL_OFFSET) as *const usize) }
}

/// Switches `sprite` to physical frame `want` once frame zero
/// has executed (`flags & 0x0020 != 0`) and the sprite is not unloaded.
/// Returns `true` when `sprite` is now on `want`.
///
/// # Safety
///
/// `sprite` is a live icon `GFx::Sprite*` on its owning `MovieImpl`'s thread.
unsafe fn sync_icon_sprite(sprite: *mut c_void, want: u32, title: &Title) -> bool {
    let Some(goto_frame) = title.goto_frame else {
        return false;
    };
    let base = sprite.addr();
    // SAFETY: reading sprite flags (`+0x6a`) and depth (`+0x2c`).
    // - `0x0020` (bit 5): set by `FUN_141158d00` once Frame 0 tags have executed.
    // - `0x0800` (bit 11): timeline-enabled bit required by `GFx::Sprite::GotoFrame`
    //   (`FUN_140b57320`) and `ExecuteFrameTags` (`FUN_14518a910`). Icon classes in
    //   `input_icons.gfx` extend `flash.display.Sprite` so AS3 leaves bit 11 clear
    //   even though the underlying `GFx::Sprite` is a multi-frame MovieClip.
    // - `0x1000` (bit 12): unloaded.
    let ready_flags = || {
        // SAFETY: the owner keeps the sprite live through the call, but a
        // timeline operation can unload it or detach it from its display list.
        let flags = unsafe { *(base.wrapping_add(SPRITE_FLAGS_OFFSET) as *const u16) };
        let depth = unsafe { *(base.wrapping_add(0x2c) as *const i32) };
        let frame0_done = flags & (0x0020 | 0x0800) != 0;
        (frame0_done && flags & 0x1000 == 0 && depth >= -1).then_some(flags)
    };
    let Some(flags) = ready_flags() else {
        return false;
    };
    let newly_enabled = flags & 0x0800 == 0;
    if newly_enabled {
        // SAFETY: enabling `GotoFrame` / `ExecuteFrameTags` on our multi-frame icon sprite.
        unsafe { *(base.wrapping_add(SPRITE_FLAGS_OFFSET) as *mut u16) = flags | 0x0800 };
    }
    // SAFETY: these fields belong to the live sprite on the owning UI thread.
    let frame = || unsafe { *(base.wrapping_add(SPRITE_CURRENT_FRAME_OFFSET) as *const u32) };
    let playing = || unsafe { *(base.wrapping_add(SPRITE_PLAY_STATE_OFFSET) as *const u32) == 0 };
    let cur = frame();
    if cur == want && !playing() {
        return true;
    }
    // Frame zero holds the initial style. A prompt may be replaced before
    // another advance, so give a missed initial jump one retry after stopping.
    let attempts = if cur == 0 && want != 0 && (newly_enabled || playing()) {
        2
    } else {
        1
    };
    for _ in 0..attempts {
        if cur != want {
            // SAFETY: calling verified `GFx::Sprite::GotoFrame` on the owning UI thread.
            unsafe { goto_frame(sprite, want) };
            if ready_flags().is_none() {
                return false;
            }
        }
        // The frames are alternatives, never an animation. Check playback even
        // after GotoFrame, including when it left the sprite on frame zero.
        if playing() {
            if let Some(set_play_state) = title.set_play_state {
                // SAFETY: calling verified `GFx::Sprite::SetPlayState` on UI thread.
                unsafe { set_play_state(sprite, 1) };
                if ready_flags().is_none() || playing() {
                    return false;
                }
            } else {
                // SAFETY: fallback direct write to `PlayState`.
                unsafe { *(base.wrapping_add(SPRITE_PLAY_STATE_OFFSET) as *mut u32) = 1 };
            }
        }
        let after = frame();
        if after == want {
            if cur != want && !LOGGED_FIRST_SWAP.swap(true, Ordering::Relaxed) {
                tracing::info!(
                    from = cur,
                    to = want,
                    after,
                    "prompts: live icon sprite switched frame"
                );
            }
            return true;
        }
        if after != 0 {
            return false;
        }
    }
    false
}

// Text-field icons may stop advancing after frame zero.
fn register(sprite: usize, movie_impl: usize, last_frame: u32) {
    if movie_impl == 0 {
        return;
    }
    let mut live = LIVE_SPRITES.lock().unwrap_or_else(PoisonError::into_inner);
    let entry = LiveSprite {
        sprite,
        movie_impl,
        last_frame,
    };
    if let Some(old) = live.iter_mut().find(|e| e.sprite == sprite) {
        *old = entry;
    } else {
        live.push(entry);
    }
    LIVE_COUNT.store(live.len(), Ordering::Release);
    SYNCED.store(u8::MAX, Ordering::Release);
}

/// The owner serializes advances and sprite destruction. Never hold the
/// registry lock across title code or keep a batch of addresses across calls.
unsafe fn sweep_movie_icons(movie_impl: usize, want: u32, title: &Title) {
    if movie_impl == 0 {
        return;
    }
    sweep(&LIVE_SPRITES, &SYNCED, movie_impl, want, |addr| {
        // SAFETY: the owner unregisters sprites before freeing them.
        unsafe { sync_icon_sprite(addr as *mut c_void, want, title) }
    });
}

fn sweep(
    sprites: &Mutex<Vec<LiveSprite>>,
    synced: &AtomicU8,
    movie_impl: usize,
    want: u32,
    mut apply: impl FnMut(usize) -> bool,
) {
    // A newly created icon may still be waiting for its frame-zero tags.
    // Retry on a later advance without spinning or blocking sibling icons.
    let mut deferred = Vec::new();
    loop {
        let addr = {
            let mut live = sprites.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(entry) = live.iter_mut().find(|e| {
                e.movie_impl == movie_impl && e.last_frame != want && !deferred.contains(&e.sprite)
            }) else {
                if live.iter().all(|e| e.last_frame == want) {
                    synced.store(want as u8, Ordering::Release);
                }
                return;
            };
            synced.store(u8::MAX, Ordering::Release);
            entry.last_frame = want;
            entry.sprite
        };
        if !apply(addr) {
            deferred.push(addr);
            let mut live = sprites.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(entry) = live
                .iter_mut()
                .find(|e| e.sprite == addr && e.movie_impl == movie_impl && e.last_frame == want)
            {
                entry.last_frame = u32::MAX;
                synced.store(u8::MAX, Ordering::Release);
            }
        }
    }
}

extern "system" fn create_character_instance_hook(
    this: *mut c_void,
    movie_impl: *mut c_void,
    create_info: *const c_void,
    parent: *mut c_void,
    rid: *const u32,
    kind: i32,
) -> *mut c_void {
    let Some(title) = TITLE.get() else {
        return std::ptr::null_mut();
    };
    let Some(orig) = title.create_character else {
        return std::ptr::null_mut();
    };
    // SAFETY: forward directly to `AS3Support::CreateCharacterInstance`.
    let obj = unsafe { orig(this, movie_impl, create_info, parent, rid, kind) };
    if !obj.is_null() && title.sprite_vtable != 0 {
        // Check vtable first so Shapes/TextFields/Buttons are rejected in 1 load.
        // SAFETY: `obj` is a freshly constructed polymorphic `DisplayObjectBase*`.
        let vtable = unsafe { *(obj as *const usize) };
        if vtable == title.sprite_vtable && unsafe { is_our_icon_sprite(obj, title) } {
            register(obj.addr(), movie_impl.addr(), u32::MAX);
        }
    }
    obj
}

/// `GFx::Sprite::ExecuteFrame0Events` vtable hook (`+0x390`): registers every
/// newly instantiated button icon sprite and immediately switches it
/// to the active input device's frame.
extern "system" fn sprite_execute_frame0(sprite: *mut c_void) {
    let Some(title) = TITLE.get() else {
        return;
    };
    let Some(orig) = title.execute_frame0 else {
        return;
    };
    // SAFETY: forward to the title's original `ExecuteFrame0Events` first so
    // frame 0 display list entries and render nodes are created.
    unsafe { orig(sprite) };
    if sprite.is_null() {
        return;
    }
    // SAFETY: `sprite` is a live `GFx::Sprite*` on the UI thread.
    if !unsafe { is_our_icon_sprite(sprite, title) } {
        return;
    }
    let want = super::movie_frame(super::visible_frame());
    // SAFETY: `sprite` is live on its owning `MovieImpl`'s thread.
    let movie_impl = unsafe { sprite_movie_impl(sprite) };
    let synced = unsafe { sync_icon_sprite(sprite, want, title) };
    register(
        sprite.addr(),
        movie_impl,
        if synced { want } else { u32::MAX },
    );
}

/// `GFx::Sprite::~Sprite` deleting destructor vtable hook (`+0x000`): unregisters
/// destroyed icon sprites from [`LIVE_SPRITES`] before memory is freed.
extern "system" fn sprite_dtor_hook(sprite: *mut c_void, flags: i32) -> *mut c_void {
    let Some(title) = TITLE.get() else {
        return sprite;
    };
    if !sprite.is_null() && LIVE_COUNT.load(Ordering::Acquire) > 0 {
        let mut live = LIVE_SPRITES.lock().unwrap_or_else(PoisonError::into_inner);
        live.retain(|e| e.sprite != sprite.addr());
        LIVE_COUNT.store(live.len(), Ordering::Release);
    }
    let Some(orig_dtor) = title.sprite_dtor else {
        return sprite;
    };
    // SAFETY: forwarding to the title's original `GFx::Sprite::~Sprite`.
    unsafe { orig_dtor(sprite, flags) }
}

/// Synchronize this movie on demand. Leave other sprites’ timelines alone.
extern "system" fn sprite_advance_frame(sprite: *mut c_void, next_frame: u8, frame_pos: f32) {
    let Some(title) = TITLE.get() else {
        return;
    };
    let Some(orig_advance) = title.advance_frame else {
        return;
    };
    if !sprite.is_null() {
        let want = super::movie_frame(super::visible_frame());
        // SAFETY: this sprite is live on the owning movie's UI thread.
        if unsafe { is_our_icon_sprite(sprite, title) } {
            unsafe { sync_icon_sprite(sprite, want, title) };
            return;
        }
        if SYNCED.load(Ordering::Acquire) != want as u8 {
            // SAFETY: update only icons from the currently advancing movie.
            unsafe { sweep_movie_icons(sprite_movie_impl(sprite), want, title) };
        }
    }
    // SAFETY: forwarding non-icon sprite to the title's original `GFx::Sprite::AdvanceFrame`.
    unsafe { orig_advance(sprite, next_frame, frame_pos) };
}

#[cfg(test)]
mod tests {
    use std::ffi::{CStr, c_char, c_void};
    use std::sync::Mutex;

    use super::super::fixtures::{icon_movie, known_icons};
    use super::{
        InMemory, LARGEST_MOVIE_BYTES, Location, Request, TEXT_BUFFER_BYTES, TITLE, Title,
        UiString, UiText, address_text, movie_address,
    };

    #[test]
    fn unready_icon_retries_without_blocking_its_sibling() {
        use super::{AtomicU8, LiveSprite, Ordering, sweep};
        let icons = Mutex::new(
            vec![1, 2]
                .into_iter()
                .map(|sprite| LiveSprite {
                    sprite,
                    movie_impl: 3,
                    last_frame: 0,
                })
                .collect(),
        );
        let synced = AtomicU8::new(0);
        let mut calls = Vec::new();
        sweep(&icons, &synced, 3, 2, |addr| {
            calls.push(addr);
            addr != 1
        });
        assert_eq!(calls, [1, 2]);
        assert_eq!(synced.load(Ordering::Acquire), u8::MAX);
        sweep(&icons, &synced, 3, 2, |addr| {
            calls.push(addr);
            true
        });
        assert_eq!(calls, [1, 2, 1]);
        assert_eq!(synced.load(Ordering::Acquire), 2);
    }

    /// A UI runtime string block: twelve bytes of header, then the text and
    /// its NUL, in words so that it is aligned like the title's.
    fn block(text: &[u8]) -> Vec<u64> {
        let mut bytes = vec![0u8; 12];
        bytes.extend(text);
        bytes.push(0);
        bytes.resize(bytes.len().next_multiple_of(8), 0);
        let (words, _) = bytes.as_chunks::<8>();
        words.iter().map(|word| u64::from_le_bytes(*word)).collect()
    }

    fn string(block: &[u64]) -> UiString {
        UiString(block.as_ptr().addr())
    }

    #[test]
    fn an_address_in_memory_gives_its_address_length_and_tag() {
        assert_eq!(
            InMemory::parse("memory:$00000000DEADBEEF,300,0:tag-one"),
            Some(InMemory {
                address: 0xDEAD_BEEF,
                len: 300,
                tag: "tag-one",
            })
        );
    }

    #[test]
    fn other_addresses_are_not_in_memory() {
        for text in [
            "disk:/our/movie",
            "memory:$0000000000000000,10,0:tag",
            "memory:$00000000DEADBEEF,0,0:tag",
            "memory:$00000000DEADBEEF,7,0:tag",
            "memory:$00000000DEADBEEF,ten,0:tag",
            "memory:$00000000DEADBEEF,10,0",
            "memory:$XYZ,10,0:tag",
        ] {
            assert_eq!(InMemory::parse(text), None, "{text}");
        }
        let too_large = format!("memory:$00000000DEADBEEF,{},0:tag", LARGEST_MOVIE_BYTES + 1);
        assert_eq!(InMemory::parse(&too_large), None);
        assert!(InMemory::parse("memory:$00000000DEADBEEF,8,0:tag").is_some());
    }

    #[test]
    fn our_address_text_parses_back_to_our_movie() {
        let movie = [1u8; 9];

        let text = address_text(&movie, "our.movie").unwrap();

        assert_eq!(
            InMemory::parse(text.to_str().unwrap()),
            Some(InMemory {
                address: movie.as_ptr().addr(),
                len: 9,
                tag: "jaxe:our.movie",
            })
        );
    }

    #[test]
    fn a_string_gives_its_text_whatever_its_flag_bits() {
        let block = block(b"memory:$1,2,0:tag");

        // SAFETY: the block is ours and ends in a NUL.
        let read = unsafe { UiText::read(UiString(block.as_ptr().addr() | 2)) };

        assert_eq!(read.as_ref().map(UiText::as_str), Some("memory:$1,2,0:tag"));
    }

    #[test]
    fn a_null_an_empty_an_overlong_or_a_wrapping_string_gives_nothing() {
        let empty = block(b"");
        let longest = block(&[b'a'; TEXT_BUFFER_BYTES - 1]);
        let overlong = block(&[b'a'; TEXT_BUFFER_BYTES]);

        // SAFETY: a null string and one whose text would start past the end
        // of the address space are not read; the blocks are ours, end in a
        // NUL and are read no further than it.
        let read = unsafe {
            [
                UiText::read(UiString(1)).is_some(),
                UiText::read(UiString(usize::MAX)).is_some(),
                UiText::read(string(&empty)).is_some(),
                UiText::read(string(&longest)).is_some(),
                UiText::read(string(&overlong)).is_some(),
            ]
        };

        assert_eq!(read, [false, false, false, true, false]);
    }

    #[test]
    fn only_two_kinds_of_request_are_acted_on() {
        assert_eq!(Request::try_from(0), Ok(Request::HandedOver));
        assert_eq!(Request::try_from(3), Ok(Request::LoadedByAMovie));
        for kind in [1, 2, 4, u32::MAX] {
            assert_eq!(Request::try_from(kind), Err(kind));
        }
    }

    /// A stand-in for the title's function: the answer is the string its
    /// first argument names.
    unsafe extern "system" fn build_address(
        this: *mut c_void,
        out: *mut UiString,
        _: *const Location,
    ) {
        // SAFETY: the test passes a live answer slot.
        unsafe { out.write(UiString(this.addr())) };
    }

    static ASSIGNED: Mutex<Vec<String>> = Mutex::new(Vec::new());

    /// A stand-in for the title's string assignment: it records the text.
    unsafe extern "system" fn assign_string(_: *mut UiString, text: *const c_char) {
        // SAFETY: the hook passes NUL-terminated text.
        let text = unsafe { CStr::from_ptr(text) }.to_str().unwrap().to_owned();
        ASSIGNED.lock().unwrap().push(text);
    }

    /// Asks the hook as the UI runtime would: `kind` of request, the name
    /// `name` names, and the store's answer `answer` names. Returns the
    /// texts the hook assigned.
    fn ask(kind: u32, name: &[u64], answer: &[u64]) -> Vec<String> {
        let location = Location {
            kind,
            name: string(name),
        };
        let mut out = UiString(0);
        movie_address(
            answer.as_ptr().cast_mut().cast(),
            &raw mut out,
            &raw const location,
        );
        assert_eq!(out.0, answer.as_ptr().addr());
        std::mem::take(&mut *ASSIGNED.lock().unwrap())
    }

    fn in_memory(movie: &[u8], tag: &str) -> Vec<u64> {
        block(
            format!(
                "memory:${:016X},{},0:{tag}",
                movie.as_ptr().addr(),
                movie.len()
            )
            .as_bytes(),
        )
    }

    fn test_title() -> Title {
        Title {
            build_address,
            assign_string,
            create_character: None,
            sprite_vtable: 0,
            sprite_def_vtable: 0,
            movie_data_def_vtable: 0,
            load_task_data_vtable: 0,
            sprite_dtor: None,
            advance_frame: None,
            execute_frame0: None,
            goto_frame: None,
            set_play_state: None,
        }
    }

    unsafe extern "system" fn set_play_state(sprite: *mut c_void, state: u32) {
        // SAFETY: all test sprites are aligned and cover the play state field.
        unsafe {
            sprite
                .byte_add(super::SPRITE_PLAY_STATE_OFFSET)
                .cast::<u32>()
                .write(state)
        };
    }

    #[test]
    fn new_keyboard_icon_recovers_a_deferred_jump_on_the_first_update() {
        use super::{SPRITE_CURRENT_FRAME_OFFSET, SPRITE_FLAGS_OFFSET, SPRITE_PLAY_STATE_OFFSET};
        // The first jump leaves the sprite playing on its Xbox frame. A stopped
        // sprite accepts the request. Count calls in the fixture's unused prefix.
        unsafe extern "system" fn jump(sprite: *mut c_void, frame: u32) {
            // SAFETY: the aligned fixture spans the counter and both sprite fields.
            unsafe {
                *sprite.cast::<u32>() += 1;
                if *sprite.byte_add(SPRITE_PLAY_STATE_OFFSET).cast::<u32>() == 1 {
                    sprite
                        .byte_add(SPRITE_CURRENT_FRAME_OFFSET)
                        .cast::<u32>()
                        .write(frame);
                }
            }
        }
        let title = Title {
            goto_frame: Some(jump),
            set_play_state: Some(set_play_state),
            ..test_title()
        };
        for flags in [0x20, 0x820] {
            let mut sprite = [0u32; 80];
            let ptr = sprite.as_mut_ptr().cast::<c_void>();
            // SAFETY: the buffer covers every field the UI hook uses.
            unsafe {
                ptr.byte_add(SPRITE_FLAGS_OFFSET).cast::<u16>().write(flags);
                assert!(super::sync_icon_sprite(ptr, 2, &title));
                assert_eq!(sprite[SPRITE_CURRENT_FRAME_OFFSET / 4], 2);
                assert_eq!(sprite[0], 2);
                // No further work on a stable icon. A deliberate switch still works.
                for (want, calls) in [(2, 2), (1, 3), (0, 4), (2, 5)] {
                    assert!(super::sync_icon_sprite(ptr, want, &title));
                    assert_eq!(sprite[SPRITE_CURRENT_FRAME_OFFSET / 4], want);
                    assert_eq!(sprite[0], calls);
                }
            }
        }
    }

    #[test]
    fn a_successful_jump_that_leaves_the_timeline_playing_is_stopped() {
        use super::{SPRITE_CURRENT_FRAME_OFFSET, SPRITE_FLAGS_OFFSET, SPRITE_PLAY_STATE_OFFSET};
        unsafe extern "system" fn jump(sprite: *mut c_void, frame: u32) {
            // SAFETY: both fields are within the aligned sprite below.
            unsafe {
                sprite
                    .byte_add(SPRITE_CURRENT_FRAME_OFFSET)
                    .cast::<u32>()
                    .write(frame);
                sprite
                    .byte_add(SPRITE_PLAY_STATE_OFFSET)
                    .cast::<u32>()
                    .write(0);
            }
        }
        let title = Title {
            goto_frame: Some(jump),
            set_play_state: Some(set_play_state),
            ..test_title()
        };
        let mut sprite = [0u32; 80];
        let ptr = sprite.as_mut_ptr().cast::<c_void>();
        // SAFETY: the fixture is live and covers every accessed field.
        unsafe {
            ptr.byte_add(SPRITE_FLAGS_OFFSET).cast::<u16>().write(0x20);
            for want in [2, 1, 0, 2] {
                assert!(super::sync_icon_sprite(ptr, want, &title));
                assert_eq!(sprite[SPRITE_CURRENT_FRAME_OFFSET / 4], want);
                assert_eq!(sprite[SPRITE_PLAY_STATE_OFFSET / 4], 1);
            }
        }
    }

    #[test]
    fn a_deferred_icon_retries_once_and_leaves_unloaded_sprites_alone() {
        use super::{SPRITE_FLAGS_OFFSET, SPRITE_PLAY_STATE_OFFSET};
        unsafe extern "system" fn refuse(sprite: *mut c_void, _: u32) {
            // SAFETY: the aligned fixtures reserve their first word for a call count.
            unsafe { *sprite.cast::<u32>() += 1 };
        }
        unsafe extern "system" fn unload(sprite: *mut c_void, frame: u32) {
            // SAFETY: the same fixtures also cover the flags.
            unsafe {
                refuse(sprite, frame);
                *sprite.byte_add(SPRITE_FLAGS_OFFSET).cast::<u16>() |= 0x1000;
            }
        }
        let mut title = Title {
            goto_frame: Some(refuse),
            ..test_title()
        };
        let mut sprite = [0u32; 80];
        let ptr = sprite.as_mut_ptr().cast::<c_void>();
        // SAFETY: the buffer covers every field the UI hook uses.
        unsafe {
            assert!(!super::sync_icon_sprite(ptr, 2, &title));
            assert_eq!(sprite[0], 0);
            ptr.byte_add(SPRITE_FLAGS_OFFSET).cast::<u16>().write(0x20);
            assert!(!super::sync_icon_sprite(ptr, 2, &title));
            assert_eq!(sprite[0], 2);
            assert_eq!(sprite[SPRITE_PLAY_STATE_OFFSET / 4], 1);
            // A persistent refusal gets only the regular retry on a later advance.
            assert!(!super::sync_icon_sprite(ptr, 2, &title));
            assert_eq!(sprite[0], 3);
            title.goto_frame = Some(unload);
            set_play_state(ptr, 0);
            ptr.byte_add(SPRITE_FLAGS_OFFSET).cast::<u16>().write(0x20);
            assert!(!super::sync_icon_sprite(ptr, 2, &title));
            assert_eq!(sprite[0], 4);
            assert_eq!(sprite[SPRITE_PLAY_STATE_OFFSET / 4], 0);
        }
    }

    #[test]
    fn stopped_icons_follow_only_their_own_movie() {
        unsafe extern "system" fn jump(sprite: *mut c_void, frame: u32) {
            // SAFETY: this test supplies an aligned buffer covering the frame field.
            unsafe {
                sprite
                    .byte_add(super::SPRITE_CURRENT_FRAME_OFFSET)
                    .cast::<u32>()
                    .write(frame)
            };
        }
        unsafe extern "system" fn not_ready(_: *mut c_void, _: u32) {}
        let mut title = Title {
            goto_frame: Some(not_ready),
            ..test_title()
        };
        let mut sprite = [0u32; 80];
        let ptr = sprite.as_mut_ptr();
        // SAFETY: this buffer covers all fields read by sync_icon_sprite.
        unsafe {
            ptr.byte_add(super::SPRITE_FLAGS_OFFSET)
                .cast::<u16>()
                .write(0x20)
        };
        let frame = super::SPRITE_CURRENT_FRAME_OFFSET / 4;
        super::register(ptr.addr(), 10, 0);
        // SAFETY: the test owns the only registered sprite and keeps it alive.
        unsafe { super::sweep_movie_icons(11, 1, &title) };
        assert_eq!(sprite[frame], 0);
        // GotoFrame can leave the stopped icon on its old frame. A later
        // advance must retry even when the active device has not changed.
        // SAFETY: the registered sprite belongs to movie 10.
        unsafe { super::sweep_movie_icons(10, 1, &title) };
        assert_eq!(sprite[frame], 0);
        assert_ne!(super::SYNCED.load(super::Ordering::Acquire), 1);
        title.goto_frame = Some(jump);
        for want in [1, 2, 3, 1, 0] {
            // SAFETY: the registered sprite belongs to movie 10.
            unsafe { super::sweep_movie_icons(10, want, &title) };
            assert_eq!(sprite[frame], want);
        }
        super::LIVE_SPRITES.lock().unwrap().clear();
        super::LIVE_COUNT.store(0, super::Ordering::Release);
    }

    #[test]
    fn a_movie_loaded_by_name_is_answered_with_the_redrawn_copy_of_what_the_store_holds() {
        assert!(TITLE.set(test_title()).is_ok());
        let name = block(b"our.movie");
        let icons = icon_movie(&known_icons());
        let again = icons.clone();
        let other = [&b"GFX\x0b"[..], &13u32.to_le_bytes(), &[0; 5]].concat();
        let (one, two) = (in_memory(&icons, "tag-one"), in_memory(&again, "tag-two"));

        // Nothing is kept yet: the title's answer stands.
        assert_eq!(ask(3, &name, &one), [""; 0]);

        assert_eq!(ask(0, &name, &one), [""; 0]);
        let served = ask(3, &name, &one);
        assert_eq!(served.len(), 1);
        let ours = InMemory::parse(&served[0]).unwrap();
        assert_eq!(ours.tag, "jaxe:our.movie");
        assert_ne!(ours.address, icons.as_ptr().addr());
        // Only a movie loaded by a movie is answered with the copy.
        assert_eq!(ask(2, &name, &one), [""; 0]);

        // The same movie under another tag shares the copy.
        assert_eq!(ask(0, &name, &two), [""; 0]);
        assert_eq!(ask(3, &name, &two), served);

        // The tag at another address is not the movie the copy was made of.
        let moved = in_memory(&again, "tag-one");
        assert_eq!(ask(3, &name, &moved), [""; 0]);

        // Another movie handed over under the tag ends the copy's use there.
        let replaced = in_memory(&other, "tag-one");
        assert_eq!(ask(0, &name, &replaced), [""; 0]);
        assert_eq!(ask(3, &name, &one), [""; 0]);
        assert_eq!(ask(3, &name, &two), served);
    }
}
