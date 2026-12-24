//! Frosted glass behind the F10 menu and the performance panel: the finished picture under the panel, blurred,
//! with the panel laid over it. It reads the target, so it is recorded after the picture's own rendering, for each
//! frame that is shown.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use super::layers::{DISCARD, DRAWN, SAMPLED};
use super::*;

/// The panel's corner radius and the blur's sigma, at a panel scale of 1.
pub(crate) const RADIUS: f32 = 14.0;
const SIGMA: f32 = 18.0;
const SATURATION: f32 = 1.4;
/// White behind a panel shows as a grey this bright, and nothing much brighter to the eye, so that the panel's text
/// stands out from any picture.
pub(crate) const BRIGHTEST: f32 = 0.4;

/// What a glass panel's picture asks of the blur behind it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Glass {
    /// The panel's picture is drawn at this many of its pixels to a HUD unit.
    pub scale: f32,
    /// How much of the sharp picture the blur covers.
    pub cover: f32,
}

#[derive(Clone, Copy)]
pub(crate) struct Pane<'a> {
    pub hud: PerfHud<'a>,
    pub glass: Glass,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Off,
    On,
    WithGeneration,
}

fn choice() -> Choice {
    static CHOICE: OnceLock<Choice> = OnceLock::new();
    *CHOICE.get_or_init(|| read_choice(std::env::var("JAXE_OVERLAY_GLASS").ok().as_deref()))
}

/// `JAXE_OVERLAY_GLASS`: `0` keeps the solid panels, `fg` also uses glass while frames are generated.
fn read_choice(value: Option<&str>) -> Choice {
    match value.map(str::trim) {
        Some("0" | "off" | "false") => Choice::Off,
        Some("fg") => Choice::WithGeneration,
        _ => Choice::On,
    }
}

static FAILED: AtomicBool = AtomicBool::new(false);

fn give_up(why: &dyn std::fmt::Display) {
    if !FAILED.swap(true, Ordering::Relaxed) {
        tracing::warn!(%why, "the panels' glass could not be made: they stay solid");
    }
}

pub(crate) fn wanted() -> bool {
    choice() != Choice::Off && !FAILED.load(Ordering::Relaxed)
}

/// Why glass that is wanted is not drawn on a swapchain; `None` where it is. `elsewhere`: a frame generation finishes the
/// frames off the graphics queue. `readable`: the images were made to be read back.
pub(crate) fn kept_off(elsewhere: bool, output: Output, format: VkFormat, readable: bool) -> Option<&'static str> {
    if elsewhere {
        Some("this frame generation finishes its frames elsewhere")
    } else if output != Output::Sdr {
        Some("HDR is on")
    } else if !matches!(format, VK_FORMAT_B8G8R8A8_UNORM | VK_FORMAT_R8G8B8A8_UNORM) {
        Some("the screen takes no 8-bit colours")
    } else if !readable {
        Some("the screen's images cannot be read back")
    } else {
        None
    }
}

/// Says in the log, once for each change, whether the panels are glass, and what keeps them solid.
pub(crate) fn note(solid: Option<&'static str>) {
    static SAID: Mutex<Option<Option<&'static str>>> = Mutex::new(None);
    let Ok(mut said) = SAID.lock() else { return };
    if *said != Some(solid) {
        *said = Some(solid);
        match solid {
            None => tracing::info!("in-game panels: glass"),
            Some(why) => tracing::info!(why, "in-game panels: solid"),
        }
    }
}

/// Glass was asked for on frames drawn by frame generation too.
pub(crate) fn with_generation() -> bool {
    choice() == Choice::WithGeneration
}

#[derive(Default)]
pub(super) struct Images {
    behind: Mutex<Grids>,
    small: [Mutex<Grids>; 2],
}

pub(super) struct Pipelines {
    down: VkPipeline,
    blur: VkPipeline,
    lay: VkPipeline,
}

impl Pipelines {
    pub(super) fn all(&self) -> [VkPipeline; 3] {
        [self.down, self.blur, self.lay]
    }
}

/// One panel's place on the picture and the size of its blur.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Spot {
    x: u32,
    y: u32,
    size: VkExtent2D,
    small: VkExtent2D,
    factor: u32,
    scale: f32,
}

fn spot(area: [f32; 4], panel_width: u32, scale: f32, extent: VkExtent2D) -> Option<Spot> {
    // Rounded as `draw_overlay` places the panel's own picture.
    let axis = |from: f32, to: f32, length: u32| {
        let start = (from * length as f32).round().max(0.0) as u32;
        let size = ((to - from) * length as f32).round().max(0.0) as u32;
        (start, size.min(length.saturating_sub(start)))
    };
    let (x, width) = axis(area[0], area[2], extent.width);
    let (y, height) = axis(area[1], area[3], extent.height);
    let scale = scale * width as f32 / panel_width.max(1) as f32;
    if width == 0 || height == 0 || scale <= 0.0 {
        return None;
    }
    let factor = 2 * ((2.0 * scale).round() as u32).clamp(1, 8);
    Some(Spot {
        x,
        y,
        size: VkExtent2D { width, height },
        small: VkExtent2D { width: width.div_ceil(factor), height: height.div_ceil(factor) },
        factor,
        scale,
    })
}

struct Blur {
    behind: (VkImage, VkImageView),
    small: [(VkImage, VkImageView); 2],
}

/// This present's glass panels, bottom to top, with the images their blur is made in.
pub(crate) struct Panes<'a> {
    panes: smallvec::SmallVec<[(Pane<'a>, Option<Spot>); 2]>,
    blur: Option<Blur>,
}

impl Composer {
    /// Whether this composer can draw glass; makes its pipelines the first time.
    pub(crate) fn glass_ready(&self) -> bool {
        kept_off(false, self.output, self.format, true).is_none() && self.glass_pipelines().is_some()
    }

    fn glass_pipelines(&self) -> Option<&Pipelines> {
        self.glass
            .get_or_init(|| {
                let make = || {
                    let vertex = self.ctx.shader(&builtin!("quad"))?;
                    let mut made = Pipelines { down: VK_NULL_HANDLE, blur: VK_NULL_HANDLE, lay: VK_NULL_HANDLE };
                    let result = (|| {
                        made.down = self.pipeline(vertex.raw, &builtin!("glass_down"), [], false, self.format)?;
                        made.blur = self.pipeline(vertex.raw, &builtin!("glass_blur"), [], false, self.format)?;
                        made.lay = self.pipeline(vertex.raw, &builtin!("glass"), [], true, self.format)?;
                        Ok::<_, VkError>(())
                    })();
                    if result.is_err() {
                        self.destroy_pipelines(made.all());
                    }
                    result.map(|()| made)
                };
                make().inspect_err(|why| give_up(why)).ok()
            })
            .as_ref()
    }

    /// Finds room for the blur of all `panes`. To be called before any of them is recorded: a bigger image replaces a
    /// smaller one here.
    pub(crate) fn prepare_panes<'a>(&self, extent: VkExtent2D, panes: impl IntoIterator<Item = Pane<'a>>) -> Option<Panes<'a>> {
        let panes: smallvec::SmallVec<[_; 2]> = panes
            .into_iter()
            .map(|pane| {
                let area = pane.hud.plane.placement.expect("HUD placement");
                (pane, spot(area, pane.hud.plane.image.desc.width, pane.glass.scale, extent))
            })
            .collect();
        if panes.is_empty() {
            return None;
        }
        let largest = |size: fn(&Spot) -> VkExtent2D| {
            let sizes = panes.iter().filter_map(|(_, spot)| spot.as_ref()).map(size);
            sizes.reduce(|a, b| VkExtent2D { width: a.width.max(b.width), height: a.height.max(b.height) })
        };
        let blur = largest(|s| s.size).zip(largest(|s| s.small)).and_then(|(size, small)| {
            self.glass_pipelines()?;
            let image = |grids: &Mutex<Grids>, size| self.intermediate(grids, size, self.format).map(|(image, view, _)| (image, view));
            let images = &self.glass_images;
            let made = (|| {
                Some(Blur {
                    behind: image(&images.behind, size)?,
                    small: [image(&images.small[0], small)?, image(&images.small[1], small)?],
                })
            })();
            if made.is_none() {
                give_up(&"no memory for the blur's images");
            }
            made
        });
        Some(Panes { panes, blur })
    }

    /// Draws the panels onto `target`, a finished picture in `layout`, which it is left in. `timed`: this is the frame
    /// the panel's own time is measured on.
    pub(crate) fn record_panes(
        &self,
        cmd: VkCommandBuffer,
        target: (VkImage, VkImageView, VkImageLayout),
        extent: VkExtent2D,
        panes: &Panes<'_>,
        timed: bool,
    ) -> Option<u64> {
        let (image, view, layout) = target;
        let mut elapsed = None;
        for (pane, spot) in &panes.panes {
            let cpu = std::time::Instant::now();
            let query = pane.hud.query.filter(|_| timed);
            let stamp = |index| {
                if let Some(pool) = query {
                    unsafe { (self.ctx.dev.cmd_write_timestamp2)(cmd, VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT, pool, index) };
                }
            };
            stamp(2);
            let shown = (layout, VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT, VK_ACCESS_2_MEMORY_READ_BIT | VK_ACCESS_2_MEMORY_WRITE_BIT);
            let glass = spot.as_ref().filter(|_| pane.glass.cover > 0.0).zip(panes.blur.as_ref()).zip(self.glass_pipelines());
            if let Some(((spot, blur), pipelines)) = glass {
                self.record_blur(cmd, (image, shown), spot, blur, pipelines);
                self.begin(cmd, view, extent, VK_ATTACHMENT_LOAD_OP_LOAD);
                let key = [RADIUS * spot.scale, SATURATION, pane.glass.cover, BRIGHTEST];
                self.pass(cmd, pipelines.lay, blur.small[0].1, (spot.x, spot.y), spot.size, spot.size, spot.factor, key);
            } else {
                self.barrier(cmd, None, &[transition(image, shown, DRAWN)]);
                self.begin(cmd, view, extent, VK_ATTACHMENT_LOAD_OP_LOAD);
            }
            self.draw_overlay(cmd, 0, extent, PerfHud { query: None, ..pane.hud });
            self.finish_frame(cmd, image, layout);
            stamp(3);
            if query.is_some() {
                elapsed = Some(cpu.elapsed().as_nanos() as u64);
            }
        }
        elapsed
    }

    /// Leaves the blurred picture behind `spot` in the first small image, and the target ready to be drawn on.
    fn record_blur(
        &self,
        cmd: VkCommandBuffer,
        (target, shown): (VkImage, (VkImageLayout, VkFlags64, VkFlags64)),
        spot: &Spot,
        blur: &Blur,
        pipelines: &Pipelines,
    ) {
        let read = (VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, VK_PIPELINE_STAGE_2_COPY_BIT, VK_ACCESS_2_TRANSFER_READ_BIT);
        let written = (VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, VK_PIPELINE_STAGE_2_COPY_BIT, VK_ACCESS_2_TRANSFER_WRITE_BIT);
        let [(first, first_view), (second, second_view)] = blur.small;
        self.barrier(cmd, None, &[transition(target, shown, read), transition(blur.behind.0, DISCARD, written)]);
        let whole = VkImageSubresourceLayers::single(VK_IMAGE_ASPECT_COLOR_BIT, 0, 0);
        let mut region = VkImageCopy2::whole(whole, whole, [spot.size.width, spot.size.height, 1]);
        region.srcOffset = VkOffset3D { x: spot.x as i32, y: spot.y as i32, z: 0 };
        unsafe { self.ctx.copy_image(cmd, (target, read.0), (blur.behind.0, written.0), &[region]) };
        self.barrier(cmd, None, &[
            transition(target, read, DRAWN),
            transition(blur.behind.0, written, SAMPLED),
            transition(first, DISCARD, DRAWN),
        ]);
        let sigma = SIGMA * spot.scale / spot.factor as f32;
        let small = |view, pipeline, source, size, key| {
            self.begin(cmd, view, spot.small, VK_ATTACHMENT_LOAD_OP_DONT_CARE);
            self.pass(cmd, pipeline, source, (0, 0), spot.small, size, spot.factor, key);
            unsafe { (self.ctx.dev.cmd_end_rendering)(cmd) };
        };
        small(first_view, pipelines.down, blur.behind.1, spot.size, [0.0; 4]);
        self.barrier(cmd, None, &[transition(first, DRAWN, SAMPLED), transition(second, DISCARD, DRAWN)]);
        small(second_view, pipelines.blur, first_view, spot.small, [1.0, 0.0, sigma, 0.0]);
        self.barrier(cmd, None, &[transition(second, DRAWN, SAMPLED), transition(first, DISCARD, DRAWN)]);
        small(first_view, pipelines.blur, second_view, spot.small, [0.0, 1.0, sigma, 0.0]);
        self.barrier(cmd, None, &[transition(first, DRAWN, SAMPLED)]);
    }

    #[allow(clippy::too_many_arguments)]
    fn pass(
        &self,
        cmd: VkCommandBuffer,
        pipeline: VkPipeline,
        source: VkImageView,
        at: (u32, u32),
        onto: VkExtent2D,
        size: VkExtent2D,
        factor: u32,
        key: [f32; 4],
    ) {
        let placed = Placed {
            viewport: VkViewport {
                x: at.0 as f32,
                y: at.1 as f32,
                width: onto.width as f32,
                height: onto.height as f32,
                minDepth: 0.0,
                maxDepth: 1.0,
            },
            uv: [0.0, 0.0, 1.0, 1.0],
            footprint: [factor as f32; 2],
        };
        self.draw(cmd, pipeline, source, SAMPLED.0, (size.width, size.height), &placed, Some(key), 1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_reads_off_on_and_with_frame_generation() {
        assert_eq!(read_choice(None), Choice::On);
        assert_eq!(read_choice(Some("1")), Choice::On);
        assert_eq!(read_choice(Some("0")), Choice::Off);
        assert_eq!(read_choice(Some("off")), Choice::Off);
        assert_eq!(read_choice(Some("fg")), Choice::WithGeneration);
    }

    #[test]
    fn what_keeps_the_panels_solid_is_named_as_it_is() {
        let (eight, ten) = (VK_FORMAT_B8G8R8A8_UNORM, VK_FORMAT_A2B10G10R10_UNORM_PACK32);
        // Images that glass is not drawn on are not made to be read back, whatever keeps it off.
        let cases = [
            ("glass", (false, Output::Sdr, eight, true), None),
            ("AMD's frame generation", (true, Output::Sdr, eight, false), Some("this frame generation finishes its frames elsewhere")),
            ("NVIDIA's off the graphics queue", (true, Output::Sdr, eight, true), Some("this frame generation finishes its frames elsewhere")),
            ("HDR", (false, Output::Hdr10, ten, false), Some("HDR is on")),
            ("SDR in ten bits", (false, Output::Sdr, ten, false), Some("the screen takes no 8-bit colours")),
            ("no copies from the screen", (false, Output::Sdr, eight, false), Some("the screen's images cannot be read back")),
        ];
        for (case, (elsewhere, output, format, readable), want) in cases {
            assert_eq!(kept_off(elsewhere, output, format, readable), want, "{case}");
        }
    }

    #[test]
    fn the_blur_keeps_its_cost_as_the_panel_grows_and_stays_on_the_picture() {
        let screen = VkExtent2D { width: 3840, height: 2160 };
        let one = spot([0.1, 0.1, 0.2, 0.2], 384, 1.0, screen).unwrap();
        let two = spot([0.1, 0.1, 0.3, 0.3], 384, 1.0, screen).unwrap();
        assert_eq!((one.factor, two.factor), (4, 8));
        assert_eq!(one.small, two.small);
        let edge = spot([0.9, 0.9, 1.1, 1.1], 768, 1.0, screen).unwrap();
        assert_eq!((edge.x + edge.size.width, edge.y + edge.size.height), (3840, 2160));
        assert!(spot([0.5, 0.5, 0.5, 0.5], 100, 1.0, screen).is_none());
    }
}
