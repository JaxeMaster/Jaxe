//! Collect the visible bounds first. A small icon should not allocate or upload
//! an entire 4K frame. Canvas blends into black, so its RGB is already premultiplied.
//!
//! A frame is collected into a [`DrawList`]. [`DrawList::rasterize`] paints it here, on the CPU; the HUD paints the
//! same list on the card (`crate::gpu` encodes it), and both must give the same pixels, bit for bit. So whatever
//! the card cannot compute exactly (a division, an `f64` glyph scale) is worked out once here, by the code the CPU
//! painting uses, and handed over.
use std::collections::HashMap;
use std::ops::Deref;
use std::sync::Arc;

use image::RgbaImage;
use jaxe_mod::overlay::MeshVertex;
use jaxe_mod::overlay::{Overlay, Utf8};

use super::font::{self, Font};
use super::paint::{Canvas, Colour};

const MAX_CLIPS: usize = 64;
const MAX_CANVAS_DIM: u32 = 2048;
const MAX_CANVASES: usize = 64;
const MAX_CANVAS_BYTES: usize = 64 << 20;
const MAX_IMAGE_CACHE_BYTES: usize = 256 << 20;
const MAX_TEXT_SCALE: f32 = 16.0;
const MAX_MESH_VERTICES: usize = 65_536;
const MAX_MESH_INDICES: usize = 262_144;
/// A canvas keeps this many of its last changes for a copy elsewhere to catch up with; older ones are forgotten
/// and such a copy is made again whole.
const MAX_CANVAS_CHANGES: usize = 64;

/// A position closer to 0 than this many pixels is 0.
///
/// The card may flush values below `f32::MIN_POSITIVE` to zero (lavapipe always does), the CPU never does. A
/// coordinate of at least 2^-40 has steps of at least 2^-63, so every edge test (a product of two such
/// differences) is 0 or at least 2^-126, never in that range: the CPU and the card decide every pixel alike.
const TINY_COORDINATE: f32 = f32::from_bits((127 - 40) << 23); // 2^-40

/// Pixels a draw item reads: a decoded image, or a snapshot of a streaming canvas.
///
/// A drawn item holds its own `Arc`, so a canvas changed after it was drawn is changed in a copy and the item keeps
/// what it drew. A canvas no item holds is changed in place; `version` then changes, so a copy of its pixels kept
/// elsewhere (the card's) can tell it is out of date. A decoded image never changes.
#[derive(Clone)]
pub struct Texture {
    pub image: RgbaImage,
    /// Unique among one [`ModCanvas`]'s canvas contents; 0 for a decoded image.
    pub version: u64,
    /// The canvas it is, for a canvas.
    pub canvas: Option<u32>,
}

impl Deref for Texture {
    type Target = RgbaImage;

    fn deref(&self) -> &RgbaImage {
        &self.image
    }
}

impl Texture {
    fn decoded(image: RgbaImage) -> Self {
        Self { image, version: 0, canvas: None }
    }
}

struct CachedImage {
    image: Arc<Texture>,
    last_used: u64,
}

/// A streaming canvas and the regions its last changes covered.
struct CanvasEntry {
    texture: Arc<Texture>,
    /// `(version after the change, [x, y, width, height])`, oldest first.
    changes: Vec<(u64, [u32; 4])>,
    /// Changes up to this version are no longer listed.
    forgotten: u64,
}

pub struct ModCanvas {
    files: HashMap<String, CachedImage>,
    memory: HashMap<u64, CachedImage>,
    bytes: usize,
    cache_limit: usize,
    access_seq: u64,
    canvases: HashMap<u32, CanvasEntry>,
    next_canvas: u32,
    canvas_bytes: usize,
    versions: u64,
}

impl Default for ModCanvas {
    fn default() -> Self {
        Self::with_cache_limit(MAX_IMAGE_CACHE_BYTES)
    }
}

impl ModCanvas {
    fn with_cache_limit(cache_limit: usize) -> Self {
        Self {
            files: HashMap::new(),
            memory: HashMap::new(),
            bytes: 0,
            cache_limit,
            access_seq: 0,
            canvases: HashMap::new(),
            next_canvas: 0,
            canvas_bytes: 0,
            versions: 0,
        }
    }

    fn next_version(&mut self) -> u64 {
        self.versions += 1;
        self.versions
    }

    fn record_change(&mut self, id: u32, rect: [u32; 4]) {
        let version = self.next_version();
        let Some(entry) = self.canvases.get_mut(&id) else { return };
        Arc::make_mut(&mut entry.texture).version = version;
        entry.changes.push((version, rect));
        if entry.changes.len() > MAX_CANVAS_CHANGES {
            let (dropped, _) = entry.changes.remove(0);
            entry.forgotten = dropped;
        }
    }

    #[cfg(test)]
    fn cached_bytes(&self) -> usize {
        self.bytes
    }

    fn next_seq(&mut self) -> u64 {
        self.access_seq = self.access_seq.wrapping_add(1);
        self.access_seq
    }

    fn evict_one_lru(&mut self) -> bool {
        enum Victim {
            File(String),
            Memory(u64),
        }
        let mut oldest: Option<(u64, Victim)> = None;
        for (path, entry) in &self.files {
            if oldest
                .as_ref()
                .is_none_or(|(seq, _)| entry.last_used < *seq)
            {
                oldest = Some((entry.last_used, Victim::File(path.clone())));
            }
        }
        for (&key, entry) in &self.memory {
            if oldest
                .as_ref()
                .is_none_or(|(seq, _)| entry.last_used < *seq)
            {
                oldest = Some((entry.last_used, Victim::Memory(key)));
            }
        }
        match oldest {
            Some((_, Victim::File(path))) => {
                if let Some(removed) = self.files.remove(&path) {
                    self.bytes = self.bytes.saturating_sub(removed.image.len());
                }
                true
            }
            Some((_, Victim::Memory(key))) => {
                if let Some(removed) = self.memory.remove(&key) {
                    self.bytes = self.bytes.saturating_sub(removed.image.len());
                }
                true
            }
            None => false,
        }
    }

    fn evict_for(&mut self, needed: usize) {
        while self.bytes.saturating_add(needed) > self.cache_limit && self.evict_one_lru() {}
    }

    fn decode_limits() -> image::Limits {
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(4096);
        limits.max_image_height = Some(4096);
        limits.max_alloc = Some(64 << 20);
        limits
    }

    fn get(&mut self, path: &str) -> Option<Arc<Texture>> {
        if self.files.contains_key(path) {
            let seq = self.next_seq();
            let entry = self.files.get_mut(path)?;
            entry.last_used = seq;
            return Some(entry.image.clone());
        }
        let file = std::path::Path::new(path);
        if !file.is_absolute() || !file.is_file() {
            return None;
        }
        let mut reader = image::ImageReader::open(file)
            .ok()?
            .with_guessed_format()
            .ok()?;
        reader.limits(Self::decode_limits());
        let decoded = reader.decode().ok()?.into_rgba8();
        if decoded.width() == 0 || decoded.height() == 0 {
            return None;
        }
        let image = Arc::new(Texture::decoded(decoded));
        self.evict_for(image.len());
        let seq = self.next_seq();
        self.bytes += image.len();
        self.files.insert(
            path.to_owned(),
            CachedImage {
                image: image.clone(),
                last_used: seq,
            },
        );
        Some(image)
    }

    fn release_image(&mut self, path: &str) -> bool {
        if let Some(removed) = self.files.remove(path) {
            self.bytes = self.bytes.saturating_sub(removed.image.len());
            true
        } else {
            false
        }
    }

    fn load_image_memory(&mut self, key: u64, bytes: &[u8]) -> Option<(u32, u32)> {
        if bytes.is_empty() {
            return None;
        }
        let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
            .with_guessed_format()
            .ok()?;
        reader.limits(Self::decode_limits());
        let decoded = reader.decode().ok()?.into_rgba8();
        let dims = (decoded.width(), decoded.height());
        if dims.0 == 0 || dims.1 == 0 {
            return None;
        }
        if let Some(prev) = self.memory.remove(&key) {
            self.bytes = self.bytes.saturating_sub(prev.image.len());
        }
        let image = Arc::new(Texture::decoded(decoded));
        self.evict_for(image.len());
        let seq = self.next_seq();
        self.bytes += image.len();
        self.memory.insert(
            key,
            CachedImage {
                image,
                last_used: seq,
            },
        );
        Some(dims)
    }

    fn get_memory(&mut self, key: u64) -> Option<Arc<Texture>> {
        if self.memory.contains_key(&key) {
            let seq = self.next_seq();
            let entry = self.memory.get_mut(&key)?;
            entry.last_used = seq;
            return Some(entry.image.clone());
        }
        None
    }

    fn release_image_memory(&mut self, key: u64) -> bool {
        if let Some(removed) = self.memory.remove(&key) {
            self.bytes = self.bytes.saturating_sub(removed.image.len());
            true
        } else {
            false
        }
    }

    fn create_canvas(&mut self, width: u32, height: u32) -> u32 {
        if !(1..=MAX_CANVAS_DIM).contains(&width)
            || !(1..=MAX_CANVAS_DIM).contains(&height)
            || self.canvases.len() >= MAX_CANVASES
        {
            return 0;
        }
        let Some(bytes) = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
        else {
            return 0;
        };
        if self
            .canvas_bytes
            .checked_add(bytes)
            .is_none_or(|total| total > MAX_CANVAS_BYTES)
        {
            return 0;
        }
        let mut id = self.next_canvas.wrapping_add(1);
        if id == 0 {
            id = 1;
        }
        while self.canvases.contains_key(&id) {
            id = id.wrapping_add(1);
            if id == 0 {
                id = 1;
            }
        }
        self.next_canvas = id;
        self.canvas_bytes += bytes;
        let version = self.next_version();
        self.canvases.insert(
            id,
            CanvasEntry {
                texture: Arc::new(Texture {
                    image: RgbaImage::new(width, height),
                    version,
                    canvas: Some(id),
                }),
                changes: Vec::new(),
                forgotten: version,
            },
        );
        id
    }

    unsafe fn update_canvas(
        &mut self,
        id: u32,
        rgba: *const u8,
        byte_len: usize,
        stride_bytes: u32,
    ) -> bool {
        if id == 0 || rgba.is_null() {
            return false;
        }
        let Some(entry) = self.canvases.get_mut(&id) else {
            return false;
        };
        let (w, h) = (
            entry.texture.width() as usize,
            entry.texture.height() as usize,
        );
        let row_bytes = w * 4;
        let stride = if stride_bytes == 0 {
            row_bytes
        } else {
            let s = stride_bytes as usize;
            if s < row_bytes {
                return false;
            }
            s
        };
        let Some(needed) = (h - 1)
            .checked_mul(stride)
            .and_then(|off| off.checked_add(row_bytes))
        else {
            return false;
        };
        if byte_len < needed {
            return false;
        }
        // SAFETY: the caller lends at least `byte_len >= needed` readable bytes for this call.
        let src = unsafe { std::slice::from_raw_parts(rgba, needed) };
        let dst: &mut [u8] = Arc::make_mut(&mut entry.texture).image.as_mut();
        if stride == row_bytes {
            dst.copy_from_slice(&src[..row_bytes * h]);
        } else {
            for row in 0..h {
                let s_off = row * stride;
                let d_off = row * row_bytes;
                dst[d_off..d_off + row_bytes].copy_from_slice(&src[s_off..s_off + row_bytes]);
            }
        }
        self.record_change(id, [0, 0, w as u32, h as u32]);
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn canvas_update_rect(
        &mut self,
        id: u32,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        rgba: &[u8],
        stride_bytes: u32,
    ) -> bool {
        if id == 0 || w == 0 || h == 0 {
            return false;
        }
        let Some(entry) = self.canvases.get_mut(&id) else {
            return false;
        };
        let (cw, ch) = (entry.texture.width(), entry.texture.height());
        if x.checked_add(w).is_none_or(|end| end > cw)
            || y.checked_add(h).is_none_or(|end| end > ch)
        {
            return false;
        }
        let Some(sub_row_bytes) = (w as usize).checked_mul(4) else {
            return false;
        };
        let stride = if stride_bytes == 0 {
            sub_row_bytes
        } else {
            let s = stride_bytes as usize;
            if s < sub_row_bytes {
                return false;
            }
            s
        };
        let Some(needed) = (h as usize - 1)
            .checked_mul(stride)
            .and_then(|off| off.checked_add(sub_row_bytes))
        else {
            return false;
        };
        if rgba.len() < needed {
            return false;
        }
        let dst_row_bytes = cw as usize * 4;
        let x_off = x as usize * 4;
        let dst: &mut [u8] = Arc::make_mut(&mut entry.texture).image.as_mut();
        for row in 0..h as usize {
            let s_off = row * stride;
            let d_off = (y as usize + row) * dst_row_bytes + x_off;
            dst[d_off..d_off + sub_row_bytes]
                .copy_from_slice(&rgba[s_off..s_off + sub_row_bytes]);
        }
        self.record_change(id, [x, y, w, h]);
        true
    }

    fn destroy_canvas(&mut self, id: u32) {
        if let Some(removed) = self.canvases.remove(&id) {
            self.canvas_bytes = self.canvas_bytes.saturating_sub(removed.texture.len());
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct TextSpec {
    pub(crate) atlas: &'static font::Atlas,
    pub(crate) font: Font,
    pub(crate) factor: f64,
    pub(crate) ascent: i32,
    height: i32,
}

/// `T` holds the pixels an item reads: the `Arc` itself while it is drawn, a [`Seen`] once remembered.
pub(crate) enum Ink<T = Arc<Texture>> {
    Box(i32, i32),
    Line(i32, i32, i32),
    Text(String, TextSpec),
    Icon(T),
    IconAdd(T, [f32; 4]),
    Circle {
        cx: f32,
        cy: f32,
        radius: f32,
        thickness: f32,
    },
    Triangle {
        p0: (f32, f32),
        p1: (f32, f32),
        p2: (f32, f32),
    },
    RectGradient {
        tl: [f32; 4],
        tr: [f32; 4],
        br: [f32; 4],
        bl: [f32; 4],
    },
    Mesh {
        texture: Option<T>,
        vertices: Vec<MeshVertex>,
        indices: Vec<u32>,
    },
}

pub(crate) struct Item<T = Arc<Texture>> {
    pub(crate) area: [i32; 4],
    pub(crate) clip: [i32; 4],
    pub(crate) tint: Colour,
    pub(crate) ink: Ink<T>,
}

/// A texture a remembered item read. The `Weak` keeps its allocation from being reused, and a texture changed in
/// place moves to a new allocation (`Arc::make_mut` with only `Weak`s left) and takes a new version, so a texture
/// at the same address with the same version holds the same pixels.
pub(crate) struct Seen {
    texture: std::sync::Weak<Texture>,
    version: u64,
}

impl Seen {
    fn of(texture: &Arc<Texture>) -> Self {
        Self { texture: Arc::downgrade(texture), version: texture.version }
    }

    fn holds(&self, texture: &Arc<Texture>) -> bool {
        std::ptr::eq(self.texture.as_ptr(), Arc::as_ptr(texture)) && self.version == texture.version
    }
}

/// A painted [`DrawList`], kept to tell whether the next one paints the same pixels ([`DrawList::paints_as`]). It
/// holds no texture's pixels: a canvas a mod changes later is changed in place, not copied.
pub struct Remembered {
    output: (u32, u32),
    bounds: [i32; 4],
    items: Vec<Item<Seen>>,
}

fn bits<const N: usize>(values: [f32; N]) -> [u32; N] {
    values.map(f32::to_bits)
}

fn vertex_bits(v: &MeshVertex) -> [u32; 8] {
    bits([v.x, v.y, v.u, v.v, v.r, v.g, v.b, v.a])
}

/// Whether `now` paints what `then` painted: every field equal, floats bit for bit.
fn same_item(now: &Item, then: &Item<Seen>) -> bool {
    let Colour(r, g, b, a) = now.tint;
    let Colour(r0, g0, b0, a0) = then.tint;
    if now.area != then.area || now.clip != then.clip || (r, g, b, a) != (r0, g0, b0, a0) {
        return false;
    }
    match (&now.ink, &then.ink) {
        (Ink::Box(r, t), Ink::Box(r0, t0)) => (r, t) == (r0, t0),
        (Ink::Line(x, y, t), Ink::Line(x0, y0, t0)) => (x, y, t) == (x0, y0, t0),
        (Ink::Text(text, spec), Ink::Text(text0, spec0)) => {
            text == text0
                && std::ptr::eq(spec.atlas, spec0.atlas)
                && spec.font == spec0.font
                && spec.factor.to_bits() == spec0.factor.to_bits()
                && (spec.ascent, spec.height) == (spec0.ascent, spec0.height)
        }
        (Ink::Icon(texture), Ink::Icon(seen)) => seen.holds(texture),
        (Ink::IconAdd(texture, tint), Ink::IconAdd(seen, tint0)) => seen.holds(texture) && bits(*tint) == bits(*tint0),
        (
            Ink::Circle { cx, cy, radius, thickness },
            Ink::Circle { cx: cx0, cy: cy0, radius: radius0, thickness: thickness0 },
        ) => bits([*cx, *cy, *radius, *thickness]) == bits([*cx0, *cy0, *radius0, *thickness0]),
        (Ink::Triangle { p0, p1, p2 }, Ink::Triangle { p0: q0, p1: q1, p2: q2 }) => {
            bits([p0.0, p0.1, p1.0, p1.1, p2.0, p2.1]) == bits([q0.0, q0.1, q1.0, q1.1, q2.0, q2.1])
        }
        (Ink::RectGradient { tl, tr, br, bl }, Ink::RectGradient { tl: tl0, tr: tr0, br: br0, bl: bl0 }) => {
            [tl, tr, br, bl].map(|c| bits(*c)) == [tl0, tr0, br0, bl0].map(|c| bits(*c))
        }
        (Ink::Mesh { texture, vertices, indices }, Ink::Mesh { texture: seen, vertices: vertices0, indices: indices0 }) => {
            let texture_same = match (texture, seen) {
                (None, None) => true,
                (Some(texture), Some(seen)) => seen.holds(texture),
                _ => false,
            };
            texture_same
                && indices == indices0
                && vertices.len() == vertices0.len()
                && vertices.iter().zip(vertices0).all(|(v, v0)| vertex_bits(v) == vertex_bits(v0))
        }
        _ => false,
    }
}

/// The changes a canvas listed when a [`DrawList`] drawing it was finished.
struct CanvasLog {
    id: u32,
    /// Changes up to this version are not listed.
    forgotten: u64,
    /// `(version after the change, [x, y, width, height])`, oldest first.
    changes: Vec<(u64, [u32; 4])>,
}

/// One frame's draw calls, in order, with the area of the output they reach.
pub struct DrawList {
    pub(crate) output: (u32, u32),
    /// `[left, top, right, bottom]` of everything visible; meaningless when `items` is empty.
    pub(crate) bounds: [i32; 4],
    pub(crate) items: Vec<Item>,
    /// For each canvas the items read, what it listed of its changes; the list is painted away from the
    /// [`ModCanvas`] that drew it, and later changes to that canvas are not this list's.
    canvases: Vec<CanvasLog>,
}

impl DrawList {
    /// The regions of canvas `id` that changed after version `from` up to and including version `to`, oldest first;
    /// `None` when they are no longer known (or `from` is not of this canvas, or the list reads no canvas `id`),
    /// and the whole canvas must be read.
    pub fn canvas_changes(&self, id: u32, from: u64, to: u64) -> Option<Vec<[u32; 4]>> {
        let log = self.canvases.iter().find(|log| log.id == id)?;
        // `from` must be a version of this canvas whose later changes are all listed: the last one forgotten
        // (at first, its creation) or one a listed change made.
        let known = from == log.forgotten || log.changes.iter().any(|&(version, _)| version == from);
        if !known || from > to {
            return None;
        }
        Some(
            log.changes
                .iter()
                .filter(|&&(version, _)| version > from && version <= to)
                .map(|&(_, rect)| rect)
                .collect(),
        )
    }

    /// This list, kept after painting it to compare the next one with: its items are moved, not copied.
    pub fn remember(self) -> Remembered {
        let items = self
            .items
            .into_iter()
            .map(|item| Item {
                area: item.area,
                clip: item.clip,
                tint: item.tint,
                ink: match item.ink {
                    Ink::Box(radius, thickness) => Ink::Box(radius, thickness),
                    Ink::Line(dx, dy, thickness) => Ink::Line(dx, dy, thickness),
                    Ink::Text(text, spec) => Ink::Text(text, spec),
                    Ink::Icon(texture) => Ink::Icon(Seen::of(&texture)),
                    Ink::IconAdd(texture, tint) => Ink::IconAdd(Seen::of(&texture), tint),
                    Ink::Circle { cx, cy, radius, thickness } => Ink::Circle { cx, cy, radius, thickness },
                    Ink::Triangle { p0, p1, p2 } => Ink::Triangle { p0, p1, p2 },
                    Ink::RectGradient { tl, tr, br, bl } => Ink::RectGradient { tl, tr, br, bl },
                    Ink::Mesh { texture, vertices, indices } => {
                        Ink::Mesh { texture: texture.as_ref().map(Seen::of), vertices, indices }
                    }
                },
            })
            .collect();
        Remembered { output: self.output, bounds: self.bounds, items }
    }

    /// Whether this list paints exactly what `last` painted: the same items, every number bit for bit, reading the
    /// same textures unchanged. Anything else, a NaN or a -0 among them, counts as a change.
    pub fn paints_as(&self, last: &Remembered) -> bool {
        self.output == last.output
            && self.bounds == last.bounds
            && self.items.len() == last.items.len()
            && self.items.iter().zip(&last.items).all(|(now, then)| same_item(now, then))
    }

    /// Where the painted panel sits on the output and its size; `None` when nothing is drawn.
    pub fn area(&self) -> Option<((u32, u32), (u32, u32))> {
        if self.items.is_empty() {
            return None;
        }
        let [l, t, r, b] = self.bounds;
        Some(((l as u32, t as u32), ((r - l) as u32, (b - t) as u32)))
    }
}

struct List<'a> {
    output: (u32, u32),
    bounds: [i32; 4],
    clips: Vec<[i32; 4]>,
    items: Vec<Item>,
    images: &'a mut ModCanvas,
}

fn intersect(a: [i32; 4], b: [i32; 4]) -> [i32; 4] {
    let l = a[0].max(b[0]);
    let t = a[1].max(b[1]);
    let r = a[2].min(b[2]);
    let bt = a[3].min(b[3]);
    if l >= r || t >= bt {
        [0, 0, 0, 0]
    } else {
        [l, t, r, bt]
    }
}

impl<'a> List<'a> {
    pub fn new(output: (u32, u32), images: &'a mut ModCanvas) -> Self {
        Self {
            output,
            bounds: [output.0 as i32, output.1 as i32, 0, 0],
            clips: Vec::new(),
            items: Vec::new(),
            images,
        }
    }

    pub fn push_clip(&mut self, x: f32, y: f32, w: f32, h: f32) {
        if self.clips.len() >= MAX_CLIPS {
            return;
        }
        let next = if x.is_finite()
            && y.is_finite()
            && w.is_finite()
            && h.is_finite()
            && w > 0.
            && h > 0.
        {
            intersect([px(x), px(y), px(x + w), px(y + h)], self.active_clip())
        } else {
            [0, 0, 0, 0]
        };
        self.clips.push(next);
    }

    pub fn pop_clip(&mut self) {
        self.clips.pop();
    }

    #[allow(clippy::too_many_arguments)]
    pub fn rect(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        g: f32,
        b: f32,
        a: f32,
        radius: f32,
    ) {
        self.outline(x, y, w, h, r, g, b, a, radius, 0.0);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn outline(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        g: f32,
        b: f32,
        a: f32,
        radius: f32,
        thickness: f32,
    ) {
        let (w, h) = (px(w), px(h));
        let radius = px(radius).min(w.min(h) / 2).max(0);
        self.add(
            [px(x), px(y), w, h],
            colour(r, g, b, a),
            Ink::Box(radius, px(thickness).max(0)),
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn line(
        &mut self,
        x: f32,
        y: f32,
        x2: f32,
        y2: f32,
        r: f32,
        g: f32,
        b: f32,
        a: f32,
        thickness: f32,
    ) {
        let (x, y, x2, y2) = (px(x), px(y), px(x2), px(y2));
        let (dx, dy) = (x2 - x, y2 - y);
        let thick = px(thickness).clamp(1, 64);
        self.add(
            [x.min(x2), y.min(y2), dx.abs() + 1, dy.abs() + thick],
            colour(r, g, b, a),
            Ink::Line(dx, dy, thick),
        );
    }

    pub fn measure(&self, s: &str, scale: f32) -> (f32, f32) {
        let (_, width, height) = metrics(self.output.1, s, scale);
        (width as f32, height as f32)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn text(
        &mut self,
        x: f32,
        y: f32,
        s: &str,
        scale: f32,
        r: f32,
        g: f32,
        b: f32,
        a: f32,
        align: i32,
    ) {
        let (spec, w, h) = metrics(self.output.1, s, scale);
        let left = px(x)
            - match align {
                1 => w / 2,
                2 => w,
                _ => 0,
            };
        self.add(
            [left, px(y), w, h],
            colour(r, g, b, a),
            Ink::Text(s.to_owned(), spec),
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_image(
        &mut self,
        path: &str,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        g: f32,
        b: f32,
        a: f32,
    ) -> bool {
        let Some(icon) = self.images.get(path) else {
            return false;
        };
        self.add([px(x), px(y), px(w), px(h)], colour(r, g, b, a), Ink::Icon(icon));
        true
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_image_add(
        &mut self,
        path: &str,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        g: f32,
        b: f32,
        a: f32,
    ) -> bool {
        let Some(icon) = self.images.get(path) else {
            return false;
        };
        self.push_icon_add(icon, x, y, w, h, overdrive_tint(r, g, b, a));
        true
    }

    pub fn release_image(&mut self, path: &str) -> bool {
        self.images.release_image(path)
    }

    pub fn load_image_memory(&mut self, key: u64, bytes: &[u8]) -> Option<(u32, u32)> {
        self.images.load_image_memory(key, bytes)
    }

    pub fn release_image_memory(&mut self, key: u64) -> bool {
        self.images.release_image_memory(key)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_memory_image(
        &mut self,
        key: u64,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        g: f32,
        b: f32,
        a: f32,
    ) -> bool {
        let Some(icon) = self.images.get_memory(key) else {
            return false;
        };
        self.add([px(x), px(y), px(w), px(h)], colour(r, g, b, a), Ink::Icon(icon));
        true
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_memory_image_add(
        &mut self,
        key: u64,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        g: f32,
        b: f32,
        a: f32,
    ) -> bool {
        let Some(icon) = self.images.get_memory(key) else {
            return false;
        };
        self.push_icon_add(icon, x, y, w, h, overdrive_tint(r, g, b, a));
        true
    }

    pub fn canvas_create(&mut self, width: u32, height: u32) -> u32 {
        self.images.create_canvas(width, height)
    }

    pub unsafe fn canvas_update(
        &mut self,
        id: u32,
        rgba: *const u8,
        byte_len: usize,
        stride_bytes: u32,
    ) -> bool {
        // SAFETY: caller upholds `ModCanvas::update_canvas` buffer preconditions.
        unsafe { self.images.update_canvas(id, rgba, byte_len, stride_bytes) }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn canvas_update_rect(
        &mut self,
        id: u32,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        rgba: &[u8],
        stride_bytes: u32,
    ) -> bool {
        self.images
            .canvas_update_rect(id, x, y, w, h, rgba, stride_bytes)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn canvas_draw(
        &mut self,
        id: u32,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        g: f32,
        b: f32,
        a: f32,
    ) -> bool {
        let Some(icon) = self.images.canvases.get(&id).map(|e| e.texture.clone()) else {
            return false;
        };
        self.add([px(x), px(y), px(w), px(h)], colour(r, g, b, a), Ink::Icon(icon));
        true
    }

    #[allow(clippy::too_many_arguments)]
    pub fn canvas_draw_add(
        &mut self,
        id: u32,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        g: f32,
        b: f32,
        a: f32,
    ) -> bool {
        let Some(icon) = self.images.canvases.get(&id).map(|e| e.texture.clone()) else {
            return false;
        };
        self.push_icon_add(icon, x, y, w, h, overdrive_tint(r, g, b, a));
        true
    }

    pub fn canvas_destroy(&mut self, id: u32) {
        self.images.destroy_canvas(id);
    }

    pub fn circle(&mut self, cx: f32, cy: f32, radius: f32, rgba: [f32; 4], thickness: f32) {
        if !cx.is_finite() || !cy.is_finite() || !radius.is_finite() || radius <= 0.0 {
            return;
        }
        let c = colour(rgba[0], rgba[1], rgba[2], rgba[3]);
        if c.3 == 0 {
            return;
        }
        let thickness = if thickness.is_finite() && thickness > 0.0 {
            thickness
        } else {
            0.0
        };
        let outer = if thickness > 0.0 {
            radius + 0.5 * thickness
        } else {
            radius
        };
        let extent = outer + 0.5;
        let min_x = (cx - extent).floor().clamp(-32768.0, 32768.0) as i32;
        let min_y = (cy - extent).floor().clamp(-32768.0, 32768.0) as i32;
        let max_x = (cx + extent).ceil().clamp(-32768.0, 32768.0) as i32;
        let max_y = (cy + extent).ceil().clamp(-32768.0, 32768.0) as i32;
        self.add(
            [min_x, min_y, max_x - min_x, max_y - min_y],
            c,
            Ink::Circle {
                cx,
                cy,
                radius,
                thickness,
            },
        );
    }

    pub fn triangle(&mut self, p0: (f32, f32), p1: (f32, f32), p2: (f32, f32), rgba: [f32; 4]) {
        if !p0.0.is_finite()
            || !p0.1.is_finite()
            || !p1.0.is_finite()
            || !p1.1.is_finite()
            || !p2.0.is_finite()
            || !p2.1.is_finite()
        {
            return;
        }
        let point = |p: (f32, f32)| (coordinate(p.0), coordinate(p.1));
        let (p0, p1, p2) = (point(p0), point(p1), point(p2));
        if edge(p0, p1, p2).abs() <= 1e-6 {
            return;
        }
        let c = colour(rgba[0], rgba[1], rgba[2], rgba[3]);
        if c.3 == 0 {
            return;
        }
        let min_x = p0.0.min(p1.0).min(p2.0).floor().clamp(-32768.0, 32768.0) as i32;
        let min_y = p0.1.min(p1.1).min(p2.1).floor().clamp(-32768.0, 32768.0) as i32;
        let max_x = p0.0.max(p1.0).max(p2.0).ceil().clamp(-32768.0, 32768.0) as i32;
        let max_y = p0.1.max(p1.1).max(p2.1).ceil().clamp(-32768.0, 32768.0) as i32;
        self.add(
            [min_x, min_y, max_x - min_x, max_y - min_y],
            c,
            Ink::Triangle { p0, p1, p2 },
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn rect_gradient(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        tl: [f32; 4],
        tr: [f32; 4],
        br: [f32; 4],
        bl: [f32; 4],
    ) {
        let tl = clamp_rgba_f32(tl);
        let tr = clamp_rgba_f32(tr);
        let br = clamp_rgba_f32(br);
        let bl = clamp_rgba_f32(bl);
        if tl[3] <= 0.0 && tr[3] <= 0.0 && br[3] <= 0.0 && bl[3] <= 0.0 {
            return;
        }
        self.add(
            [px(x), px(y), px(w), px(h)],
            Colour(255, 255, 255, 255),
            Ink::RectGradient { tl, tr, br, bl },
        );
    }

    pub fn draw_mesh(&mut self, canvas_id: u32, vertices: &[MeshVertex], indices: &[u32]) {
        if vertices.is_empty()
            || indices.len() < 3
            || vertices.len() > MAX_MESH_VERTICES
            || indices.len() > MAX_MESH_INDICES
        {
            return;
        }
        let texture = if canvas_id == 0 {
            None
        } else {
            let Some(entry) = self.images.canvases.get(&canvas_id) else {
                return;
            };
            Some(entry.texture.clone())
        };
        // Both painters read these, so the card's flushing of tiny values can't make them differ.
        let vertices: Vec<MeshVertex> = vertices
            .iter()
            .map(|v| MeshVertex {
                x: coordinate(v.x),
                y: coordinate(v.y),
                u: flush(v.u),
                v: flush(v.v),
                r: flush(v.r),
                g: flush(v.g),
                b: flush(v.b),
                a: flush(v.a),
            })
            .collect();
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        let mut valid_indices = Vec::new();
        for tri in indices.as_chunks::<3>().0 {
            let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
            let (Some(v0), Some(v1), Some(v2)) =
                (vertices.get(i0), vertices.get(i1), vertices.get(i2))
            else {
                continue;
            };
            if !v0.x.is_finite()
                || !v0.y.is_finite()
                || !v1.x.is_finite()
                || !v1.y.is_finite()
                || !v2.x.is_finite()
                || !v2.y.is_finite()
            {
                continue;
            }
            if edge((v0.x, v0.y), (v1.x, v1.y), (v2.x, v2.y)).abs() <= 1e-6 {
                continue;
            }
            for v in [v0, v1, v2] {
                min_x = min_x.min(v.x);
                min_y = min_y.min(v.y);
                max_x = max_x.max(v.x);
                max_y = max_y.max(v.y);
            }
            valid_indices.extend_from_slice(tri);
        }
        if valid_indices.is_empty() {
            return;
        }
        let x0 = min_x.floor().clamp(-32768.0, 32768.0) as i32;
        let y0 = min_y.floor().clamp(-32768.0, 32768.0) as i32;
        let x1 = max_x.ceil().clamp(-32768.0, 32768.0) as i32;
        let y1 = max_y.ceil().clamp(-32768.0, 32768.0) as i32;
        self.add(
            [x0, y0, x1 - x0, y1 - y0],
            Colour(255, 255, 255, 255),
            Ink::Mesh {
                texture,
                vertices,
                indices: valid_indices,
            },
        );
    }

    fn push_icon_add(&mut self, icon: Arc<Texture>, x: f32, y: f32, w: f32, h: f32, tint: [f32; 4]) {
        if tint[3] <= 0.0 || (tint[0] <= 0.0 && tint[1] <= 0.0 && tint[2] <= 0.0) {
            return;
        }
        let alpha_u8 = (tint[3] * 255.0).ceil().clamp(1.0, 255.0) as u8;
        self.add(
            [px(x), px(y), px(w), px(h)],
            Colour(255, 255, 255, alpha_u8),
            Ink::IconAdd(icon, tint),
        );
    }

    fn active_clip(&self) -> [i32; 4] {
        self.clips
            .last()
            .copied()
            .unwrap_or([0, 0, self.output.0 as i32, self.output.1 as i32])
    }

    fn add(&mut self, area: [i32; 4], tint: Colour, ink: Ink) {
        let [x, y, w, h] = area;
        if tint.3 == 0 || w <= 0 || h <= 0 {
            return;
        }
        let clip = self.active_clip();
        let visible = intersect([x, y, x.saturating_add(w), y.saturating_add(h)], clip);
        if visible[0] >= visible[2] || visible[1] >= visible[3] {
            return;
        }
        let [l, t, r, b] = self.bounds;
        self.bounds = [
            l.min(visible[0]),
            t.min(visible[1]),
            r.max(visible[2]),
            b.max(visible[3]),
        ];
        self.items.push(Item {
            area,
            clip,
            tint,
            ink,
        });
    }

    fn finish(self) -> DrawList {
        let mut canvases: Vec<CanvasLog> = Vec::new();
        for item in &self.items {
            let texture = match &item.ink {
                Ink::Icon(texture) | Ink::IconAdd(texture, _) | Ink::Mesh { texture: Some(texture), .. } => texture,
                _ => continue,
            };
            let Some(id) = texture.canvas else { continue };
            if canvases.iter().any(|log| log.id == id) {
                continue;
            }
            // A canvas destroyed after it was drawn lists nothing: it is read whole.
            if let Some(entry) = self.images.canvases.get(&id) {
                canvases.push(CanvasLog { id, forgotten: entry.forgotten, changes: entry.changes.clone() });
            }
        }
        DrawList {
            output: self.output,
            bounds: self.bounds,
            items: self.items,
            canvases,
        }
    }
}

impl Item {
    /// The item's clip in panel pixels (the panel's top-left at `origin`), or `None` when it shows nothing.
    pub(crate) fn local_clip(&self, origin: (i32, i32), size: (i32, i32)) -> Option<[i32; 4]> {
        let clip = [
            (self.clip[0] - origin.0).clamp(0, size.0),
            (self.clip[1] - origin.1).clamp(0, size.1),
            (self.clip[2] - origin.0).clamp(0, size.0),
            (self.clip[3] - origin.1).clamp(0, size.1),
        ];
        (clip[0] < clip[2] && clip[1] < clip[3]).then_some(clip)
    }
}

impl DrawList {
    /// Paints the list on the CPU: the panel [`DrawList::area`] gives, premultiplied RGBA.
    pub fn rasterize(&self) -> Option<ModFrame> {
        if self.items.is_empty() {
            return None;
        }
        let [l, t, r, b] = self.bounds;
        let mut canvas = Canvas::panel(
            (r - l) as usize,
            (b - t) as usize,
            Colour(0, 0, 0, 0),
            font::atlas_for_rows(self.output.1),
        );
        for item in &self.items {
            let Some(local_clip) =
                item.local_clip((l, t), (canvas.width as i32, canvas.height as i32))
            else {
                continue;
            };
            let [cl, ct, cr, cb] = local_clip;
            let [x, y, w, h] = item.area;
            let (x, y) = (x - l, y - t);
            let c = item.tint;
            match &item.ink {
                Ink::Box(0, 0) => {
                    let x0 = x.max(cl);
                    let y0 = y.max(ct);
                    let x1 = (x + w).min(cr);
                    let y1 = (y + h).min(cb);
                    if x0 < x1 && y0 < y1 {
                        canvas.rect(x0, y0, x1 - x0, y1 - y0, c);
                    }
                }
                &Ink::Line(dx, dy, thick) => {
                    let start = (x + (-dx).max(0), y + (-dy).max(0));
                    paint_line(
                        &mut canvas,
                        start,
                        (start.0 + dx, start.1 + dy),
                        thick,
                        c,
                        local_clip,
                    );
                }
                Ink::Text(value, spec) => {
                    paint_text(&mut canvas, (x, y), value, *spec, c, local_clip);
                }
                Ink::IconAdd(image, tint) => {
                    let row_start = (ct - y).max(0);
                    let row_end = (cb - y).min(h);
                    let col_start = (cl - x).max(0);
                    let col_end = (cr - x).min(w);
                    for row in row_start..row_end {
                        let sy = ((u64::from(row as u32) * u64::from(image.height()))
                            / u64::from(h as u32)) as u32;
                        let dst_row = (y + row) as usize * canvas.width;
                        for col in col_start..col_end {
                            let sx = ((u64::from(col as u32) * u64::from(image.width()))
                                / u64::from(w as u32))
                                as u32;
                            let src = image.get_pixel(sx, sy).0;
                            blend_add(&mut canvas, dst_row + (x + col) as usize, src, *tint);
                        }
                    }
                }
                &Ink::Circle {
                    cx,
                    cy,
                    radius,
                    thickness,
                } => {
                    if let Some(circle) =
                        CircleSetup::new(cx - l as f32, cy - t as f32, radius, thickness, local_clip)
                    {
                        paint_circle(&mut canvas, &circle, c);
                    }
                }
                &Ink::Triangle { p0, p1, p2 } => {
                    let local = |p: (f32, f32)| (p.0 - l as f32, p.1 - t as f32);
                    if let Some(tri) = TriangleSetup::new(local(p0), local(p1), local(p2), local_clip) {
                        paint_triangle(&mut canvas, &tri, c);
                    }
                }
                &Ink::RectGradient { tl, tr, br, bl } => {
                    let gradient = GradientSetup::new([x, y, w, h], local_clip);
                    paint_rect_gradient(&mut canvas, &gradient, [tl, tr, br, bl]);
                }
                Ink::Mesh {
                    texture,
                    vertices,
                    indices,
                } => {
                    for tri in indices.as_chunks::<3>().0 {
                        let Some(tri) = MeshTriangle::new((l as f32, t as f32), vertices, *tri, local_clip)
                        else {
                            continue;
                        };
                        paint_mesh_triangle(&mut canvas, texture.as_deref().map(|t| &t.image), &tri);
                    }
                }
                ink => {
                    let row_start = (ct - y).max(0);
                    let row_end = (cb - y).min(h);
                    let col_start = (cl - x).max(0);
                    let col_end = (cr - x).min(w);
                    for row in row_start..row_end {
                        for col in col_start..col_end {
                            let pixel = match ink {
                                &Ink::Box(radius, thick) => {
                                    let edge_x = col.min(w - col - 1);
                                    let edge_y = row.min(h - row - 1);
                                    let dx = (radius - edge_x).max(0);
                                    let dy = (radius - edge_y).max(0);
                                    let d = dx * dx + dy * dy;
                                    if d > radius * radius
                                        || (thick > 0
                                            && edge_x >= thick
                                            && edge_y >= thick
                                            && d <= (radius - thick).max(0).pow(2))
                                    {
                                        continue;
                                    }
                                    c
                                }
                                Ink::Icon(image) => {
                                    let sx = ((u64::from(col as u32) * u64::from(image.width()))
                                        / u64::from(w as u32))
                                        as u32;
                                    let sy = ((u64::from(row as u32) * u64::from(image.height()))
                                        / u64::from(h as u32))
                                        as u32;
                                    let [r, g, b, a] = image.get_pixel(sx, sy).0;
                                    let tint = |v: u8, k: u8| {
                                        ((u16::from(v) * u16::from(k) + 127) / 255) as u8
                                    };
                                    Colour(tint(r, c.0), tint(g, c.1), tint(b, c.2), tint(a, c.3))
                                }
                                _ => unreachable!(),
                            };
                            canvas.blend(
                                (y + row) as usize * canvas.width + (x + col) as usize,
                                pixel,
                                255,
                            );
                        }
                    }
                }
            }
        }
        let pixels = canvas
            .pixels
            .into_iter()
            .zip(canvas.surface?)
            .map(|([r, g, b], background)| [r, g, b, 255 - background])
            .collect();
        Some(ModFrame {
            origin: (l as u32, t as u32),
            size: ((r - l) as u32, (b - t) as u32),
            pixels,
        })
    }
}

/// What an additive icon texel adds to each channel; the card computes the same (`crate::gpu`).
pub(crate) fn additive(src: [u8; 4], tint: [f32; 4]) -> Option<[u16; 3]> {
    let alpha = flush((f32::from(src[3]) / 255.0) * tint[3]);
    if alpha <= 0.0 {
        return None;
    }
    let add = |v: u8, k: f32| flush(flush(f32::from(v) * k) * alpha).round().clamp(0.0, 255.0) as u16;
    Some([add(src[0], tint[0]), add(src[1], tint[1]), add(src[2], tint[2])])
}

fn blend_add(canvas: &mut Canvas, at: usize, src: [u8; 4], tint: [f32; 4]) {
    let Some([add_r, add_g, add_b]) = additive(src, tint) else {
        return;
    };
    let under = &mut canvas.pixels[at];
    under[0] = (u16::from(under[0]) + add_r).min(255) as u8;
    under[1] = (u16::from(under[1]) + add_g).min(255) as u8;
    under[2] = (u16::from(under[2]) + add_b).min(255) as u8;
    if let Some(surface) = &mut canvas.surface {
        let add_a = add_r.max(add_g).max(add_b).min(255) as u8;
        surface[at] = surface[at].saturating_sub(add_a);
    }
}

fn edge(a: (f32, f32), b: (f32, f32), p: (f32, f32)) -> f32 {
    (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0)
}

fn is_top_left(a: (f32, f32), b: (f32, f32)) -> bool {
    let dy = b.1 - a.1;
    let dx = b.0 - a.0;
    dy < 0.0 || (dy == 0.0 && dx > 0.0)
}

/// A circle placed in panel pixels: what both painters need, worked out once.
pub(crate) struct CircleSetup {
    pub(crate) cx: f32,
    pub(crate) cy: f32,
    /// `outer + 0.5`: coverage is `outer_edge - distance`.
    pub(crate) outer_edge: f32,
    /// `inner + 0.5` for a ring (`inner > 0`).
    pub(crate) inner_edge: Option<f32>,
    /// `[x0, y0, x1, y1]`, the pixels visited, never empty.
    pub(crate) region: [i32; 4],
}

impl CircleSetup {
    pub(crate) fn new(cx: f32, cy: f32, radius: f32, thickness: f32, clip: [i32; 4]) -> Option<Self> {
        let [cl, ct, cr, cb] = clip;
        let (outer, inner) = if thickness > 0.0 {
            let half = 0.5 * thickness;
            (radius + half, (radius - half).max(0.0))
        } else {
            (radius, 0.0)
        };
        let extent = outer + 0.5;
        let x0 = ((cx - extent).floor() as i32).max(cl);
        let y0 = ((cy - extent).floor() as i32).max(ct);
        let x1 = ((cx + extent).ceil() as i32).min(cr);
        let y1 = ((cy + extent).ceil() as i32).min(cb);
        (x0 < x1 && y0 < y1).then_some(Self {
            cx,
            cy,
            outer_edge: outer + 0.5,
            inner_edge: (inner > 0.0).then_some(inner + 0.5),
            region: [x0, y0, x1, y1],
        })
    }

    /// Coverage of pixel `(px, py)`, `0..=255`.
    pub(crate) fn coverage(&self, px: i32, py: i32) -> u32 {
        let dy = py as f32 + 0.5 - self.cy;
        let dx = px as f32 + 0.5 - self.cx;
        let dist = distance(dx, dy);
        let outer_cov = (self.outer_edge - dist).clamp(0.0, 1.0);
        let cov_f = match self.inner_edge {
            Some(inner_edge) => {
                let inner_cov = (inner_edge - dist).clamp(0.0, 1.0);
                (outer_cov - inner_cov).clamp(0.0, 1.0)
            }
            None => outer_cov,
        };
        (cov_f * 255.0).round() as u32
    }
}

/// `sqrt(dx² + dy²)`: the square root of the `f64` sum, rounded to `f32`. Spelled out rather than `f32::hypot`,
/// whose algorithm is the C library's; the card computes this exact value (`crate::gpu`). glibc 2.35 and later
/// compute `hypotf` the same way, so nothing drawn changes.
pub(crate) fn distance(dx: f32, dy: f32) -> f32 {
    let (dx, dy) = (f64::from(dx), f64::from(dy));
    (dx * dx + dy * dy).sqrt() as f32
}

fn paint_circle(canvas: &mut Canvas, circle: &CircleSetup, c: Colour) {
    let [x0, y0, x1, y1] = circle.region;
    for py in y0..y1 {
        let row_off = py as usize * canvas.width;
        for px in x0..x1 {
            let coverage = circle.coverage(px, py);
            if coverage > 0 {
                canvas.blend(row_off + px as usize, c, coverage);
            }
        }
    }
}

/// A triangle in panel pixels, wound so its area is positive, with the pixels it may cover.
pub(crate) struct TriangleSetup {
    pub(crate) p: [(f32, f32); 3],
    /// Whether edge `i` (`p[i+1] -> p[i+2]`) is a top or left edge: a pixel centre on it is inside.
    pub(crate) top_left: [bool; 3],
    /// Twice the area, positive.
    pub(crate) area2: f32,
    /// Whether `p[1]` and `p[2]` were swapped to wind it.
    pub(crate) swapped: bool,
    /// `[x0, y0, x1, y1]`, never empty.
    pub(crate) region: [i32; 4],
}

impl TriangleSetup {
    pub(crate) fn new(p0: (f32, f32), mut p1: (f32, f32), mut p2: (f32, f32), clip: [i32; 4]) -> Option<Self> {
        let [cl, ct, cr, cb] = clip;
        let mut area2 = edge(p0, p1, p2);
        if area2.abs() <= 1e-6 {
            return None;
        }
        let swapped = area2 < 0.0;
        if swapped {
            std::mem::swap(&mut p1, &mut p2);
            area2 = -area2;
        }
        let x0 = (p0.0.min(p1.0).min(p2.0).floor() as i32).max(cl);
        let y0 = (p0.1.min(p1.1).min(p2.1).floor() as i32).max(ct);
        let x1 = (p0.0.max(p1.0).max(p2.0).ceil() as i32).min(cr);
        let y1 = (p0.1.max(p1.1).max(p2.1).ceil() as i32).min(cb);
        if x0 >= x1 || y0 >= y1 {
            return None;
        }
        Some(Self {
            p: [p0, p1, p2],
            top_left: [is_top_left(p1, p2), is_top_left(p2, p0), is_top_left(p0, p1)],
            area2,
            swapped,
            region: [x0, y0, x1, y1],
        })
    }

    /// The three edge values at pixel `(px, py)`'s centre when it is inside.
    pub(crate) fn inside(&self, px: i32, py: i32) -> Option<[f32; 3]> {
        let [p0, p1, p2] = self.p;
        let pt = (px as f32 + 0.5, py as f32 + 0.5);
        let e = [edge(p1, p2, pt), edge(p2, p0, pt), edge(p0, p1, pt)];
        let side = |e: f32, top_left: bool| e > 0.0 || (e == 0.0 && top_left);
        (side(e[0], self.top_left[0]) && side(e[1], self.top_left[1]) && side(e[2], self.top_left[2]))
            .then_some(e)
    }
}

fn paint_triangle(canvas: &mut Canvas, tri: &TriangleSetup, c: Colour) {
    let [x0, y0, x1, y1] = tri.region;
    for py in y0..y1 {
        let row_off = py as usize * canvas.width;
        for px in x0..x1 {
            if tri.inside(px, py).is_some() {
                canvas.blend(row_off + px as usize, c, 255);
            }
        }
    }
}

/// A gradient rectangle in panel pixels.
pub(crate) struct GradientSetup {
    /// `[x, y, w, h]`.
    pub(crate) area: [i32; 4],
    pub(crate) inv_w: f32,
    pub(crate) inv_h: f32,
    /// `[x0, y0, x1, y1]` in panel pixels, possibly empty.
    pub(crate) region: [i32; 4],
}

impl GradientSetup {
    pub(crate) fn new(area: [i32; 4], clip: [i32; 4]) -> Self {
        let [x, y, w, h] = area;
        let [cl, ct, cr, cb] = clip;
        let row_start = (ct - y).max(0);
        let row_end = (cb - y).min(h);
        let col_start = (cl - x).max(0);
        let col_end = (cr - x).min(w);
        Self {
            area,
            inv_w: if w > 1 { 1.0 / (w - 1) as f32 } else { 0.0 },
            inv_h: if h > 1 { 1.0 / (h - 1) as f32 } else { 0.0 },
            region: [x + col_start, y + row_start, x + col_end, y + row_end],
        }
    }

    /// The colour at pixel `(px, py)` of the corners `[tl, tr, br, bl]`.
    pub(crate) fn colour(&self, corners: &[[f32; 4]; 4], px: i32, py: i32) -> Colour {
        let [tl, tr, br, bl] = corners;
        let v = flush((py - self.area[1]) as f32 * self.inv_h);
        let u = flush((px - self.area[0]) as f32 * self.inv_w);
        let mut ch = [0_u8; 4];
        for i in 0..4 {
            let top = flush(tl[i] + flush(flush(tr[i] - tl[i]) * u));
            let bot = flush(bl[i] + flush(flush(br[i] - bl[i]) * u));
            let val = flush(top + flush(flush(bot - top) * v));
            ch[i] = (val.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
        Colour(ch[0], ch[1], ch[2], ch[3])
    }
}

fn paint_rect_gradient(canvas: &mut Canvas, gradient: &GradientSetup, corners: [[f32; 4]; 4]) {
    let [x0, y0, x1, y1] = gradient.region;
    for py in y0..y1 {
        let row_off = py as usize * canvas.width;
        for px in x0..x1 {
            let pixel = gradient.colour(&corners, px, py);
            if pixel.3 > 0 {
                canvas.blend(row_off + px as usize, pixel, 255);
            }
        }
    }
}

fn sample_bilinear(img: &RgbaImage, u: f32, v: f32) -> [f32; 4] {
    let w = img.width();
    let h = img.height();
    if w == 0 || h == 0 {
        return [0.0; 4];
    }
    let u = if u.is_finite() { u.clamp(0.0, 1.0) } else { 0.0 };
    let v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    let fx = (u * w as f32 - 0.5).clamp(0.0, (w - 1) as f32);
    let fy = (v * h as f32 - 0.5).clamp(0.0, (h - 1) as f32);
    let x0 = fx.floor() as u32;
    let y0 = fy.floor() as u32;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;

    let p00 = img.get_pixel(x0, y0).0;
    let p10 = img.get_pixel(x1, y0).0;
    let p01 = img.get_pixel(x0, y1).0;
    let p11 = img.get_pixel(x1, y1).0;

    let mut out = [0.0_f32; 4];
    for c in 0..4 {
        let top = f32::from(p00[c]) + (f32::from(p10[c]) - f32::from(p00[c])) * tx;
        let bot = f32::from(p01[c]) + (f32::from(p11[c]) - f32::from(p01[c])) * tx;
        out[c] = (top + (bot - top) * ty) / 255.0;
    }
    out
}

/// One mesh triangle in panel pixels, its vertices in the order [`TriangleSetup`] wound them.
pub(crate) struct MeshTriangle {
    pub(crate) tri: TriangleSetup,
    pub(crate) vertices: [MeshVertex; 3],
    /// Clamped vertex colours.
    pub(crate) colours: [[f32; 4]; 3],
    pub(crate) inv_area: f32,
}

impl MeshTriangle {
    pub(crate) fn new(
        origin: (f32, f32),
        vertices: &[MeshVertex],
        index: [u32; 3],
        clip: [i32; 4],
    ) -> Option<Self> {
        let (Some(&v0), Some(&v1), Some(&v2)) = (
            vertices.get(index[0] as usize),
            vertices.get(index[1] as usize),
            vertices.get(index[2] as usize),
        ) else {
            return None;
        };
        let local = |v: MeshVertex| (v.x - origin.0, v.y - origin.1);
        let tri = TriangleSetup::new(local(v0), local(v1), local(v2), clip)?;
        let vertices = if tri.swapped { [v0, v2, v1] } else { [v0, v1, v2] };
        let colours = vertices.map(|v| clamp_rgba_f32([v.r, v.g, v.b, v.a]));
        let inv_area = flush(1.0 / tri.area2);
        Some(Self {
            tri,
            vertices,
            colours,
            inv_area,
        })
    }

    /// Pixel `(px, py)`'s colour when it is inside.
    pub(crate) fn shade(&self, texture: Option<&RgbaImage>, px: i32, py: i32) -> Option<Colour> {
        let e = self.tri.inside(px, py)?;
        let b = e.map(|e| flush(e * self.inv_area));
        let mix = |k: [f32; 3]| {
            flush(flush(flush(b[0] * k[0]) + flush(b[1] * k[1])) + flush(b[2] * k[2]))
        };
        let [c0, c1, c2] = self.colours;
        let mut rgba: [f32; 4] = std::array::from_fn(|i| mix([c0[i], c1[i], c2[i]]));
        if let Some(tex) = texture {
            let [v0, v1, v2] = self.vertices;
            let u = mix([v0.u, v1.u, v2.u]);
            let v = mix([v0.v, v1.v, v2.v]);
            let sample = sample_bilinear(tex, u, v);
            for i in 0..4 {
                rgba[i] = flush(rgba[i] * sample[i]);
            }
        }
        Some(colour(rgba[0], rgba[1], rgba[2], rgba[3]))
    }
}

fn paint_mesh_triangle(canvas: &mut Canvas, texture: Option<&RgbaImage>, tri: &MeshTriangle) {
    let [x0, y0, x1, y1] = tri.tri.region;
    for py in y0..y1 {
        let row_off = py as usize * canvas.width;
        for px in x0..x1 {
            if let Some(pixel) = tri.shade(texture, px, py)
                && pixel.3 > 0
            {
                canvas.blend(row_off + px as usize, pixel, 255);
            }
        }
    }
}

fn paint_line(
    canvas: &mut Canvas,
    from: (i32, i32),
    to: (i32, i32),
    thickness: i32,
    colour: Colour,
    clip: [i32; 4],
) {
    let [cl, ct, cr, cb] = clip;
    let (mut lx, mut ly) = from;
    let (dx, dy) = ((to.0 - lx).abs(), -(to.1 - ly).abs());
    let (sx, sy) = ((to.0 - lx).signum(), (to.1 - ly).signum());
    let mut error = dx + dy;
    loop {
        if lx >= cl && lx < cr {
            let y0 = ly.max(ct);
            let y1 = (ly + thickness).min(cb);
            if y0 < y1 {
                canvas.rect(lx, y0, 1, y1 - y0, colour);
            }
        }
        if (lx, ly) == to {
            break;
        }
        let twice = 2 * error;
        if twice >= dy {
            error += dy;
            lx += sx;
        }
        if twice <= dx {
            error += dx;
            ly += sy;
        }
    }
}

fn paint_text(
    canvas: &mut Canvas,
    at: (i32, i32),
    s: &str,
    spec: TextSpec,
    c: Colour,
    clip: [i32; 4],
) {
    let [cl, ct, cr, cb] = clip;
    for place in glyph_places(at, s, &spec) {
        let [left, top, w, h] = place.rect;
        for row in (ct - top).max(0)..(cb - top).min(h) {
            let py = top + row;
            for col in (cl - left).max(0)..(cr - left).min(w) {
                let px = left + col;
                let coverage = u32::from(place.coverage(&spec, row, col));
                if coverage > 0 {
                    canvas.blend(py as usize * canvas.width + px as usize, c, coverage);
                }
            }
        }
    }
}

/// Where one glyph of a text lands, in the text's pixels.
pub(crate) struct GlyphPlace {
    /// `[left, top, width, height]`, width and height positive.
    pub(crate) rect: [i32; 4],
    pub(crate) glyph: font::Glyph,
}

impl GlyphPlace {
    /// Coverage at `(row, col)` of `rect`: the atlas texel, or for a scaled text the bilinear sample in `f64`.
    pub(crate) fn coverage(&self, spec: &TextSpec, row: i32, col: i32) -> u8 {
        let g = self.glyph;
        let width = spec.atlas.width as usize;
        if spec.factor == 1.0 {
            let texel = (i32::from(g.y) + row) as usize * width + (i32::from(g.x) + col) as usize;
            return spec.atlas.coverage[texel];
        }
        let source = |pixel: i32, length: u8| {
            let edge = usize::from(length - 1);
            let coord = ((f64::from(pixel) + 0.5) / spec.factor - 0.5).clamp(0.0, edge as f64);
            let low = coord as usize;
            (low, (low + 1).min(edge), coord.fract())
        };
        let (y0, y1, fy) = source(row, g.h);
        let row_at = |off: usize| (usize::from(g.y) + off) * width + usize::from(g.x);
        let (r0, r1) = (row_at(y0), row_at(y1));
        let (x0, x1, fx) = source(col, g.w);
        let sample = |r: usize| {
            let a = f64::from(spec.atlas.coverage[r + x0]);
            let b = f64::from(spec.atlas.coverage[r + x1]);
            a + (b - a) * fx
        };
        let (upper, lower) = (sample(r0), sample(r1));
        (upper + (lower - upper) * fy).round() as u8
    }
}

/// The glyphs of `s` drawn at `at` (the text box's top-left), in order; empty glyphs left out.
pub(crate) fn glyph_places(at: (i32, i32), s: &str, spec: &TextSpec) -> Vec<GlyphPlace> {
    let (x, y) = at;
    let baseline = y + spec.ascent;
    let mut places = Vec::new();
    if spec.factor == 1.0 {
        let mut pen_64 = x * 64;
        for ch in s.chars() {
            let g = spec.atlas.glyph(spec.font, ch);
            if g.w > 0 && g.h > 0 {
                let left = ((pen_64 + 32) >> 6) + i32::from(g.left);
                let top = baseline + i32::from(g.top);
                places.push(GlyphPlace {
                    rect: [left, top, i32::from(g.w), i32::from(g.h)],
                    glyph: g,
                });
            }
            pen_64 += g.advance_64;
        }
        return places;
    }

    let scaled = |v: f64| (v * spec.factor).round() as i32;
    let mut pen = 0.0_f64;
    for ch in s.chars() {
        let g = spec.atlas.glyph(spec.font, ch);
        if g.w > 0 && g.h > 0 {
            let gw = scaled(f64::from(g.w)).max(1);
            let gh = scaled(f64::from(g.h)).max(1);
            let left = x + scaled(pen + f64::from(g.left));
            let top = baseline + scaled(f64::from(g.top));
            places.push(GlyphPlace {
                rect: [left, top, gw, gh],
                glyph: g,
            });
        }
        pen += f64::from(g.advance_64) / 64.0;
    }
    places
}

// SAFETY: the overlay table is lent synchronously. Each operation has exclusive
// access until it returns, with no callbacks into any plugin from here.
unsafe fn list<'a>(ctx: usize) -> &'a mut List<'a> {
    unsafe { &mut *(ctx as *mut List<'a>) }
}

fn px(n: f32) -> i32 {
    if n.is_finite() {
        n.round().clamp(-32768., 32768.) as i32
    } else {
        0
    }
}

fn clamp_rgba_f32(rgba: [f32; 4]) -> [f32; 4] {
    rgba.map(|v| if v.is_finite() { flush(v.clamp(0.0, 1.0)) } else { 0.0 })
}

fn overdrive_tint(r: f32, g: f32, b: f32, a: f32) -> [f32; 4] {
    let rgb = |v: f32| if v.is_finite() { flush(v.clamp(0.0, 2.0)) } else { 0.0 };
    let alpha = if a.is_finite() { flush(a.clamp(0.0, 1.0)) } else { 0.0 };
    [rgb(r), rgb(g), rgb(b), alpha]
}

/// `v`, or 0 when it is nearer 0 than [`TINY_COORDINATE`].
fn coordinate(v: f32) -> f32 {
    if v.abs() < TINY_COORDINATE { 0.0 } else { v }
}

/// `v`, or +0 when it is nearer 0 than 2^-125.
///
/// A card may flush results below `f32::MIN_POSITIVE` (2^-126) to zero, before or after rounding, or keep them; the
/// CPU keeps them. Flushing every colour and texture-coordinate step at 2^-125 on both sides makes the choice
/// moot: a value below it is 0 either way, and a value at or above it is a normal number both round alike. Such
/// values are far below one 255th, so no colour drawn changes.
pub(crate) fn flush(v: f32) -> f32 {
    if v.abs() < FLUSH_BELOW { 0.0 } else { v }
}

const FLUSH_BELOW: f32 = f32::MIN_POSITIVE * 2.0; // 2^-125

fn colour(r: f32, g: f32, b: f32, a: f32) -> Colour {
    let part = |n: f32| {
        if n.is_finite() {
            (n.clamp(0., 1.) * 255.).round() as u8
        } else {
            0
        }
    };
    Colour(part(r), part(g), part(b), part(a))
}

unsafe extern "C" fn rect(
    ctx: usize,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    g: f32,
    b: f32,
    a: f32,
    radius: f32,
) {
    unsafe { list(ctx) }.rect(x, y, w, h, r, g, b, a, radius);
}

unsafe extern "C" fn outline(
    ctx: usize,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    g: f32,
    b: f32,
    a: f32,
    radius: f32,
    thickness: f32,
) {
    unsafe { list(ctx) }.outline(x, y, w, h, r, g, b, a, radius, thickness);
}

unsafe extern "C" fn line(
    ctx: usize,
    x: f32,
    y: f32,
    x2: f32,
    y2: f32,
    r: f32,
    g: f32,
    b: f32,
    a: f32,
    thickness: f32,
) {
    unsafe { list(ctx) }.line(x, y, x2, y2, r, g, b, a, thickness);
}

fn is_display_only(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|ch| matches!(ch, ' ' | '+' | ',' | '-' | '.' | '0'..='9'))
}

fn text_spec(rows: u32, s: &str, raw_scale: f32) -> TextSpec {
    let scale = if raw_scale.is_finite() {
        raw_scale.clamp(0.25, MAX_TEXT_SCALE)
    } else {
        1.0
    };
    let base = font::atlas_for_rows(rows);
    let target_milli = f64::from(base.scale_milli) * f64::from(scale);
    let atlases = font::atlases();

    let (atlas, font, factor) = if scale >= 2.5 && is_display_only(s) {
        let chosen = if target_milli <= 3400.0 {
            &atlases[0]
        } else if target_milli <= 4800.0 && atlases.len() > 1 {
            &atlases[1]
        } else {
            atlases.last().unwrap()
        };
        let native_milli = f64::from(chosen.scale_milli) * 3.0;
        (chosen, Font::Display, target_milli / native_milli)
    } else {
        let font = if scale < 0.95 {
            Font::Label
        } else {
            Font::Value
        };
        let chosen = if target_milli <= 1050.0 {
            &atlases[0]
        } else if target_milli <= 1550.0 && atlases.len() > 1 {
            &atlases[1]
        } else {
            atlases.last().unwrap()
        };
        (chosen, font, target_milli / f64::from(chosen.scale_milli))
    };

    let (raw_ascent, raw_descent) = if font == Font::Display {
        let cap = -i32::from(atlas.glyph(Font::Display, '0').top);
        let comma = atlas.glyph(Font::Display, ',');
        let desc = (i32::from(comma.h) + i32::from(comma.top)).max(0);
        (cap, desc)
    } else {
        let cap =
            (-i32::from(atlas.glyph(font, 'H').top)).max(-i32::from(atlas.glyph(font, '[').top));
        let g = atlas.glyph(font, 'g');
        let desc = (i32::from(g.h) + i32::from(g.top)).max(0);
        (cap, desc)
    };

    let native = (factor - 1.0).abs() <= 0.02;
    let (ascent, descent) = if native {
        (raw_ascent.max(1), raw_descent)
    } else {
        (
            (f64::from(raw_ascent) * factor).round().max(1.0) as i32,
            (f64::from(raw_descent) * factor).round().max(0.0) as i32,
        )
    };
    TextSpec {
        atlas,
        font,
        factor: if native { 1.0 } else { factor },
        ascent,
        height: (ascent + descent).max(1),
    }
}

fn metrics(rows: u32, s: &str, scale: f32) -> (TextSpec, i32, i32) {
    let spec = text_spec(rows, s, scale);
    if s.is_empty() {
        return (spec, 0, spec.height);
    }
    let width = if spec.factor == 1.0 {
        let mut pen_64 = 0_i32;
        let mut right = 0_i32;
        for ch in s.chars() {
            let g = spec.atlas.glyph(spec.font, ch);
            if g.w > 0 {
                let pen_px = (pen_64 + 32) >> 6;
                right = right.max(pen_px + i32::from(g.left) + i32::from(g.w));
            }
            pen_64 += g.advance_64;
        }
        ((pen_64 + 32) >> 6).max(right).max(0)
    } else {
        let scaled = |v: f64| (v * spec.factor).round() as i32;
        let mut pen = 0.0_f64;
        let mut right = 0_i32;
        for ch in s.chars() {
            let g = spec.atlas.glyph(spec.font, ch);
            if g.w > 0 && g.h > 0 {
                let gw = scaled(f64::from(g.w)).max(1);
                let left = scaled(pen + f64::from(g.left));
                right = right.max(left + gw);
            }
            pen += f64::from(g.advance_64) / 64.0;
        }
        scaled(pen).max(right).max(0)
    };
    (spec, width, spec.height)
}

unsafe extern "C" fn measure(ctx: usize, value: Utf8, scale: f32, w: *mut f32, h: *mut f32) {
    let Some(s) = (unsafe { value.text(16384) }) else {
        return;
    };
    let (width, height) = unsafe { list(ctx) }.measure(s, scale);
    if let Some(w) = unsafe { w.as_mut() } {
        *w = width;
    }
    if let Some(h) = unsafe { h.as_mut() } {
        *h = height;
    }
}

unsafe extern "C" fn text(
    ctx: usize,
    x: f32,
    y: f32,
    value: Utf8,
    scale: f32,
    r: f32,
    g: f32,
    b: f32,
    a: f32,
    align: i32,
) {
    let Some(s) = (unsafe { value.text(16384) }) else {
        return;
    };
    unsafe { list(ctx) }.text(x, y, s, scale, r, g, b, a, align);
}

unsafe extern "C" fn image(
    ctx: usize,
    path: Utf8,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    g: f32,
    b: f32,
    a: f32,
) -> i32 {
    let Some(path) = (unsafe { path.text(4096) }) else {
        return 0;
    };
    i32::from(unsafe { list(ctx) }.draw_image(path, x, y, w, h, r, g, b, a))
}

unsafe extern "C" fn push_clip(ctx: usize, x: f32, y: f32, w: f32, h: f32) {
    unsafe { list(ctx) }.push_clip(x, y, w, h);
}

unsafe extern "C" fn pop_clip(ctx: usize) {
    unsafe { list(ctx) }.pop_clip();
}

unsafe extern "C" fn canvas_create(ctx: usize, width: u32, height: u32) -> u32 {
    unsafe { list(ctx) }.canvas_create(width, height)
}

unsafe extern "C" fn canvas_update(
    ctx: usize,
    id: u32,
    rgba: *const u8,
    byte_len: usize,
    stride_bytes: u32,
) -> i32 {
    i32::from(unsafe { list(ctx).canvas_update(id, rgba, byte_len, stride_bytes) })
}

unsafe extern "C" fn canvas_draw(
    ctx: usize,
    id: u32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    g: f32,
    b: f32,
    a: f32,
) -> i32 {
    i32::from(unsafe { list(ctx) }.canvas_draw(id, x, y, w, h, r, g, b, a))
}

unsafe extern "C" fn canvas_destroy(ctx: usize, id: u32) {
    unsafe { list(ctx) }.canvas_destroy(id);
}

unsafe extern "C" fn image_add(
    ctx: usize,
    path: Utf8,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    g: f32,
    b: f32,
    a: f32,
) -> i32 {
    let Some(path) = (unsafe { path.text(4096) }) else {
        return 0;
    };
    i32::from(unsafe { list(ctx) }.draw_image_add(path, x, y, w, h, r, g, b, a))
}

unsafe extern "C" fn image_release(ctx: usize, path: Utf8) -> i32 {
    let Some(path) = (unsafe { path.text(4096) }) else {
        return 0;
    };
    i32::from(unsafe { list(ctx) }.release_image(path))
}

unsafe extern "C" fn image_load_memory(
    ctx: usize,
    key: u64,
    bytes: *const u8,
    len: usize,
    out_w: *mut u32,
    out_h: *mut u32,
) -> i32 {
    if bytes.is_null() || len == 0 || len > (16 << 20) {
        return 0;
    }
    let slice = unsafe { std::slice::from_raw_parts(bytes, len) };
    let Some((w, h)) = unsafe { list(ctx) }.load_image_memory(key, slice) else {
        return 0;
    };
    if !out_w.is_null() {
        unsafe { out_w.write(w) };
    }
    if !out_h.is_null() {
        unsafe { out_h.write(h) };
    }
    1
}

unsafe extern "C" fn image_draw_memory(
    ctx: usize,
    key: u64,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    g: f32,
    b: f32,
    a: f32,
    additive: i32,
) -> i32 {
    let list = unsafe { list(ctx) };
    let ok = if additive != 0 {
        list.draw_memory_image_add(key, x, y, w, h, r, g, b, a)
    } else {
        list.draw_memory_image(key, x, y, w, h, r, g, b, a)
    };
    i32::from(ok)
}

unsafe extern "C" fn image_release_memory(ctx: usize, key: u64) -> i32 {
    i32::from(unsafe { list(ctx) }.release_image_memory(key))
}

unsafe extern "C" fn canvas_update_rect(
    ctx: usize,
    id: u32,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    rgba: *const u8,
    byte_len: usize,
    stride_bytes: u32,
) -> i32 {
    if rgba.is_null() || byte_len == 0 || byte_len > MAX_CANVAS_BYTES {
        return 0;
    }
    let slice = unsafe { std::slice::from_raw_parts(rgba, byte_len) };
    i32::from(unsafe { list(ctx) }.canvas_update_rect(id, x, y, w, h, slice, stride_bytes))
}

unsafe extern "C" fn canvas_draw_add(
    ctx: usize,
    id: u32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    g: f32,
    b: f32,
    a: f32,
) -> i32 {
    i32::from(unsafe { list(ctx) }.canvas_draw_add(id, x, y, w, h, r, g, b, a))
}

unsafe extern "C" fn circle(
    ctx: usize,
    cx: f32,
    cy: f32,
    radius: f32,
    r: f32,
    g: f32,
    b: f32,
    a: f32,
    thickness: f32,
) {
    unsafe { list(ctx) }.circle(cx, cy, radius, [r, g, b, a], thickness);
}

unsafe extern "C" fn triangle(
    ctx: usize,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    r: f32,
    g: f32,
    b: f32,
    a: f32,
) {
    unsafe { list(ctx) }.triangle((x0, y0), (x1, y1), (x2, y2), [r, g, b, a]);
}

unsafe extern "C" fn rect_gradient(
    ctx: usize,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    corners: *const [f32; 4],
) {
    if corners.is_null() {
        return;
    }
    let [tl, tr, br, bl] = unsafe { corners.cast::<[[f32; 4]; 4]>().read() };
    unsafe { list(ctx) }.rect_gradient(x, y, w, h, tl, tr, br, bl);
}

unsafe extern "C" fn draw_mesh(
    ctx: usize,
    canvas_id: u32,
    vertices: *const MeshVertex,
    vertex_count: usize,
    indices: *const u32,
    index_count: usize,
) {
    if vertices.is_null()
        || indices.is_null()
        || vertex_count == 0
        || index_count < 3
        || vertex_count > MAX_MESH_VERTICES
        || index_count > MAX_MESH_INDICES
    {
        return;
    }
    let verts = unsafe { std::slice::from_raw_parts(vertices, vertex_count) };
    let idxs = unsafe { std::slice::from_raw_parts(indices, index_count) };
    unsafe { list(ctx) }.draw_mesh(canvas_id, verts, idxs);
}

pub struct ModFrame {
    pub origin: (u32, u32),
    pub size: (u32, u32),
    pub pixels: Vec<[u8; 4]>,
}

impl ModCanvas {
    /// Runs `draw` and paints what it drew on the CPU.
    pub fn render(&mut self, output: (u32, u32), draw: impl FnOnce(&Overlay)) -> Option<ModFrame> {
        self.collect(output, draw).rasterize()
    }

    /// Runs `draw` and keeps what it drew, to be painted on the CPU ([`DrawList::rasterize`]) or the card.
    pub fn collect(&mut self, output: (u32, u32), draw: impl FnOnce(&Overlay)) -> DrawList {
        let (w, h) = output;
        let mut list = List::new(output, self);
        draw(&Overlay {
            size: size_of::<Overlay>() as u32,
            ctx: std::ptr::from_mut(&mut list) as usize,
            width: w as f32,
            height: h as f32,
            rect,
            outline,
            line,
            text,
            measure,
            image,
            push_clip,
            pop_clip,
            canvas_create,
            canvas_update,
            canvas_draw,
            canvas_destroy,
            image_add,
            image_release,
            image_load_memory,
            image_draw_memory,
            image_release_memory,
            canvas_update_rect,
            canvas_draw_add,
            circle,
            triangle,
            rect_gradient,
            draw_mesh,
        });
        list.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn circle_distance_is_what_hypotf_gave() {
        // `distance` replaced `f32::hypot` (the C library's `hypotf`) so the card can compute it too; on glibc
        // 2.35 and later they agree for every input, so no circle's pixels changed.
        let mut state = 0x1234_5678_9abc_def0_u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let edges = [0.0, -0.0, 0.5, 1e-45, 1e-38, 1e-20, 3.0, 4.0, 1e19, 3e38, f32::MAX, f32::INFINITY];
        for &dx in &edges {
            for &dy in &edges {
                assert_eq!(distance(dx, dy).to_bits(), dx.hypot(dy).to_bits(), "({dx}, {dy})");
            }
        }
        for _ in 0..2_000_000 {
            let bits = next();
            // Pixel-centre offsets on a 4K panel, and any finite floats.
            let (dx, dy) = if bits & 1 == 0 {
                let at = |v: u64| (v % 8_000_000) as f32 / 1024.0 - 3906.0;
                (at(bits >> 1), at(bits >> 33))
            } else {
                let any = |v: u64| f32::from_bits(v as u32 & 0x7F7F_FFFF);
                (any(bits >> 1), any(bits >> 32))
            };
            assert_eq!(distance(dx, dy).to_bits(), dx.hypot(dy).to_bits(), "({dx:e}, {dy:e})");
        }
    }

    #[test]
    fn nested_clip_stack_culls_disjoint_items_and_clips_rect_line_text_and_canvas_pixels() {
        let output = (32, 32);
        let mut images = ModCanvas::default();

        // Items completely outside an active or disjoint clip produce no panel at all.
        let culled = images.render(output, |d| unsafe {
            (d.push_clip)(d.ctx, 4., 4., 6., 6.);
            (d.rect)(d.ctx, 12., 12., 8., 8., 1., 0., 0., 1., 0.);
            (d.push_clip)(d.ctx, 20., 20., 4., 4.);
            (d.rect)(d.ctx, 0., 0., 32., 32., 0., 1., 0., 1., 0.);
            (d.pop_clip)(d.ctx);
            (d.pop_clip)(d.ctx);
        });
        assert!(culled.is_none());

        // Anchor the panel across [0..16, 0..16] with a dim pixel at corners so canvas covers 16x16,
        // then draw rect, line, text, and canvas icon inside nested clip [4..10, 4..10].
        let panel = images.render(output, |d| unsafe {
            (d.rect)(d.ctx, 0., 0., 1., 1., 0., 0., 1., 1., 0.);
            (d.rect)(d.ctx, 15., 15., 1., 1., 0., 0., 1., 1., 0.);

            let cid = (d.canvas_create)(d.ctx, 2, 2);
            assert_ne!(cid, 0);
            let tex = [255_u8, 255, 0, 255].repeat(4);
            assert_eq!((d.canvas_update)(d.ctx, cid, tex.as_ptr(), tex.len(), 0), 1);

            (d.push_clip)(d.ctx, 2., 2., 12., 12.);
            (d.push_clip)(d.ctx, 4., 4., 6., 6.);
            // Intersection is [4..10, 4..10]. Draw primitives overflowing all four sides:
            (d.rect)(d.ctx, 0., 0., 16., 16., 1., 0., 0., 1., 0.);
            (d.line)(d.ctx, 0., 5., 15., 5., 0., 1., 0., 1., 3.);
            (d.text)(d.ctx, 1., 1., Utf8::new("WWWW"), 1., 1., 1., 1., 1., 0);
            assert_eq!(
                (d.canvas_draw)(d.ctx, cid, 2., 2., 12., 12., 1., 1., 1., 1.),
                1
            );
            (d.pop_clip)(d.ctx);
            (d.pop_clip)(d.ctx);
            // Extra pop on empty stack is a safe no-op.
            (d.pop_clip)(d.ctx);
        })
        .unwrap();

        assert_eq!(panel.size, (16, 16));
        for y in 0..16_usize {
            for x in 0..16_usize {
                let px = panel.pixels[y * 16 + x];
                let in_anchor = (x == 0 && y == 0) || (x == 15 && y == 15);
                let in_clip = (4..10).contains(&x) && (4..10).contains(&y);
                if in_anchor {
                    assert_eq!(px, [0, 0, 255, 255], "anchor at ({x}, {y})");
                } else if in_clip {
                    assert_ne!(px[3], 0, "clipped interior at ({x}, {y}) should be painted");
                } else {
                    assert_eq!(px, [0, 0, 0, 0], "bleed outside clip at ({x}, {y})");
                }
            }
        }
    }

    #[test]
    fn scaled_text_measurement_matches_rendered_bounds_across_scales() {
        let output = (512, 512);
        let mut images = ModCanvas::default();
        let cases = [
            ("downscaled_label", "Signal", 0.5_f32),
            ("native_value", "Signal", 1.0),
            ("upscaled_alpha", "Signal", 2.5),
            ("large_display_digits", "120.5", 3.0),
            ("non_finite_defaults_to_one", "Signal", f32::NAN),
        ];
        let mut widths = Vec::new();
        let mut heights = Vec::new();
        for (name, sample, scale) in cases {
            let mut measured = (0.0_f32, 0.0_f32);
            let panel = images.render(output, |d| unsafe {
                (d.measure)(
                    d.ctx,
                    Utf8::new(sample),
                    scale,
                    &mut measured.0,
                    &mut measured.1,
                );
                (d.text)(d.ctx, 10., 10., Utf8::new(sample), scale, 1., 1., 1., 1., 0);
            })
            .unwrap();
            assert_eq!(
                panel.size,
                (measured.0 as u32, measured.1 as u32),
                "case {name}: measure must match rendered panel bounds"
            );
            assert!(
                panel.pixels.iter().any(|p| p[3] > 0),
                "case {name}: rendered glyphs must emit visible coverage"
            );
            widths.push(measured.0);
            heights.push(measured.1);
        }
        // 0.5x < 1.0x < 2.5x monotonically in both width and height; NaN matches 1.0x.
        assert!(widths[0] < widths[1] && widths[1] < widths[2]);
        assert!(heights[0] < heights[1] && heights[1] < heights[2]);
        assert_eq!((widths[4], heights[4]), (widths[1], heights[1]));
    }

    #[test]
    fn streaming_canvases_validate_bounds_strides_and_isolate_mid_frame_updates() {
        let output = (16, 16);
        let mut images = ModCanvas::default();
        let panel = images.render(output, |d| unsafe {
            for (bad_w, bad_h) in [(0, 4), (4, 0), (2049, 1), (1, 2049)] {
                assert_eq!((d.canvas_create)(d.ctx, bad_w, bad_h), 0);
            }

            let id = (d.canvas_create)(d.ctx, 2, 2);
            assert_ne!(id, 0);

            // Reject null buffer, unknown id, undersized stride, and short byte_len.
            let padded = [
                255_u8, 0, 0, 255, 0, 255, 0, 255, 99, 99, 99, 99, // row 0 + 4B pad
                0, 0, 255, 255, 255, 255, 255,
                255, // row 1 (8B needed, no trailing pad required)
            ];
            assert_eq!((d.canvas_update)(d.ctx, id, std::ptr::null(), 16, 0), 0);
            assert_eq!(
                (d.canvas_update)(d.ctx, id + 99, padded.as_ptr(), padded.len(), 12),
                0
            );
            assert_eq!(
                (d.canvas_update)(d.ctx, id, padded.as_ptr(), padded.len(), 7),
                0
            );
            assert_eq!((d.canvas_update)(d.ctx, id, padded.as_ptr(), 19, 12), 0);
            assert_eq!(
                (d.canvas_update)(d.ctx, id, padded.as_ptr(), padded.len(), 12),
                1
            );

            // Draw first snapshot at (0, 0), then overwrite same canvas mid-frame and draw at (2, 0).
            assert_eq!(
                (d.canvas_draw)(d.ctx, id, 0., 0., 2., 2., 1., 1., 1., 1.),
                1
            );
            let solid_green = [0_u8, 200, 0, 255].repeat(4);
            assert_eq!(
                (d.canvas_update)(d.ctx, id, solid_green.as_ptr(), solid_green.len(), 0),
                1
            );
            assert_eq!(
                (d.canvas_draw)(d.ctx, id, 2., 0., 2., 2., 1., 1., 1., 1.),
                1
            );

            (d.canvas_destroy)(d.ctx, id);
            assert_eq!(
                (d.canvas_draw)(d.ctx, id, 0., 0., 2., 2., 1., 1., 1., 1.),
                0
            );
        })
        .unwrap();

        assert_eq!(panel.size, (4, 2));
        // Left 2x2 preserved first snapshot despite mid-frame update; right 2x2 shows second snapshot.
        assert_eq!(panel.pixels[0], [255, 0, 0, 255]);
        assert_eq!(panel.pixels[1], [0, 255, 0, 255]);
        assert_eq!(panel.pixels[2], [0, 200, 0, 255]);
        assert_eq!(panel.pixels[4], [0, 0, 255, 255]);
        assert_eq!(images.canvas_bytes, 0);
    }

    fn render_list(
        output: (u32, u32),
        images: &mut ModCanvas,
        draw: impl FnOnce(&mut List<'_>),
    ) -> Option<ModFrame> {
        let mut list = List::new(output, images);
        draw(&mut list);
        list.finish().rasterize()
    }

    fn encode_image_bytes(img: &RgbaImage, format: image::ImageFormat) -> Vec<u8> {
        let mut cursor = std::io::Cursor::new(Vec::new());
        let dyn_img = match format {
            image::ImageFormat::Jpeg => image::DynamicImage::ImageRgba8(img.clone()).to_rgb8().into(),
            _ => image::DynamicImage::ImageRgba8(img.clone()),
        };
        dyn_img.write_to(&mut cursor, format).unwrap();
        cursor.into_inner()
    }

    #[test]
    fn a_mods_text_is_as_wide_as_in_segoe_ui_at_every_resolution() {
        // Their widths in Segoe UI Semibold, in em.
        let lines = [
            ("Player", 2.83_f32),
            ("Weather and time", 8.276),
            ("Spawn vehicles, people, animals and objects.", 20.525),
        ];
        let mut images = ModCanvas::default();
        for rows in [720, 900, 1080, 1440, 1600, 2160] {
            let draw = |surface: &Overlay| {
                for size in [0.0135_f32, 0.018, 0.025, 0.05] {
                    let scale = surface.text_scale(size);
                    for (line, em) in lines {
                        let mut width = 0.0;
                        let text = Utf8::new(line);
                        unsafe { (surface.measure)(surface.ctx, text, scale, &mut width, std::ptr::null_mut()) };
                        let want = em * size * rows as f32;
                        // Inter's letters differ by a few percent each, and widths are whole pixels.
                        assert!(
                            (width - want).abs() <= want * 0.045 + 1.0,
                            "{rows} rows, size {size}, {line:?}: {width} px, want {want}"
                        );
                    }
                }
            };
            let _ = images.render((rows * 16 / 9, rows), draw);
        }
    }

    #[test]
    fn text_scale_supports_up_to_16x_and_matches_rendered_bounds() {
        let output = (512, 512);
        let mut images = ModCanvas::default();
        let cases = [
            ("4x_alpha", "A", 4.0_f32),
            ("8x_alpha", "A", 8.0),
            ("16x_alpha", "A", 16.0),
            ("clamped_24x_alpha", "A", 24.0),
            ("16x_digits", "8", 16.0),
        ];
        let mut sizes = Vec::new();
        for (name, sample, scale) in cases {
            let mut measured = (0.0_f32, 0.0_f32);
            let panel = render_list(output, &mut images, |l| {
                measured = l.measure(sample, scale);
                l.text(4.0, 4.0, sample, scale, 1.0, 1.0, 1.0, 1.0, 0);
            })
            .unwrap();
            assert_eq!(
                panel.size,
                (measured.0 as u32, measured.1 as u32),
                "case {name}: measure must match rendered bounds"
            );
            assert!(
                panel.pixels.iter().any(|p| p[3] > 0),
                "case {name}: must emit visible glyph pixels"
            );
            sizes.push(panel.size);
        }
        assert!(sizes[0].0 < sizes[1].0 && sizes[1].0 < sizes[2].0);
        assert!(sizes[0].1 < sizes[1].1 && sizes[1].1 < sizes[2].1);
        assert_eq!(sizes[3], sizes[2], "24x must clamp to 16x");
    }

    #[test]
    fn file_and_memory_images_decode_webp_bmp_and_gif() {
        // Independently encoded 2x2 red images; GIF has a second, blue frame.
        // The static HUD image API must decode only its first frame.
        let cases: &[(&str, &[u8])] = &[
            (
                "webp",
                &[
                    0x52, 0x49, 0x46, 0x46, 0x1c, 0x00, 0x00, 0x00, 0x57, 0x45, 0x42, 0x50, 0x56, 0x50,
                    0x38, 0x4c, 0x0f, 0x00, 0x00, 0x00, 0x2f, 0x01, 0x40, 0x00, 0x00, 0x07, 0x10, 0xfd,
                    0x8f, 0xfe, 0x07, 0x22, 0xa2, 0xff, 0x01, 0x00,
                ],
            ),
            (
                "bmp",
                &[
                    0x42, 0x4d, 0x46, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x36, 0x00, 0x00,
                    0x00, 0x28, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00,
                    0x01, 0x00, 0x18, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00, 0x00, 0xc4,
                    0x0e, 0x00, 0x00, 0xc4, 0x0e, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
                    0x00, 0x00, 0x00, 0x00, 0xff, 0x00, 0x00, 0xff, 0x00, 0x00, 0x00, 0x00, 0xff,
                    0x00, 0x00, 0xff, 0x00, 0x00,
                ],
            ),
            (
                "gif",
                &[
                    0x47, 0x49, 0x46, 0x38, 0x39, 0x61, 0x02, 0x00, 0x02, 0x00, 0x81, 0x00, 0x00,
                    0xff, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x21,
                    0xff, 0x0b, 0x4e, 0x45, 0x54, 0x53, 0x43, 0x41, 0x50, 0x45, 0x32, 0x2e, 0x30,
                    0x03, 0x01, 0x00, 0x00, 0x00, 0x21, 0xf9, 0x04, 0x00, 0x0a, 0x00, 0x00, 0x00,
                    0x2c, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x02, 0x00, 0x00, 0x08, 0x06, 0x00,
                    0x01, 0x08, 0x04, 0x10, 0x10, 0x00, 0x21, 0xf9, 0x04, 0x01, 0x0a, 0x00, 0x01,
                    0x00, 0x2c, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x02, 0x00, 0x81, 0x00, 0x00,
                    0xff, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x08, 0x06, 0x00,
                    0x01, 0x08, 0x04, 0x10, 0x10, 0x00, 0x3b,
                ],
            ),
        ];
        let dir = tempfile::tempdir().unwrap();
        for &(format, bytes) in cases {
            let mut images = ModCanvas::with_cache_limit(1024);
            assert_eq!(images.load_image_memory(1, bytes), Some((2, 2)), "{format}");
            let decoded = images.get_memory(1).unwrap();
            assert_eq!(decoded.as_raw(), &[255, 0, 0, 255].repeat(4), "{format}");
            assert_eq!(images.load_image_memory(2, &bytes[..20]), None, "{format}");

            let path = dir.path().join(format!("red.{format}"));
            std::fs::write(&path, bytes).unwrap();
            let decoded = images.get(path.to_str().unwrap()).unwrap();
            assert_eq!(decoded.dimensions(), (2, 2), "{format}");
            assert_eq!(decoded.as_raw(), &[255, 0, 0, 255].repeat(4), "{format}");
            assert!(images.release_image(path.to_str().unwrap()));
            std::fs::write(&path, &bytes[..20]).unwrap();
            assert!(images.get(path.to_str().unwrap()).is_none(), "{format}");
        }
    }

    #[test]
    fn tiff_images_decode_from_file_and_memory_within_the_size_cap() {
        let dir = tempfile::tempdir().unwrap();
        let red = RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]));
        let small = encode_image_bytes(&red, image::ImageFormat::Tiff);
        let mut images = ModCanvas::with_cache_limit(1 << 20);
        assert_eq!(images.load_image_memory(1, &small), Some((2, 2)));
        assert_eq!(images.get_memory(1).unwrap().as_raw(), &[255, 0, 0, 255].repeat(4));
        let path = dir.path().join("red.tiff");
        std::fs::write(&path, &small).unwrap();
        let decoded = images.get(path.to_str().unwrap()).unwrap();
        assert_eq!(decoded.as_raw(), &[255, 0, 0, 255].repeat(4));

        // One pixel past the cap in either direction is refused.
        for (w, h) in [(4097, 1), (1, 4097)] {
            let wide = encode_image_bytes(&RgbaImage::new(w, h), image::ImageFormat::Tiff);
            assert_eq!(images.load_image_memory(2, &wide), None, "{w}x{h}");
        }
    }

    #[test]
    fn lru_image_cache_evicts_oldest_entry_and_handles_release_and_memory_decode() {
        let dir = tempfile::tempdir().unwrap();
        let path_a = dir.path().join("a.png");
        let path_b = dir.path().join("b.png");
        let path_c = dir.path().join("c.png");
        // Each 16x16 RGBA image is 1024 decoded bytes; limit 2048 holds exactly 2 entries.
        RgbaImage::from_pixel(16, 16, image::Rgba([255, 0, 0, 255]))
            .save(&path_a)
            .unwrap();
        RgbaImage::from_pixel(16, 16, image::Rgba([0, 255, 0, 255]))
            .save(&path_b)
            .unwrap();
        RgbaImage::from_pixel(16, 16, image::Rgba([0, 0, 255, 255]))
            .save(&path_c)
            .unwrap();

        let sa = path_a.to_str().unwrap();
        let sb = path_b.to_str().unwrap();
        let sc = path_c.to_str().unwrap();

        let mut images = ModCanvas::with_cache_limit(2048);
        assert_eq!(images.get(sa).unwrap().get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(images.get(sb).unwrap().get_pixel(0, 0).0, [0, 255, 0, 255]);
        assert_eq!(images.cached_bytes(), 2048);

        // Touch A so B becomes least-recently-used, then overwrite both on disk.
        assert_eq!(images.get(sa).unwrap().get_pixel(0, 0).0, [255, 0, 0, 255]);
        RgbaImage::from_pixel(16, 16, image::Rgba([10, 20, 30, 255]))
            .save(&path_a)
            .unwrap();
        RgbaImage::from_pixel(16, 16, image::Rgba([40, 50, 60, 255]))
            .save(&path_b)
            .unwrap();

        // Loading C evicts only B (LRU), keeping A cached with its original pixels.
        assert_eq!(images.get(sc).unwrap().get_pixel(0, 0).0, [0, 0, 255, 255]);
        assert_eq!(images.cached_bytes(), 2048);
        assert_eq!(
            images.get(sa).unwrap().get_pixel(0, 0).0,
            [255, 0, 0, 255],
            "recently used A must remain cached"
        );
        assert!(images.files.contains_key(sc));
        assert!(!images.files.contains_key(sb), "LRU entry B must be evicted");

        // Releasing A forces next get() to reload updated pixels from disk.
        assert!(images.release_image(sa));
        assert!(!images.release_image(sa));
        assert_eq!(images.cached_bytes(), 1024);
        assert_eq!(images.get(sa).unwrap().get_pixel(0, 0).0, [10, 20, 30, 255]);

        // In-memory PNG & JPEG decode, shared LRU budget, key replacement, and release.
        let png_bytes = encode_image_bytes(
            &RgbaImage::from_pixel(16, 16, image::Rgba([200, 100, 50, 255])),
            image::ImageFormat::Png,
        );
        let jpg_bytes = encode_image_bytes(
            &RgbaImage::from_pixel(4, 4, image::Rgba([250, 250, 250, 255])),
            image::ImageFormat::Jpeg,
        );
        assert_eq!(images.load_image_memory(1, &[]), None);
        assert_eq!(images.load_image_memory(1, b"not an image"), None);
        assert_eq!(images.load_image_memory(7, &png_bytes), Some((16, 16)));
        assert_eq!(images.cached_bytes(), 2048);
        assert!(
            !images.files.contains_key(sc),
            "memory decode must evict LRU file C"
        );
        assert_eq!(
            images.get_memory(7).unwrap().get_pixel(0, 0).0,
            [200, 100, 50, 255]
        );
        // Replacing existing key 7 with smaller 4x4 JPEG updates byte accounting cleanly.
        assert_eq!(images.load_image_memory(7, &jpg_bytes), Some((4, 4)));
        assert_eq!(images.cached_bytes(), 1024 + 4 * 4 * 4);
        assert!(images.release_image_memory(7));
        assert!(!images.release_image_memory(7));
        assert!(images.get_memory(7).is_none());
        assert_eq!(images.cached_bytes(), 1024);
    }

    #[test]
    fn canvas_update_rect_updates_only_subrect_validates_bounds_and_preserves_cow() {
        let output = (16, 8);
        let mut images = ModCanvas::default();
        let id = images.create_canvas(8, 8);
        assert_ne!(id, 0);
        let red = [255_u8, 0, 0, 255].repeat(64);
        assert!(unsafe { images.update_canvas(id, red.as_ptr(), red.len(), 0) });

        // 4x2 green patch with 4-byte row padding (stride 20, last row needs only 16 bytes).
        let mut padded_green = Vec::new();
        for _ in 0..4 {
            padded_green.extend_from_slice(&[0, 255, 0, 255]);
        }
        padded_green.extend_from_slice(&[99, 99, 99, 99]); // row 0 padding
        for _ in 0..4 {
            padded_green.extend_from_slice(&[0, 255, 0, 255]);
        }

        let invalid_cases = [
            ("zero_id", 0, 0, 0, 1, 1, padded_green.as_slice(), 0),
            ("unknown_id", id + 99, 0, 0, 1, 1, padded_green.as_slice(), 0),
            ("zero_w", id, 0, 0, 0, 2, padded_green.as_slice(), 0),
            ("zero_h", id, 0, 0, 2, 0, padded_green.as_slice(), 0),
            ("x_oob", id, 5, 0, 4, 2, padded_green.as_slice(), 20),
            ("y_oob", id, 0, 7, 4, 2, padded_green.as_slice(), 20),
            ("x_overflow", id, u32::MAX, 0, 1, 1, padded_green.as_slice(), 0),
            ("small_stride", id, 0, 0, 4, 2, padded_green.as_slice(), 15),
            ("short_slice", id, 2, 3, 4, 2, &padded_green[..35], 20),
        ];
        for (name, cid, x, y, w, h, slice, stride) in invalid_cases {
            assert!(
                !images.canvas_update_rect(cid, x, y, w, h, slice, stride),
                "case {name} must fail"
            );
        }

        let panel = render_list(output, &mut images, |l| {
            assert!(l.canvas_draw(id, 0.0, 0.0, 8.0, 8.0, 1.0, 1.0, 1.0, 1.0));
            assert!(l.canvas_update_rect(id, 2, 3, 4, 2, &padded_green, 20));
            assert!(l.canvas_draw(id, 8.0, 0.0, 8.0, 8.0, 1.0, 1.0, 1.0, 1.0));
        })
        .unwrap();

        assert_eq!(panel.size, (16, 8));
        for y in 0..8_usize {
            for x in 0..8_usize {
                assert_eq!(
                    panel.pixels[y * 16 + x],
                    [255, 0, 0, 255],
                    "first snapshot at ({x}, {y}) must be preserved via CoW"
                );
                let expected = if (2..6).contains(&x) && (3..5).contains(&y) {
                    [0, 255, 0, 255]
                } else {
                    [255, 0, 0, 255]
                };
                assert_eq!(
                    panel.pixels[y * 16 + (8 + x)],
                    expected,
                    "updated snapshot at ({x}, {y})"
                );
            }
        }
    }

    #[test]
    fn additive_blending_applies_overdrive_and_saturation_for_file_memory_and_canvas() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("glow.png");
        RgbaImage::from_pixel(2, 2, image::Rgba([100, 100, 100, 255]))
            .save(&file)
            .unwrap();
        let mem_png = encode_image_bytes(
            &RgbaImage::from_pixel(2, 2, image::Rgba([100, 200, 0, 255])),
            image::ImageFormat::Png,
        );
        let black_png = encode_image_bytes(
            &RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 0, 255])),
            image::ImageFormat::Png,
        );

        let output = (16, 4);
        let mut images = ModCanvas::default();
        assert_eq!(images.load_image_memory(10, &mem_png), Some((2, 2)));
        assert_eq!(images.load_image_memory(11, &black_png), Some((2, 2)));
        let cid = images.create_canvas(2, 2);
        let canvas_src = [100_u8, 100, 100, 255].repeat(4);
        assert!(unsafe { images.update_canvas(cid, canvas_src.as_ptr(), canvas_src.len(), 0) });

        let panel = render_list(output, &mut images, |l| {
            // Missing sources return false cleanly.
            assert!(!l.draw_image_add("/nonexistent/glow.png", 0., 0., 2., 2., 1., 1., 1., 1.));
            assert!(!l.draw_memory_image_add(999, 0., 0., 2., 2., 1., 1., 1., 1.));
            assert!(!l.canvas_draw_add(999, 0., 0., 2., 2., 1., 1., 1., 1.));

            // [0..2]: file image add over opaque base [100, 50, 20, 255] with overdrive [1.5, 1.0, 0.5, 0.5].
            l.rect(0.0, 0.0, 2.0, 2.0, 100.0 / 255.0, 50.0 / 255.0, 20.0 / 255.0, 1.0, 0.0);
            assert!(l.draw_image_add(
                file.to_str().unwrap(),
                0.0,
                0.0,
                2.0,
                2.0,
                1.5,
                1.0,
                0.5,
                0.5
            ));

            // [2..4]: memory image add with 3.0 tint clamped to 2.0 -> [200, 255, 0, 255].
            assert!(l.draw_memory_image_add(10, 2.0, 0.0, 2.0, 2.0, 3.0, 2.0, 1.0, 1.0));

            // [4..6]: canvas add with 2.0 red overdrive over transparent -> [200, 100, 50, 200].
            assert!(l.canvas_draw_add(cid, 4.0, 0.0, 2.0, 2.0, 2.0, 1.0, 0.5, 1.0));

            // [6..8]: pure black additive pixel over transparent must remain transparent [0, 0, 0, 0].
            assert!(l.draw_memory_image_add(11, 6.0, 0.0, 2.0, 2.0, 2.0, 2.0, 2.0, 1.0));
        })
        .unwrap();

        assert_eq!(panel.size, (8, 2));
        assert_eq!(panel.pixels[0], [175, 100, 45, 255]);
        assert_eq!(panel.pixels[2], [200, 255, 0, 255]);
        assert_eq!(panel.pixels[4], [200, 100, 50, 200]);
        assert_eq!(panel.pixels[6], [0, 0, 0, 0]);
    }

    #[test]
    fn vector_primitives_rasterize_circle_triangle_and_gradient_with_clipping() {
        let output = (32, 32);
        let mut images = ModCanvas::default();

        // Filled circle: solid center, anti-aliased rim, empty exterior.
        let filled = render_list(output, &mut images, |l| {
            l.circle(16.0, 16.0, 6.0, [1.0, 0.0, 0.0, 1.0], 0.0);
        })
        .unwrap();
        let ox = filled.origin.0 as usize;
        let oy = filled.origin.1 as usize;
        let w = filled.size.0 as usize;
        let at = |panel: &ModFrame, px: usize, py: usize| -> [u8; 4] {
            let lx = px - panel.origin.0 as usize;
            let ly = py - panel.origin.1 as usize;
            panel.pixels[ly * panel.size.0 as usize + lx]
        };
        assert_eq!(at(&filled, 16, 16), [255, 0, 0, 255]);
        assert!(
            filled.pixels.iter().any(|p| p[3] > 0 && p[3] < 255),
            "filled circle must emit smooth anti-aliased edge coverage"
        );
        assert_eq!(filled.pixels[0], [0, 0, 0, 0], "bbox corner at ({ox},{oy}) must be empty");
        assert!(w >= 12);

        // Stroked ring: empty center, painted rim at exact radius 6.
        let ring = render_list(output, &mut images, |l| {
            l.circle(16.5, 16.5, 6.0, [0.0, 1.0, 0.0, 1.0], 2.0);
        })
        .unwrap();
        assert_eq!(at(&ring, 16, 16), [0, 0, 0, 0], "stroked ring center must stay transparent");
        assert_eq!(at(&ring, 22, 16), [0, 255, 0, 255], "stroked ring perimeter must be painted");

        // Triangle: CW and CCW windings match identically; degenerate collinear triangle is culled.
        let cw = render_list(output, &mut images, |l| {
            l.triangle((4.0, 4.0), (20.0, 4.0), (4.0, 20.0), [0.0, 0.0, 1.0, 1.0]);
        })
        .unwrap();
        let ccw = render_list(output, &mut images, |l| {
            l.triangle((4.0, 4.0), (4.0, 20.0), (20.0, 4.0), [0.0, 0.0, 1.0, 1.0]);
        })
        .unwrap();
        assert_eq!(cw.size, ccw.size);
        assert_eq!(cw.pixels, ccw.pixels);
        assert_eq!(at(&cw, 6, 6), [0, 0, 255, 255]);
        assert_eq!(at(&cw, 18, 18), [0, 0, 0, 0]);
        assert!(
            render_list(output, &mut images, |l| {
                l.triangle((0.0, 0.0), (5.0, 5.0), (10.0, 10.0), [1.0, 1.0, 1.0, 1.0]);
            })
            .is_none()
        );

        // 4-corner bilinear gradient rect clipped to inner sub-region.
        let grad = render_list(output, &mut images, |l| {
            l.rect_gradient(
                0.0,
                0.0,
                8.0,
                8.0,
                [1.0, 0.0, 0.0, 1.0],
                [0.0, 1.0, 0.0, 1.0],
                [1.0, 1.0, 1.0, 1.0],
                [0.0, 0.0, 1.0, 1.0],
            );
        })
        .unwrap();
        assert_eq!(grad.size, (8, 8));
        assert_eq!(grad.pixels[0], [255, 0, 0, 255]);
        assert_eq!(grad.pixels[7], [0, 255, 0, 255]);
        assert_eq!(grad.pixels[7 * 8], [0, 0, 255, 255]);
        assert_eq!(grad.pixels[7 * 8 + 7], [255, 255, 255, 255]);
        let mid = grad.pixels[3 * 8 + 3];
        assert!(mid[0] > 40 && mid[1] > 40 && mid[2] > 40 && mid[3] == 255);

        // Clip stack enforces zero pixel bleed for circle, triangle, and gradient.
        let clipped = render_list(output, &mut images, |l| {
            l.rect(0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0);
            l.rect(15.0, 15.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0);
            l.push_clip(4.0, 4.0, 6.0, 6.0);
            l.circle(8.0, 8.0, 10.0, [1.0, 0.0, 0.0, 1.0], 0.0);
            l.triangle((0.0, 0.0), (16.0, 0.0), (8.0, 16.0), [0.0, 1.0, 0.0, 1.0]);
            l.rect_gradient(
                0.0,
                0.0,
                16.0,
                16.0,
                [1.0, 1.0, 0.0, 1.0],
                [0.0, 1.0, 1.0, 1.0],
                [1.0, 0.0, 1.0, 1.0],
                [1.0, 1.0, 1.0, 1.0],
            );
            l.pop_clip();
        })
        .unwrap();
        for y in 0..16_usize {
            for x in 0..16_usize {
                let in_anchor = (x == 0 && y == 0) || (x == 15 && y == 15);
                let in_clip = (4..10).contains(&x) && (4..10).contains(&y);
                let px = clipped.pixels[y * 16 + x];
                if !in_anchor && !in_clip {
                    assert_eq!(px, [0, 0, 0, 0], "bleed outside clip at ({x}, {y})");
                }
            }
        }
    }

    #[test]
    fn draw_mesh_renders_untextured_and_bilinear_textured_quads_and_honors_clip() {
        use std::mem::offset_of;

        // Pin C ABI vertex layout for immediate-mode draw lists.
        assert_eq!(size_of::<MeshVertex>(), 32);
        assert_eq!(offset_of!(MeshVertex, x), 0);
        assert_eq!(offset_of!(MeshVertex, y), 4);
        assert_eq!(offset_of!(MeshVertex, u), 8);
        assert_eq!(offset_of!(MeshVertex, v), 12);
        assert_eq!(offset_of!(MeshVertex, r), 16);
        assert_eq!(offset_of!(MeshVertex, g), 20);
        assert_eq!(offset_of!(MeshVertex, b), 24);
        assert_eq!(offset_of!(MeshVertex, a), 28);

        let output = (16, 16);
        let mut images = ModCanvas::default();

        // Untextured semi-transparent quad: top-left fill rule prevents diagonal cracks or double-blending.
        let quad_untextured = [
            MeshVertex { x: 0.0, y: 0.0, u: 0.0, v: 0.0, r: 1.0, g: 0.0, b: 0.0, a: 0.5 },
            MeshVertex { x: 8.0, y: 0.0, u: 1.0, v: 0.0, r: 0.0, g: 0.0, b: 1.0, a: 0.5 },
            MeshVertex { x: 8.0, y: 8.0, u: 1.0, v: 1.0, r: 0.0, g: 0.0, b: 1.0, a: 0.5 },
            MeshVertex { x: 0.0, y: 8.0, u: 0.0, v: 1.0, r: 1.0, g: 0.0, b: 0.0, a: 0.5 },
        ];
        let indices = [0, 1, 2, 0, 2, 3];
        let solid = render_list(output, &mut images, |l| {
            l.draw_mesh(0, &quad_untextured, &indices);
        })
        .unwrap();
        assert_eq!(solid.size, (8, 8));
        for y in 0..8_usize {
            for x in 0..8_usize {
                let px = solid.pixels[y * 8 + x];
                assert_eq!(
                    px[3], 128,
                    "pixel ({x}, {y}) must be rasterized exactly once with no diagonal seam"
                );
            }
            assert!(
                solid.pixels[y * 8][0] > solid.pixels[y * 8 + 7][0]
                    && solid.pixels[y * 8 + 7][2] > solid.pixels[y * 8][2],
                "row {y} must interpolate red -> blue left to right"
            );
        }

        // Textured quad sampling a 2x2 canvas with bilinear filtering, strictly clipped.
        let cid = images.create_canvas(2, 2);
        let tex_2x2 = [
            255_u8, 0, 0, 255, // (0,0) red
            0, 255, 0, 255, // (1,0) green
            0, 0, 255, 255, // (0,1) blue
            255, 255, 255, 255, // (1,1) white
        ];
        assert!(unsafe { images.update_canvas(cid, tex_2x2.as_ptr(), tex_2x2.len(), 0) });

        let quad_tex = [
            MeshVertex { x: 0.0, y: 0.0, u: 0.0, v: 0.0, r: 1.0, g: 1.0, b: 1.0, a: 1.0 },
            MeshVertex { x: 8.0, y: 0.0, u: 1.0, v: 0.0, r: 1.0, g: 1.0, b: 1.0, a: 1.0 },
            MeshVertex { x: 8.0, y: 8.0, u: 1.0, v: 1.0, r: 1.0, g: 1.0, b: 1.0, a: 1.0 },
            MeshVertex { x: 0.0, y: 8.0, u: 0.0, v: 1.0, r: 1.0, g: 1.0, b: 1.0, a: 1.0 },
        ];
        let textured = render_list(output, &mut images, |l| {
            l.draw_mesh(cid, &quad_tex, &indices);
        })
        .unwrap();
        assert_eq!(textured.size, (8, 8));
        assert_eq!(textured.pixels[0], [255, 0, 0, 255], "top-left samples red texel");
        assert_eq!(textured.pixels[7], [0, 255, 0, 255], "top-right samples green texel");
        assert_eq!(textured.pixels[7 * 8], [0, 0, 255, 255], "bottom-left samples blue texel");
        assert_eq!(textured.pixels[7 * 8 + 7], [255, 255, 255, 255], "bottom-right samples white");
        // Center pixels near UV (0.5, 0.5) blend all 4 texels smoothly.
        let cpx = textured.pixels[3 * 8 + 3];
        assert!(cpx[0] > 80 && cpx[1] > 40 && cpx[2] > 40 && cpx[3] == 255);

        // Clipping + invalid canvas_id / out-of-bounds indices safety.
        let clipped = render_list(output, &mut images, |l| {
            l.rect(0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0);
            l.rect(7.0, 7.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0);
            l.push_clip(2.0, 2.0, 4.0, 4.0);
            l.draw_mesh(cid, &quad_tex, &indices);
            l.pop_clip();
            l.draw_mesh(999, &quad_tex, &indices);
            l.draw_mesh(0, &quad_tex, &[0, 1, 99]);
        })
        .unwrap();
        for y in 0..8_usize {
            for x in 0..8_usize {
                let in_anchor = (x == 0 && y == 0) || (x == 7 && y == 7);
                let in_clip = (2..6).contains(&x) && (2..6).contains(&y);
                let px = clipped.pixels[y * 8 + x];
                if !in_anchor && !in_clip {
                    assert_eq!(px, [0, 0, 0, 0], "mesh bleed outside clip at ({x}, {y})");
                }
            }
        }
    }

    /// A scene with every kind of item, `nudge` changing one number of it (0: none) and `atlas` the canvas a mesh
    /// and an image read.
    fn scene(d: &Overlay, atlas: u32, nudge: u32) {
        let n = |value: f32, which: u32| if nudge == which { f32::from_bits(value.to_bits() + 1) } else { value };
        unsafe {
            let c = d.ctx;
            (d.rect)(c, 1.0, 2.0, n(30.0, 1), 20.0, 0.2, 0.3, 0.4, 0.9, 3.0);
            (d.outline)(c, 4.0, 5.0, 20.0, 10.0, 0.9, n(0.1, 2), 0.1, 1.0, 2.0, 1.0);
            (d.line)(c, 0.0, 0.0, 40.0, n(30.0, 3), 1.0, 1.0, 1.0, 1.0, 1.0);
            let text = if nudge == 4 { "Players 33" } else { "Players 32" };
            (d.text)(c, 2.0, 22.0, Utf8::new(text), 1.0, 1.0, 1.0, 1.0, 1.0, 0);
            (d.circle)(c, 20.0, 20.0, n(6.0, 5), 0.5, 0.5, 1.0, 1.0, 0.0);
            (d.triangle)(c, 1.0, 1.0, 9.0, 2.0, 4.0, n(8.0, 6), 1.0, 0.0, 0.0, 1.0);
            let corners = [[1.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, n(0.5, 7)], [0.0, 0.0, 1.0, 1.0], [1.0; 4]];
            (d.rect_gradient)(c, 30.0, 2.0, 8.0, 8.0, corners.as_ptr());
            assert_eq!((d.canvas_draw)(c, atlas, 10.0, 10.0, n(6.0, 8), 6.0, 1.0, 1.0, 1.0, 1.0), 1);
            assert_eq!((d.canvas_draw_add)(c, atlas, 12.0, 12.0, 6.0, 6.0, n(1.2, 9), 1.0, 1.0, 1.0), 1);
            let v = |x, y, u, v| MeshVertex { x, y, u, v, r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
            let vertices = [v(2.0, 2.0, 0.0, 0.0), v(30.0, 3.0, 1.0, 0.0), v(28.0, 28.0, n(1.0, 10), 1.0)];
            let indices = if nudge == 11 { [0, 2, 1] } else { [0, 1, 2] };
            (d.draw_mesh)(c, atlas, vertices.as_ptr(), 3, indices.as_ptr(), 3);
            if nudge == 12 {
                (d.rect)(c, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 0.0);
            }
        }
    }

    #[test]
    fn a_list_paints_as_the_last_only_when_nothing_in_it_changed() {
        let output = (48, 32);
        let mut images = ModCanvas::default();
        let mut atlas = 0;
        let texels: Vec<u8> = (0..8 * 8 * 4).map(|i| (i * 29 % 256) as u8).collect();
        let _ = images.collect(output, |d| unsafe {
            atlas = (d.canvas_create)(d.ctx, 8, 8);
            assert_eq!((d.canvas_update)(d.ctx, atlas, texels.as_ptr(), texels.len(), 0), 1);
        });
        let first = images.collect(output, |d| scene(d, atlas, 0));
        let pixels = first.rasterize().unwrap().pixels;
        let last = first.remember();

        // The same calls again: the same list, and the same pixels.
        let again = images.collect(output, |d| scene(d, atlas, 0));
        assert!(again.paints_as(&last), "an unchanged scene");
        assert_eq!(again.rasterize().unwrap().pixels, pixels);

        // One number one step off, a word, the order of a mesh's corners or one more item. A number the list keeps
        // (circles, triangles, gradients, additive tints, mesh vertices) is a change; one rounded to whole pixels or
        // to a byte when collected (a rect's size, an outline's colour, a line's end, a canvas's size) may not be,
        // and then the pixels must be the same too.
        for nudge in 1..=12 {
            let changed = images.collect(output, |d| scene(d, atlas, nudge));
            if [4, 5, 6, 7, 9, 10, 11, 12].contains(&nudge) {
                assert!(!changed.paints_as(&last), "change {nudge} unnoticed");
            } else if changed.paints_as(&last) {
                assert_eq!(changed.rasterize().unwrap().pixels, pixels, "change {nudge} taken for none");
            }
        }
        let elsewhere = images.collect((49, 32), |d| scene(d, atlas, 0));
        assert!(!elsewhere.paints_as(&last), "another output size");

        // The canvas the scene reads, changed in place while no list holds it: a change, though the calls are the same.
        drop(again);
        let _ = images.collect(output, |d| unsafe {
            assert_eq!((d.canvas_update_rect)(d.ctx, atlas, 0, 0, 1, 1, [9u8, 9, 9, 9].as_ptr(), 4, 0), 1);
        });
        let after_update = images.collect(output, |d| scene(d, atlas, 0));
        assert!(!after_update.paints_as(&last), "a changed canvas unnoticed");

        // The same canvas again after it was remembered: the same.
        let last = after_update.remember();
        assert!(images.collect(output, |d| scene(d, atlas, 0)).paints_as(&last));
    }
}
