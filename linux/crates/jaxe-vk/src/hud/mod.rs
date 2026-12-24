//! The sampled performance HUD and the benchmark curtain. Drawn on the CPU and composed as a plane.
//! With frame generation it is copied onto each frame AMD shows, after generation (`Hud::record_held`), so it is
//! never generated. The mods' overlay is painted on the card and composed as a plane on every path
//! ([`ModOverlay`]).

pub(crate) mod encode;
mod glass;
pub(crate) use jaxe_canvas::font;
mod layout;
pub(crate) mod menu;
mod mod_layer;
mod model;
mod overlay;
mod overlay_worker;
pub(crate) mod paint;
mod panel;
mod panel_font;
mod perf;
mod stats;
pub(crate) mod theme;

use std::sync::{Arc, Mutex, Weak, mpsc};

use crate::layers::{Layer, Pass};

#[cfg(test)]
pub(crate) use glass::sheet::sample as sample_sheet;
pub use glass::set_theme;
pub(crate) use glass::theme as skin;
pub use layout::BenchmarkLayer;
pub use mod_layer::CardPainter;
pub(crate) use mod_layer::{Controls, ModOverlay};
pub use jaxe_canvas::{ModCanvas, ModFrame};

pub use jaxe_core::hud::Corner;
use jaxe_core::hud::Level;
use jaxe_mod::overlay::Overlay;

use crate::vk::context::{VkBufferAlloc, VkContext};
use crate::vk::compose::Plane;
use crate::vk::compose::glass::{Glass, Pane};
use crate::vk::ffi::*;
use crate::vk::image::{NativeImage, NativeImageDesc};

/// The F10 menu as glass shows it on a screen of `output`, for a look at the real pages: its size and pixels.
#[doc(hidden)]
pub fn menu_look(panel: &jaxe_core::f10::Panel, output: (u32, u32)) -> ((u32, u32), Vec<[u8; 4]>) {
    let (size, _, pixels, _) = menu::paint_glass(panel, output);
    (size, pixels)
}

/// How often the numbers change: a digit that changes every frame cannot be read.
const REFRESH_NS: u64 = 250_000_000;

/// How the performance HUD looks: `display.perf_hud_alpha`, `display.perf_hud_background`,
/// `display.perf_hud_scale` and `display.perf_hud_corner`. The F10 menu changes it while the title runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// The whole HUD's opacity; `None` is 1.
    pub alpha: Option<f32>,
    /// The panel's background opacity, times `alpha`; its figures, lines and graph keep `alpha`.
    pub background: f32,
    pub scale: f32,
    pub corner: Corner,
}

impl Default for Look {
    fn default() -> Self {
        Look { alpha: None, background: 1.0, scale: 1.0, corner: Corner::TopLeft }
    }
}

impl Look {
    /// In range: opacities from 0 to 1, the scale from 0.5 to 2; a value that is not a number is the default.
    fn bounded(self) -> Self {
        let within = |value: f32, low: f32, high: f32, default: f32| {
            if value.is_finite() { value.clamp(low, high) } else { default }
        };
        Look {
            alpha: self.alpha.filter(|value| value.is_finite()).map(|value| value.clamp(0.0, 1.0)),
            background: within(self.background, 0.0, 1.0, 1.0),
            scale: within(self.scale, 0.5, 2.0, 1.0),
            corner: self.corner,
        }
    }
}

#[derive(Clone, Copy)]
struct Appearance {
    look: Look,
    upscaler: &'static str,
    /// `display.ray_tracing` as the run has it now, "On", "Minimal" or "Custom", and Custom's traced parts.
    ray_tracing: (&'static str, &'static str),
    /// The build's short revision.
    build: &'static str,
}

static APPEARANCE: Mutex<Appearance> = Mutex::new(Appearance {
    look: Look { alpha: None, background: 1.0, scale: 1.0, corner: Corner::TopLeft },
    upscaler: "-",
    ray_tracing: ("", ""),
    build: "",
});

fn appearance() -> Appearance {
    *APPEARANCE.lock().unwrap_or_else(|error| error.into_inner())
}

pub(crate) fn enabled(level: Level) -> bool {
    level != Level::Off && appearance().opacity() != 0
}

/// The look, the upscaler and the ray tracing choice the run starts with, and the build it is.
pub fn configure(look: Look, upscaler: &'static str, ray_tracing: (&'static str, &'static str), build: &'static str) {
    *APPEARANCE.lock().unwrap_or_else(|error| error.into_inner()) =
        Appearance { look: look.bounded(), upscaler, ray_tracing, build };
}

/// The ray tracing choice after a live switch, and Custom's traced parts.
pub fn set_ray_tracing(choice: (&'static str, &'static str)) {
    APPEARANCE.lock().unwrap_or_else(|error| error.into_inner()).ray_tracing = choice;
}

/// A new look, from the next panel the HUD paints on (a few times a second).
pub fn set_look(look: Look) {
    APPEARANCE.lock().unwrap_or_else(|error| error.into_inner()).look = look.bounded();
}

pub fn set_upscaler(preset: &'static str) {
    APPEARANCE.lock().unwrap_or_else(|error| error.into_inner()).upscaler = preset;
}

pub fn look() -> Look {
    appearance().look
}

/// The opacity the panel is drawn at.
pub fn drawn_alpha(alpha: Option<f32>) -> f32 {
    alpha.unwrap_or(1.0)
}

impl Appearance {
    fn opacity(self) -> u8 {
        (drawn_alpha(self.look.alpha) * 255.0).round() as u8
    }

    fn background(self) -> u8 {
        (self.look.background * 255.0).round() as u8
    }

    fn placement(self, canvas: &paint::Canvas, layout_scale: f32, output: (u32, u32)) -> [f32; 4] {
        self.place((canvas.width, canvas.height), layout_scale, output)
    }

    fn place(self, size: (usize, usize), layout_scale: f32, output: (u32, u32)) -> [f32; 4] {
        let (w, h) = (output.0 as f32, output.1 as f32);
        let (width, height) = (size.0 as f32, size.1 as f32);
        let margin = 24.0 * layout_scale;
        let scale = self.look.scale.min(w / (width + margin)).min(h / (height + margin));
        let offset = (margin * scale).floor();
        let width = (width * scale).floor().clamp(1.0, w - offset);
        let height = (height * scale).floor().clamp(1.0, h - offset);
        let left = if self.look.corner.right() { w - offset - width } else { offset };
        let top = if self.look.corner.bottom() { h - offset - height } else { offset };
        [left / w, top / h, (left + width) / w, (top + height) / h]
    }
}

/// Where a `size` panel's top-left texel sits on an `output` picture, `margin` in from `corner`; `None` when the
/// picture cannot hold the panel and its margin.
fn corner_offset(corner: Corner, margin: u32, size: VkExtent2D, output: (u32, u32)) -> Option<(u32, u32)> {
    let left = |room: u32, length: u32, far: bool| {
        let rest = room.checked_sub(length)?.checked_sub(margin)?;
        Some(if far { rest } else { margin })
    };
    Some((left(output.0, size.width, corner.right())?, left(output.1, size.height, corner.bottom())?))
}

#[derive(Clone, Copy)]
struct Request {
    level: Level,
    output: (u32, u32),
    pq: bool,
    glass: bool,
    shown: Option<u64>,
    made: Option<u64>,
}

impl Request {
    fn same_surface(self, other: Self) -> bool {
        self.level == other.level && self.output == other.output && self.pq == other.pq && self.glass == other.glass
    }
}

pub(crate) struct SampledPanel {
    pub(crate) pixels: Vec<[u8; 4]>,
    pub(crate) size: (u32, u32),
    pub(crate) placement: [f32; 4],
    /// The panel is painted for glass, which the composer draws behind it.
    pub(crate) glass: Option<Glass>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Encoding(VkFormat, Option<u32>);

impl Encoding {
    fn encoder(self) -> Option<impl Fn([u8; 3]) -> u32 + Copy> {
        encode::encoder(self.0, self.1.map(f32::from_bits))
    }
}

struct Template {
    size: (u32, u32),
    scale: f32,
    encoded: Vec<u32>,
    runs: Option<Vec<Run>>,
}

enum Content {
    Blend(Arc<SampledPanel>),
    Copy(Box<Template>),
}

struct Panel {
    request: Request,
    encoding: Option<Encoding>,
    built: u64,
    content: Content,
}

impl Panel {
    fn matches(&self, request: Request, encoding: Option<Encoding>) -> bool {
        self.request.same_surface(request) && self.encoding == encoding
    }
}

impl layout::Layout {
    fn render(self, request: Request, encoding: Option<Encoding>) -> Option<Content> {
        let size = (self.canvas.width as u32, self.canvas.height as u32);
        if let Some(key) = encoding {
            let mut encoded = vec![0; self.canvas.pixels.len()];
            encode_pixels(&mut encoded, &self.canvas.pixels, key.encoder()?);
            let runs = self.alpha.as_deref().map(|alpha| encode::drawn_runs(alpha, self.canvas.width));
            return Some(Content::Copy(Box::new(Template { size, scale: self.scale, encoded, runs })));
        }
        let options = appearance();
        Some(Content::Blend(Arc::new(SampledPanel {
            pixels: encode::plane_pixels(&self.canvas, options.opacity(), options.background(), self.alpha.as_deref()),
            placement: options.placement(&self.canvas, self.scale, request.output),
            size,
            glass: None,
        })))
    }
}

/// The panel painted for glass; `None` where the level has no panel to be glass.
fn glass_panel(request: Request, frames: &model::Frames, times: &model::Times, stats: &layout::Stats) -> Option<Content> {
    let options = appearance();
    let (picture, scale) = perf::glass(request.level, request.output.1, frames, times, stats, options.opacity(), options.background())?;
    Some(Content::Blend(Arc::new(SampledPanel {
        size: (picture.width as u32, picture.height as u32),
        placement: options.place((picture.width, picture.height), scale, request.output),
        pixels: picture.pixels,
        glass: Some(Glass { scale, cover: drawn_alpha(options.look.alpha) * options.look.background }),
    })))
}

/// The glass panel of `level` with made-up figures, for the composer's tests.
#[cfg(test)]
pub(crate) fn sample_glass(level: Level, output: (u32, u32)) -> SampledPanel {
    let mut frames = model::Frames::default();
    let mut now = 1u64;
    for i in 0..360u64 {
        frames.frame(now, None, None);
        now += 16_000_000 + i * 7919 % 1_500_000 + if i % 90 == 0 { 14_000_000 } else { 0 };
    }
    let times = frames.times();
    let request = Request { level, output, pq: false, glass: true, shown: None, made: None };
    match glass_panel(request, &frames, &times, &layout::tests::full_stats()) {
        Some(Content::Blend(panel)) => Arc::into_inner(panel).unwrap(),
        _ => panic!("{level:?} has no glass panel"),
    }
}

struct Worker {
    frames: mpsc::SyncSender<(u64, Request, Option<Encoding>)>,
    panel: Arc<arc_swap::ArcSwapOption<Panel>>,
}

impl Worker {
    fn spawn(ctx: &'static VkContext) -> Option<Self> {
        let (frames, input) = mpsc::sync_channel::<(u64, Request, Option<Encoding>)>(1024);
        let panel = Arc::new(arc_swap::ArcSwapOption::<Panel>::empty());
        let publish = Arc::clone(&panel);
        std::thread::Builder::new().name("performance-hud".into()).spawn(move || {
            let mut stats = stats::Sampler::default();
            let mut frames = model::Frames::default();
            while let Ok((now, request, encoding)) = input.recv() {
                if request.level == Level::Off {
                    publish.store(None);
                    stats = stats::Sampler::default();
                    frames = model::Frames::default();
                    continue;
                }
                frames.frame(now, request.shown, request.made);
                if publish.load().as_ref().is_some_and(|p| p.matches(request, encoding) && now.saturating_sub(p.built) < REFRESH_NS) {
                    continue;
                }
                let measurement = crate::frame::begin_hud_sample();
                let times = frames.times();
                let figures = stats.gather(ctx, request.output, request.pq, request.level);
                let glass = (request.glass && encoding.is_none())
                    .then(|| glass_panel(request, &frames, &times, &figures))
                    .flatten();
                let content = glass.or_else(|| {
                    let atlas = font::atlas_for_rows(request.output.1);
                    perf::lay_out(request.level, request.output.1, atlas, &frames, &times, &figures).render(request, encoding)
                });
                publish.store(content.map(|content| Arc::new(Panel { request, encoding, built: now, content })));
                crate::frame::finish_hud_sample(measurement);
            }
        }).inspect_err(|error| tracing::warn!(%error, "performance HUD sampler unavailable")).ok()?;
        Some(Self { frames, panel })
    }
}

struct BenchmarkPanel {
    output: (u32, u32),
    layer: BenchmarkLayer,
    canvas: paint::Canvas,
    /// For a layer with no panel behind it: the only parts of the canvas that are copied.
    regions: Option<Arc<[VkBufferImageCopy2]>>,
}

pub use jaxe_core::hud::TypingView;

#[derive(Default)]
pub struct Status {
    pub level: Level,
    pub capture_toggles: u8,
}

pub type OverlayDraw = Arc<dyn Fn(&Overlay) + Send + Sync>;

#[derive(Clone, Default)]
pub struct FrameInput {
    pub level: Level,
    pub overlay: Option<OverlayDraw>,
    pub controls: Option<OverlayDraw>,
    pub layer: BenchmarkLayer,
}

impl BenchmarkLayer {
    fn same_picture(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Curtain, Self::Curtain) => true,
            (Self::Typing(a), Self::Typing(b)) => a == b,
            _ => false,
        }
    }
}

pub(crate) struct Hud {
    worker: Option<Worker>,
    worker_refused: bool,
    worker_on: bool,
    perf: Layer<Weak<SampledPanel>>,
    benchmark_panel: Option<BenchmarkPanel>,
    benchmark_uploaded: Vec<Option<Encoding>>,
    staging_gen: Vec<Option<u64>>,
    regions: Option<Arc<[VkBufferImageCopy2]>>,
    built: Option<u64>,
    /// The benchmark layers' own staging, so their upload never rewrites or destroys the perf HUD's source.
    benchmark_staging: Vec<Option<VkBufferAlloc>>,
    /// The panel on the card for the frames AMD shows of one present. Its commands run on the queue after the
    /// present's, so the next present's copy into it waits for them with a barrier.
    shown: Option<VkBufferAlloc>,
}

/// The panel `Hud::record_held` left on the card, for `copy` onto each frame shown.
pub(crate) struct Held {
    pub buffer: VkBuffer,
    pub place: Place,
    pub size: VkExtent2D,
    /// Only these regions of the panel are copied, placed from the panel's top-left texel; `None` copies all of it.
    pub regions: Option<Arc<[VkBufferImageCopy2]>>,
}

/// Panels `Hud::record_held` left on the card, copied over each frame shown: the performance panel.
#[derive(Default)]
pub(crate) struct HeldPanels {
    pub perf_hud: Option<Held>,
}

impl HeldPanels {
    pub(crate) fn iter(&self) -> impl Iterator<Item = &Held> {
        self.perf_hud.iter()
    }
}

/// Performance panels follow a corner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    Corner { corner: Corner, margin: u32 },
}

impl Place {
    /// The panel's top-left texel on an `output` picture; `None` when the picture cannot hold the panel there.
    pub(crate) fn at(self, size: VkExtent2D, output: (u32, u32)) -> Option<(u32, u32)> {
        match self {
            Self::Corner { corner, margin } => corner_offset(corner, margin, size, output),
        }
    }
}

/// A stretch of one row of a panel, in its pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Run {
    pub x: u32,
    pub y: u32,
    pub width: u32,
}

/// What `Hud::paint` left in a staging buffer.
struct Painted {
    buffer: VkBuffer,
    place: Place,
    size: VkExtent2D,
    regions: Option<Arc<[VkBufferImageCopy2]>>,
}

/// Where the panel's corner sits from the picture's, in pixels.
fn panel_margin(layout_scale: f32) -> u32 {
    (24.0 * layout_scale).round() as u32
}

/// A panel has few colours, and an HDR10 encode costs six `powf`: each colour is encoded once and then looked up,
/// until another colour takes its place in the table.
fn encode_pixels(dst: &mut [u32], src: &[[u8; 3]], encode: impl Fn([u8; 3]) -> u32) {
    let mut known = [(u32::MAX, 0); 1024]; // no colour has the top byte set
    for (texel, &[r, g, b]) in dst.iter_mut().zip(src) {
        let colour = u32::from_le_bytes([r, g, b, 0]);
        let entry = &mut known[(colour.wrapping_mul(0x9e37_79b1) >> 22) as usize];
        if entry.0 != colour {
            *entry = (colour, encode([r, g, b]));
        }
        *texel = entry.1;
    }
}

/// What the present knows of the picture.
pub(crate) struct Picture {
    pub image: VkImage,
    pub extent: VkExtent2D,
    pub format: VkFormat,
    /// The image is HDR10 (ST 2084).
    pub pq: bool,
    /// The composer draws glass behind the panels on this picture.
    pub glass: bool,
    /// With frame generation, the running count of frames it has shown.
    pub shown: Option<u64>,
    /// With our frame generation, the running count of frames made, real and generated.
    pub made: Option<u64>,
}

impl Picture {
    fn output(&self) -> (u32, u32) {
        (self.extent.width, self.extent.height)
    }

    fn encoding(&self) -> Encoding {
        Encoding(self.format, self.pq.then(|| crate::vk::hdr_settings::settings().ui_white.to_bits()))
    }

    fn request(&self, level: Level) -> Request {
        Request { level, output: self.output(), pq: self.pq, glass: self.glass, shown: self.shown, made: self.made }
    }
}

impl Hud {
    pub(crate) fn new(frames_in_flight: usize) -> Hud {
        Hud {
            worker: None,
            worker_refused: false,
            worker_on: false,
            perf: Layer::new(frames_in_flight),
            benchmark_panel: None,
            benchmark_uploaded: vec![None; frames_in_flight],
            staging_gen: vec![None; frames_in_flight],
            regions: None,
            built: None,
            benchmark_staging: (0..frames_in_flight).map(|_| None).collect(),
            shown: None,
        }
    }

    fn sample(&mut self, ctx: &'static VkContext, now: u64, request: Request, encoding: Option<Encoding>) -> Option<Arc<Panel>> {
        let on = enabled(request.level);
        if !on && !self.worker_on {
            return None;
        }
        if self.worker.is_none() && !self.worker_refused {
            self.worker = Worker::spawn(ctx);
            self.worker_refused = self.worker.is_none();
        }
        let worker = self.worker.as_ref()?;
        let frame = if on { request } else { Request { level: Level::Off, ..request } };
        let missed = worker.frames.try_send((now, frame, encoding)).is_err();
        self.worker_on = on || missed;
        worker.panel.load_full().filter(|p| on && p.matches(request, encoding))
    }

    pub(crate) fn prepare(&mut self, pass: Pass, picture: &Picture, layer: &BenchmarkLayer, level: Level) {
        let ready = self.sample(pass.ctx, crate::frame::monotonic_ns(), picture.request(level), None);
        let panel = match (layer, ready.as_deref().map(|p| &p.content)) {
            (BenchmarkLayer::None, Some(Content::Blend(panel))) => Some(panel),
            _ => None,
        };
        self.staging_gen[pass.slot] = None;
        self.perf.panel(pass, panel);
    }

    pub(crate) fn plane(&self) -> Option<Plane<'_>> {
        self.perf.plain()
    }

    pub(crate) fn pane(&self) -> Option<Pane<'_>> {
        self.perf.pane()
    }

    /// One presented frame: records the performance HUD's copy into `cmd`, which the caller has left with the image
    /// ready to present. The slot's fence must have been waited for.
    pub(crate) fn record(&mut self, ctx: &'static VkContext, cmd: VkCommandBuffer, slot: usize, picture: &Picture, input: &FrameInput) {
        let output = (picture.extent.width, picture.extent.height);
        if let Some(painted) = self.paint(ctx, slot, picture, input)
            && let Some(at) = painted.place.at(painted.size, output)
        {
            copy(ctx, cmd, painted.buffer, picture.image, VK_IMAGE_LAYOUT_PRESENT_SRC_KHR, at, painted.size, output, painted.regions.as_deref());
        }
    }

    /// One presented frame whose shown frames AMD draws later on the same queue: records the performance HUD's copy
    /// into its device-local buffer in `cmd`, for `copy` onto each of them. The slot's fence must have been waited for.
    pub(crate) fn record_held(&mut self, ctx: &'static VkContext, cmd: VkCommandBuffer, slot: usize, picture: &Picture, input: &FrameInput) -> HeldPanels {
        let perf_hud = self
            .paint(ctx, slot, picture, input)
            .and_then(|p| Self::copy_to_held(ctx, cmd, &mut self.shown, p, "performance HUD"));
        HeldPanels { perf_hud }
    }

    fn copy_to_held(
        ctx: &'static VkContext,
        cmd: VkCommandBuffer,
        shown: &mut Option<VkBufferAlloc>,
        painted: Painted,
        label: &str,
    ) -> Option<Held> {
        let Painted { buffer: staging, place, size, regions } = painted;
        let bytes = u64::from(size.width) * u64::from(size.height) * 4;
        if shown.as_ref().is_none_or(|b| b.size < bytes) {
            if let Some(small) = shown.take() {
                // AMD's frames of earlier presents may still read it; a bigger panel is rare (a new level or size).
                let _ = ctx.graphics_queue().wait_idle(ctx);
                drop(small);
            }
            let made = ctx.create_buffer(
                bytes,
                VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
                VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT,
                false,
            );
            match made {
                Ok(buffer) => *shown = Some(buffer),
                Err(e) => {
                    tracing::warn!("{label}: no buffer for the frames shown: {e}");
                    return None;
                }
            }
        }
        let held = shown.as_ref()?.buffer;
        let barrier = |src_stage, src_access, dst_stage, dst_access| {
            let memory = VkMemoryBarrier2::between((src_stage, src_access), (dst_stage, dst_access));
            // SAFETY: a barrier in a command buffer being recorded.
            unsafe { ctx.barriers(cmd, &[memory], &[], &[]) };
        };
        // The frames AMD showed of the last present read `held` via vkCmdCopyBufferToImage on this queue.
        barrier(VK_PIPELINE_STAGE_2_COPY_BIT, VK_ACCESS_2_NONE, VK_PIPELINE_STAGE_2_COPY_BIT, VK_ACCESS_2_TRANSFER_WRITE_BIT);
        let region = VkBufferCopy { srcOffset: 0, dstOffset: 0, size: bytes };
        // SAFETY: both buffers hold `bytes`; outside a render pass.
        unsafe { (ctx.dev.cmd_copy_buffer)(cmd, staging, held, 1, &region) };
        barrier(VK_PIPELINE_STAGE_2_COPY_BIT, VK_ACCESS_2_TRANSFER_WRITE_BIT, VK_PIPELINE_STAGE_2_COPY_BIT, VK_ACCESS_2_TRANSFER_READ_BIT);
        Some(Held { buffer: held, place, size, regions })
    }

    /// Counts the frame and paints the performance panel (if enabled) into its staging buffer for `slot`.
    fn paint(&mut self, ctx: &'static VkContext, slot: usize, picture: &Picture, input: &FrameInput) -> Option<Painted> {
        let panel = self.sample(ctx, crate::frame::monotonic_ns(), picture.request(input.level), Some(picture.encoding()));
        panel.and_then(|p| self.paint_perf(ctx, slot, &p))
    }

    fn paint_perf(&mut self, ctx: &'static VkContext, slot: usize, ready: &Panel) -> Option<Painted> {
        let Content::Copy(panel) = &ready.content else { return None };
        let (width, height) = panel.size;
        if self.built != Some(ready.built) {
            self.built = Some(ready.built);
            self.regions = panel.runs.as_ref().map(|runs| run_regions(runs, width).into());
        }
        let place = Place::Corner { corner: appearance().look.corner, margin: panel_margin(panel.scale) };
        place.at(VkExtent2D { width, height }, ready.request.output)?; // the picture cannot hold this level

        let bytes = u64::from(width) * u64::from(height) * 4;
        let store = self.perf.staging(slot)?;
        let prev_mapped = store.as_ref().map(|b| b.mapped);
        let buffer = Self::buffer(ctx, store, bytes, "performance HUD")?;
        let buffer_recreated = prev_mapped != Some(buffer.mapped);
        if buffer_recreated || self.staging_gen[slot] != self.built {
            // SAFETY: the buffer is mapped, host coherent and at least `bytes` long, and the card is
            // done with it: its slot's fence was waited for.
            let texels = unsafe { std::slice::from_raw_parts_mut(buffer.mapped.cast::<u32>(), panel.encoded.len()) };
            texels.copy_from_slice(&panel.encoded);
            self.staging_gen[slot] = self.built;
        }
        Some(Painted { buffer: buffer.buffer, place, size: VkExtent2D { width, height }, regions: self.regions.clone() })
    }

    pub(crate) fn record_benchmark(
        &mut self,
        ctx: &'static VkContext,
        cmd: VkCommandBuffer,
        slot: usize,
        picture: &Picture,
        layer: BenchmarkLayer,
    ) -> bool {
        if matches!(layer, BenchmarkLayer::None) {
            return false;
        }
        let encoding = picture.encoding();
        let Some(encode) = encoding.encoder() else {
            return false;
        };
        let output = (picture.extent.width, picture.extent.height);
        if self
            .benchmark_panel
            .as_ref()
            .is_none_or(|panel| panel.output != output || !panel.layer.same_picture(&layer))
        {
            let mut regions = None;
            let canvas = match &layer {
                BenchmarkLayer::Curtain => layout::curtain(output),
                BenchmarkLayer::Typing(view) => {
                    let (canvas, alpha) = layout::typing_panel(output, *view);
                    let runs = encode::drawn_runs(&alpha, canvas.width);
                    regions = Some(block_regions(&runs, canvas.width as u32).into());
                    canvas
                }
                BenchmarkLayer::None => unreachable!(),
            };
            self.benchmark_panel = Some(BenchmarkPanel {
                output,
                layer,
                canvas,
                regions,
            });
            self.benchmark_uploaded.fill(None);
        }
        let panel = self.benchmark_panel.as_ref().unwrap();
        let canvas = &panel.canvas;
        let bytes = canvas.pixels.len() as u64 * 4;
        let store = self.benchmark_staging.get_mut(slot);
        let Some(store) = store else {
            return false;
        };
        let Some(buffer) = Self::buffer(ctx, store, bytes, "performance HUD") else {
            return false;
        };
        if self.benchmark_uploaded[slot] != Some(encoding) {
            upload(buffer, canvas, encode);
            self.benchmark_uploaded[slot] = Some(encoding);
        }
        let (width, height) = (canvas.width as u32, canvas.height as u32);
        let offset = if matches!(panel.layer, BenchmarkLayer::Typing(_)) {
            // Low in the middle, clear of the title's prompts in the corner.
            ((output.0 - width) / 2, (output.1 - height).saturating_sub(output.1 / 10))
        } else {
            ((output.0 - width) / 2, (output.1 - height) / 2)
        };
        copy(
            ctx,
            cmd,
            buffer.buffer,
            picture.image,
            VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,
            offset,
            VkExtent2D { width, height },
            output,
            panel.regions.as_deref(),
        );
        matches!(panel.layer, BenchmarkLayer::Curtain)
    }

    fn buffer<'a>(
        ctx: &'static VkContext,
        held: &'a mut Option<VkBufferAlloc>,
        bytes: u64,
        label: &str,
    ) -> Option<&'a VkBufferAlloc> {
        if held.as_ref().is_none_or(|b| b.size < bytes) {
            *held = None;
            let made = ctx.create_buffer(
                bytes,
                VK_BUFFER_USAGE_TRANSFER_SRC_BIT,
                VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
                false,
            );
            match made {
                Ok(buffer) => *held = Some(buffer),
                Err(e) => {
                    tracing::warn!("{label}: no staging buffer: {e}");
                    return None;
                }
            }
        }
        held.as_ref().filter(|b| !b.mapped.is_null())
    }

    /// The card must be idle.
    pub(crate) fn destroy(&mut self) {
        self.perf.destroy();
        self.benchmark_staging.clear();
        self.shown = None;
    }

    pub(crate) fn invalidate_upload(&mut self) {
        self.perf.invalidate();
    }
}

fn upload(buffer: &VkBufferAlloc, canvas: &paint::Canvas, encode: impl Fn([u8; 3]) -> u32) {
    // SAFETY: the mapped, coherent buffer holds the canvas and its slot fence has completed.
    let texels =
        unsafe { std::slice::from_raw_parts_mut(buffer.mapped.cast::<u32>(), canvas.pixels.len()) };
    let mut last = ([0; 3], encode([0; 3]));
    for (texel, &pixel) in texels.iter_mut().zip(&canvas.pixels) {
        if pixel != last.0 {
            last = (pixel, encode(pixel));
        }
        *texel = last.1;
    }
}

/// Copies the panel in `buffer` onto `image` at `offset`, leaving the image in `layout`: all of it, or only
/// `regions`, which carry their own place on the image.
#[allow(clippy::too_many_arguments)]
pub(crate) fn copy(
    ctx: &VkContext,
    cmd: VkCommandBuffer,
    buffer: VkBuffer,
    image: VkImage,
    layout: VkImageLayout,
    offset: (u32, u32),
    size: VkExtent2D,
    output: (u32, u32),
    regions: Option<&[VkBufferImageCopy2]>,
) {
    let Some(copies) = copies(offset, size, output, regions) else {
        return;
    };
    // With `run --profiling`: the cpu that recording the mini line's copy takes, a frame, and its region count.
    let _copying = regions.map(|regions| jaxe_probe::span!("hud: the mini line is copied onto a frame", regions.len()));
    let transition = |old, new, src_access, dst_access| {
        crate::vk::retile::cmd_transition_image(
            ctx,
            cmd,
            image,
            VK_IMAGE_ASPECT_COLOR_BIT,
            old,
            new,
            VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT,
            src_access,
            VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT,
            dst_access,
        );
    };
    transition(
        layout,
        VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
        VK_ACCESS_2_MEMORY_WRITE_BIT,
        VK_ACCESS_2_TRANSFER_WRITE_BIT,
    );
    record_copies(ctx, cmd, buffer, image, copies.regions());
    transition(
        VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
        layout,
        VK_ACCESS_2_TRANSFER_WRITE_BIT,
        VK_ACCESS_2_MEMORY_READ_BIT,
    );
}

/// Records in `cmd` the upload of a `width` by `height` picture of DXGI `format` from `pixels`, through `staging`, into `current`
/// when it has that size and else into a new image; the image is left to be sampled, in `GENERAL`. The staging is one frame
/// slot's own and that slot's fence has been waited for, so no earlier copy still reads it. Whoever replaces `current` keeps it
/// until the frames that sample it are done.
#[allow(clippy::too_many_arguments)]
pub(crate) fn upload_layer(
    ctx: &'static VkContext,
    cmd: VkCommandBuffer,
    staging: &mut Option<VkBufferAlloc>,
    current: Option<&Arc<NativeImage>>,
    format: u32,
    (width, height): (u32, u32),
    pixels: &[u8],
    label: &str,
) -> Option<Arc<NativeImage>> {
    let buffer = Hud::buffer(ctx, staging, pixels.len() as u64, label)?;
    // SAFETY: `Hud::buffer` gave a mapped buffer of at least `pixels.len()` bytes that nothing else reads.
    unsafe { std::ptr::copy_nonoverlapping(pixels.as_ptr(), buffer.mapped, pixels.len()) };
    let (image, previous) = match current {
        Some(image) if (image.desc.width, image.desc.height) == (width, height) => (Arc::clone(image), VK_IMAGE_LAYOUT_GENERAL),
        _ => {
            let made = NativeImage::create(ctx, NativeImageDesc::tex2d(format, width, height, 1))
                .inspect_err(|error| tracing::warn!(%error, "{label}: image unavailable"))
                .ok()?;
            (Arc::new(made), VK_IMAGE_LAYOUT_UNDEFINED)
        }
    };
    let to = |old, new, src_stage, src_access, dst_stage, dst_access| {
        crate::vk::retile::cmd_transition_image(ctx, cmd, image.image, VK_IMAGE_ASPECT_COLOR_BIT,
            old, new, src_stage, src_access, dst_stage, dst_access);
    };
    to(previous, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
        VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT, VK_ACCESS_2_SHADER_SAMPLED_READ_BIT,
        VK_PIPELINE_STAGE_2_ALL_TRANSFER_BIT, VK_ACCESS_2_TRANSFER_WRITE_BIT);
    record_copy(ctx, cmd, buffer.buffer, image.image, (0, 0), VkExtent2D { width, height });
    to(VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, VK_IMAGE_LAYOUT_GENERAL,
        VK_PIPELINE_STAGE_2_ALL_TRANSFER_BIT, VK_ACCESS_2_TRANSFER_WRITE_BIT,
        VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT, VK_ACCESS_2_SHADER_SAMPLED_READ_BIT);
    Some(image)
}

fn record_copy(
    ctx: &VkContext,
    cmd: VkCommandBuffer,
    buffer: VkBuffer,
    image: VkImage,
    offset: (u32, u32),
    size: VkExtent2D,
) {
    record_copies(ctx, cmd, buffer, image, &[region(0, 0, offset, size)]);
}

/// A panel of `size` at `offset` lies inside an `output` picture.
fn fits(offset: (u32, u32), size: VkExtent2D, output: (u32, u32)) -> bool {
    u64::from(offset.0) + u64::from(size.width) <= u64::from(output.0)
        && u64::from(offset.1) + u64::from(size.height) <= u64::from(output.1)
}

/// What a copy of a panel records.
enum Copies {
    Whole(VkBufferImageCopy2),
    Only(Vec<VkBufferImageCopy2>),
}

impl Copies {
    fn regions(&self) -> &[VkBufferImageCopy2] {
        match self {
            Copies::Whole(region) => std::slice::from_ref(region),
            Copies::Only(regions) => regions,
        }
    }
}

/// The copy of a `size` panel at `offset` onto an `output` picture: all of it, or only `regions` (placed from
/// the panel's top-left texel), moved to `offset`; `None` when the picture cannot hold the panel or no region is
/// drawn.
fn copies(
    offset: (u32, u32),
    size: VkExtent2D,
    output: (u32, u32),
    regions: Option<&[VkBufferImageCopy2]>,
) -> Option<Copies> {
    if !fits(offset, size, output) {
        return None;
    }
    match regions {
        None => Some(Copies::Whole(region(0, 0, offset, size))),
        Some([]) => None,
        Some(regions) => Some(Copies::Only(
            regions
                .iter()
                .map(|region| {
                    let mut moved = *region;
                    moved.imageOffset.x += offset.0 as i32;
                    moved.imageOffset.y += offset.1 as i32;
                    moved
                })
                .collect(),
        )),
    }
}

/// A copy of `size` texels from `buffer_offset` in a buffer `row_length` texels wide (0: as wide as `size`)
/// to `offset` in the image.
fn region(buffer_offset: u64, row_length: u32, offset: (u32, u32), size: VkExtent2D) -> VkBufferImageCopy2 {
    VkBufferImageCopy2 {
        sType: VK_STRUCTURE_TYPE_BUFFER_IMAGE_COPY_2,
        pNext: None,
        bufferOffset: buffer_offset,
        bufferRowLength: row_length,
        bufferImageHeight: 0,
        imageSubresource: VkImageSubresourceLayers::single(VK_IMAGE_ASPECT_COLOR_BIT, 0, 0),
        imageOffset: VkOffset3D {
            x: offset.0 as i32,
            y: offset.1 as i32,
            z: 0,
        },
        imageExtent: VkExtent3D {
            width: size.width,
            height: size.height,
            depth: 1,
        },
    }
}

/// One copy region a run: its texels in a panel `width` texels wide, to the same place from the panel's
/// top-left texel (`copies` moves them to where the panel goes).
fn run_regions(runs: &[Run], width: u32) -> Vec<VkBufferImageCopy2> {
    runs.iter()
        .map(|run| {
            let texel = u64::from(run.y) * u64::from(width) + u64::from(run.x);
            region(texel * 4, width, (run.x, run.y), VkExtent2D { width: run.width, height: 1 })
        })
        .collect()
}

/// `run_regions` with fewer copies: a run that the row above also has, from the same column and as wide,
/// is one block with it. `runs` come a row at a time, top to bottom.
fn block_regions(runs: &[Run], width: u32) -> Vec<VkBufferImageCopy2> {
    // (x, y, width, height) of each block; `open` are the ones the last row reached.
    let mut blocks: Vec<(u32, u32, u32, u32)> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    let mut at = 0;
    while at < runs.len() {
        let y = runs[at].y;
        let mut reached = Vec::new();
        while at < runs.len() && runs[at].y == y {
            let run = &runs[at];
            let above = open.iter().copied().find(|&block| {
                let (x, top, w, h) = blocks[block];
                x == run.x && w == run.width && top + h == y
            });
            reached.push(match above {
                Some(block) => {
                    blocks[block].3 += 1;
                    block
                }
                None => {
                    blocks.push((run.x, y, run.width, 1));
                    blocks.len() - 1
                }
            });
            at += 1;
        }
        open = reached;
    }
    blocks
        .into_iter()
        .map(|(x, y, w, h)| {
            let texel = u64::from(y) * u64::from(width) + u64::from(x);
            region(texel * 4, width, (x, y), VkExtent2D { width: w, height: h })
        })
        .collect()
}

fn record_copies(ctx: &VkContext, cmd: VkCommandBuffer, buffer: VkBuffer, image: VkImage, regions: &[VkBufferImageCopy2]) {
    // SAFETY: outside a render pass, the buffer holds the regions and the regions are inside the image.
    unsafe { ctx.buffer_to_image(cmd, buffer, (image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL), &regions) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_that_share_a_table_entry_keep_their_own_texels() {
        let colours: Vec<[u8; 3]> = (0..4096u32).map(|c| [c as u8, (c >> 8) as u8, 0]).collect();
        let shown: Vec<[u8; 3]> = colours.iter().chain(&colours).copied().collect();
        let encode = |[r, g, b]: [u8; 3]| u32::from_be_bytes([255, r, g, b]);
        let mut texels = vec![0; shown.len()];
        encode_pixels(&mut texels, &shown, encode);
        for (texel, colour) in texels.into_iter().zip(shown) {
            assert_eq!(texel, encode(colour), "{colour:?}");
        }
    }

    #[test]
    fn runs_one_under_the_other_are_copied_as_one_block() {
        let run = |x, y, width| Run { x, y, width };
        // Two rows of the same run, a second run beside the lower one, then the same run after a gap.
        let blocks = block_regions(&[run(2, 0, 3), run(2, 1, 3), run(7, 1, 1), run(2, 3, 3)], 10);
        let seen: Vec<_> = blocks
            .iter()
            .map(|b| (b.imageOffset.x, b.imageOffset.y, b.imageExtent.width, b.imageExtent.height, b.bufferOffset, b.bufferRowLength))
            .collect();
        assert_eq!(seen, [(2, 0, 3, 2, 8, 10), (7, 1, 1, 1, 68, 10), (2, 3, 3, 1, 128, 10)]);

        let view = TypingView { word: "GLUTES", typed: 2, lowering: false, waiting: false };
        let (canvas, alpha) = layout::typing_panel((2560, 1440), view);
        let runs = encode::drawn_runs(&alpha, canvas.width);
        let blocks = block_regions(&runs, canvas.width as u32);
        let texels = |regions: &[VkBufferImageCopy2]| regions.iter().map(|r| r.imageExtent.width * r.imageExtent.height).sum::<u32>();
        assert_eq!(texels(&blocks), texels(&run_regions(&runs, canvas.width as u32)), "the blocks hold what the runs do");
        assert!(blocks.len() < runs.len());
    }

    fn appearance(alpha: Option<f32>, scale: f32, corner: Corner) -> Appearance {
        Appearance { look: Look { alpha, background: 1.0, scale, corner }.bounded(), upscaler: "-", ray_tracing: ("", ""), build: "" }
    }

    #[test]
    fn alpha_premultiplies_the_panel_and_scale_changes_its_footprint() {
        let atlas = font::atlas_for_rows(1080);
        let canvas = paint::Canvas::new(100, 200, paint::Colour(200, 80, 40, 255), atlas);
        let appearance = appearance(Some(0.5), 1.5, Corner::TopLeft);
        let pixels = encode::plane_pixels(&canvas, appearance.opacity(), appearance.background(), None);
        assert_eq!(pixels[0], [100, 40, 20, 128]);
        let [left, top, right, bottom] = appearance.placement(&canvas, 1.0, (800, 600));
        assert_eq!(((right - left) * 800.0).round(), 150.0);
        assert_eq!(((bottom - top) * 600.0).round(), 300.0);
        let [_, _, right, bottom] = appearance.placement(&canvas, 1.0, (130, 170));
        assert!(right <= 1.0 && bottom <= 1.0);
    }

    #[test]
    fn the_panel_sits_its_margin_in_from_the_corner_it_is_set_to() {
        // Arrange: a 100 x 50 panel at scale 1 (margin 24) on an 800 x 600 picture, and on one only just big enough.
        let atlas = font::atlas_for_rows(1080);
        let canvas = paint::Canvas::new(100, 50, paint::Colour(0, 0, 0, 255), atlas);
        let cases = [
            ("top left", Corner::TopLeft, (800, 600), [24.0, 24.0, 124.0, 74.0]),
            ("top right", Corner::TopRight, (800, 600), [676.0, 24.0, 776.0, 74.0]),
            ("bottom left", Corner::BottomLeft, (800, 600), [24.0, 526.0, 124.0, 576.0]),
            ("bottom right", Corner::BottomRight, (800, 600), [676.0, 526.0, 776.0, 576.0]),
            ("bottom right, a picture that holds the panel and one margin", Corner::BottomRight, (124, 74), [0.0, 0.0, 100.0, 50.0]),
        ];
        for (name, corner, output, want) in cases {
            // Act
            let placed = appearance(None, 1.0, corner).placement(&canvas, 1.0, output);
            // Assert: in pixels of the picture.
            let (w, h) = (output.0 as f32, output.1 as f32);
            let got = [placed[0] * w, placed[1] * h, placed[2] * w, placed[3] * h].map(f32::round);
            assert_eq!(got, want, "case {name}");
        }
    }

    #[test]
    fn a_copied_panel_lands_its_margin_in_from_its_corner_or_not_at_all() {
        let size = VkExtent2D { width: 6, height: 3 };
        let cases = [
            ("top left", Corner::TopLeft, (20, 10), Some((2, 2))),
            ("top right", Corner::TopRight, (20, 10), Some((12, 2))),
            ("bottom left", Corner::BottomLeft, (20, 10), Some((2, 5))),
            ("bottom right", Corner::BottomRight, (20, 10), Some((12, 5))),
            ("bottom right, panel and one margin fill the picture", Corner::BottomRight, (8, 5), Some((0, 0))),
            ("a picture narrower than the panel and its margin", Corner::TopRight, (7, 10), None),
            ("a picture shorter than the panel and its margin", Corner::BottomLeft, (20, 4), None),
        ];
        for (name, corner, output, want) in cases {
            assert_eq!(Place::Corner { corner, margin: 2 }.at(size, output), want, "case {name}");
        }
    }

    #[test]
    fn a_look_out_of_range_is_brought_into_it() {
        let look = |alpha, background, scale| Look { alpha, background, scale, corner: Corner::TopLeft }.bounded();
        let cases = [
            ("in range stays", look(Some(0.4), 0.3, 1.5), (Some(0.4), 0.3, 1.5)),
            ("above the top", look(Some(3.0), 2.0, 9.0), (Some(1.0), 1.0, 2.0)),
            ("below the bottom", look(Some(-1.0), -1.0, 0.1), (Some(0.0), 0.0, 0.5)),
            ("not a number is the default", look(Some(f32::NAN), f32::NAN, f32::INFINITY), (None, 1.0, 1.0)),
        ];
        for (name, got, want) in cases {
            assert_eq!((got.alpha, got.background, got.scale), want, "case {name}");
        }
    }

    #[test]
    fn a_panel_is_copied_only_where_the_picture_holds_it_and_each_texel_lands_under_its_place() {
        // Arrange: a 6 x 3 panel at a margin of 2 that draws the last two columns of its first row and all of
        // its last row.
        let (size, margin) = (VkExtent2D { width: 6, height: 3 }, 2);
        #[rustfmt::skip]
        let alpha = [
            0, 0, 0, 0, 255, 255,
            0, 0, 0, 0, 0, 0,
            255, 255, 255, 255, 255, 255,
        ];
        let runs = encode::drawn_runs(&alpha, 6);
        let drawn = run_regions(&runs, size.width);
        let staging = u64::from(size.width) * u64::from(size.height) * 4;
        let drawn = Some(drawn.as_slice());
        let cases = [
            ("panel and margin fill the picture exactly", (8, 5), drawn, Some(2)),
            ("one pixel too narrow", (7, 5), drawn, None),
            ("one pixel too short", (8, 4), drawn, None),
            ("a whole panel on an odd-sized picture", (9, 7), None, Some(1)),
            ("a whole panel that does not fit", (7, 7), None, None),
            ("no region drawn", (8, 5), Some(&[][..]), None),
        ];
        for (name, output, regions, want) in cases {
            // Act
            let got = copies((margin, margin), size, output, regions);
            // Assert: what is recorded, and that every region reads inside the staging buffer and writes inside
            // the picture, at its panel texel's place under the margin.
            assert_eq!(got.as_ref().map(|copies| copies.regions().len()), want, "case {name}");
            for region in got.as_ref().map_or(&[][..], Copies::regions) {
                let row = if region.bufferRowLength == 0 { region.imageExtent.width } else { region.bufferRowLength };
                let (w, h) = (region.imageExtent.width, region.imageExtent.height);
                let last = region.bufferOffset + (u64::from(h - 1) * u64::from(row) + u64::from(w)) * 4;
                assert!(last <= staging, "case {name}: reads to {last} of {staging} staged bytes");
                let (x, y) = (region.imageOffset.x as u32, region.imageOffset.y as u32);
                assert!(x + w <= output.0 && y + h <= output.1, "case {name}: writes past {output:?}");
                let texel = (region.bufferOffset / 4) as u32;
                assert_eq!((texel % size.width + margin, texel / size.width + margin), (x, y), "case {name}");
            }
        }
    }
}
