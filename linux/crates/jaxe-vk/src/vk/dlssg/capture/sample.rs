//! One live batch, recorded before and after UI composition. Replay has no UI planes.
use super::super::image_barrier;
use super::*;

pub(super) struct Sample {
    buffer: VkBufferAlloc,
    count: usize,
    header: FileHeader,
    title_frame: u64,
    surface: VkFormat,
    split: bool,
    made: Option<usize>,
}

impl Sample {
    pub(super) fn new(
        ctx: &'static VkContext,
        header: FileHeader,
        title_frame: u64,
        count: usize,
        split: bool,
    ) -> Option<Self> {
        if !supported(header.color_format) {
            tracing::warn!(format = header.color_format, "Skipping unsupported frame sample input");
            return None;
        }
        // Generated images before composition, then final images including the real one.
        let bytes = header.color_bytes() * (2 * count + 1);
        let buffer = readback_buffer(ctx, bytes as u64)
            .inspect_err(|why| tracing::warn!(%why, "Frame generation: cannot capture composition"))
            .ok()?;
        Some(Self {
            buffer,
            count,
            header,
            title_frame,
            surface: VK_FORMAT_UNDEFINED,
            split,
            made: None,
        })
    }

    pub(super) fn intermediate(
        &self,
        ctx: &VkContext,
        cmd: VkCommandBuffer,
        k: usize,
        image: VkImage,
    ) {
        self.copy(ctx, cmd, k, image, VK_IMAGE_LAYOUT_GENERAL);
    }

    fn copy(
        &self,
        ctx: &VkContext,
        cmd: VkCommandBuffer,
        index: usize,
        image: VkImage,
        layout: VkImageLayout,
    ) {
        let size = [self.header.width, self.header.height];
        let region = buffer_region(index * self.header.color_bytes(), COLOUR.aspectMask, size);
        // SAFETY: the capture slot owns the destination until submission completion.
        unsafe { ctx.image_to_buffer(cmd, (image, layout), self.buffer.buffer, &[region]) };
    }

    pub(super) fn composed(
        &mut self,
        ctx: &VkContext,
        cmd: VkCommandBuffer,
        surface: VkFormat,
        generated: &[VkImage],
        real: VkImage,
        made: usize,
    ) {
        // Each readback slot holds exactly four bytes per pixel.
        if !supported(surface) {
            tracing::warn!(surface, "Skipping unsupported frame sample surface");
            return;
        }
        debug_assert_eq!(generated.len(), self.count);
        debug_assert!(made <= self.count);
        let present = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR;
        let read = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;
        for (i, image) in generated.iter().copied().chain([real]).enumerate() {
            barrier(ctx, cmd, &[image_barrier(image, COLOUR, present, read)]);
            self.copy(ctx, cmd, self.count + i, image, read);
            barrier(ctx, cmd, &[image_barrier(image, COLOUR, read, present)]);
        }
        self.surface = surface;
        self.made = Some(made);
    }

    pub(super) fn collect(self, input: &[u8]) -> Option<Images> {
        let bytes = self.header.color_bytes();
        self.made.map(|made| {
            // SAFETY: the slot fence has passed and the allocation is coherent. Only
            // read successful intermediate images, never unused or failed outputs.
            let read = |i| unsafe {
                std::slice::from_raw_parts(self.buffer.mapped.add(i * bytes), bytes).to_vec()
            };
            Images {
                header: self.header,
                id: self.title_frame,
                input: input[..bytes].to_vec(),
                surface: self.surface,
                split: self.split,
                generated: (0..made).map(read).collect(),
                composed: (self.count..=2 * self.count).map(read).collect(),
            }
        })
    }
}

pub(super) struct Images {
    header: FileHeader,
    id: u64,
    input: Vec<u8>,
    surface: VkFormat,
    split: bool,
    generated: Vec<Vec<u8>>,
    composed: Vec<Vec<u8>>,
}

// Claim a new directory atomically so a shorter capture cannot inherit old phases.
fn sample_dir(path: &Path, id: u64) -> std::io::Result<std::path::PathBuf> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut dir = path.with_extension(format!("frame-{id}"));
    for attempt in 1.. {
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                dir = path.with_extension(format!("frame-{id}-{attempt}"));
            }
            Err(e) => return Err(e),
        }
    }
    unreachable!()
}

impl Images {
    pub(super) fn save(self, path: &Path) {
        let (header, id) = (self.header, self.id);
        let dir = match sample_dir(path, id) {
            Ok(dir) => dir,
            Err(why) => {
                tracing::warn!(%why, "Cannot create frame sample folder");
                return;
            }
        };
        let save = |label: &str, format, pixels: &[u8]| {
            let Some(rgb) = preview(format, pixels) else {
                tracing::warn!(format, "Unsupported frame sample format");
                return;
            };
            if let Err(why) = image::save_buffer(
                dir.join(format!("{label}.png")),
                &rgb,
                header.width,
                header.height,
                image::ColorType::Rgb8,
            ) {
                tracing::warn!(%why, "Cannot write frame sample");
            }
        };
        save("input", header.color_format, &self.input);
        for (k, pixels) in self.generated.iter().enumerate() {
            save(&format!("generated-{}", k + 1), header.color_format, pixels);
        }
        for (k, pixels) in self.composed.iter().enumerate() {
            let label = if k + 1 == self.composed.len() {
                "real".to_owned()
            } else if k < self.generated.len() {
                format!("composed-{}", k + 1)
            } else {
                format!("fallback-{}", k + 1)
            };
            save(&label, self.surface, pixels);
        }
        tracing::info!(title_frame = id, split = self.split, directory = %dir.display(), "Frame generation: sampled before and after composition");
    }
}

fn supported(format: VkFormat) -> bool {
    matches!(format, VK_FORMAT_R8G8B8A8_UNORM | VK_FORMAT_B8G8R8A8_UNORM
        | VK_FORMAT_A2B10G10R10_UNORM_PACK32 | VK_FORMAT_A2R10G10B10_UNORM_PACK32)
}

// Preview the encoded channels. HDR10 retains PQ code values, without tone mapping.
fn preview(format: VkFormat, bytes: &[u8]) -> Option<Vec<u8>> {
    let mut rgb = Vec::with_capacity(bytes.len() / 4 * 3);
    for &p in bytes.as_chunks::<4>().0 {
        let channels = match format {
            VK_FORMAT_R8G8B8A8_UNORM => [p[0], p[1], p[2]],
            VK_FORMAT_B8G8R8A8_UNORM => [p[2], p[1], p[0]],
            VK_FORMAT_A2B10G10R10_UNORM_PACK32 | VK_FORMAT_A2R10G10B10_UNORM_PACK32 => {
                let v = u32::from_le_bytes(p);
                let mut c = [(v >> 2) as u8, (v >> 12) as u8, (v >> 22) as u8];
                if format == VK_FORMAT_A2R10G10B10_UNORM_PACK32 {
                    c.reverse();
                }
                c
            }
            _ => return None,
        };
        rgb.extend_from_slice(&channels);
    }
    Some(rgb)
}

#[test]
fn the_scene_and_swapchain_have_the_same_preview_despite_channel_order() {
    let packed = (0xc0000000u32 | 1023 | (512 << 10) | (4 << 20)).to_le_bytes();
    assert_eq!(
        preview(VK_FORMAT_A2B10G10R10_UNORM_PACK32, &packed),
        Some(vec![255, 128, 1])
    );
    assert_eq!(
        preview(VK_FORMAT_A2R10G10B10_UNORM_PACK32, &packed),
        preview(VK_FORMAT_B8G8R8A8_UNORM, &[255, 128, 1, 0])
    );
}

#[test]
fn a_partial_batch_keeps_the_fallback_and_real_frame_separate_from_intermediates() {
    let ctx = VkContext::global().unwrap();
    let format = VK_FORMAT_R8G8B8A8_UNORM;
    let header = FileHeader {
        width: 1,
        height: 1,
        depth_size: [1, 1],
        motion_size: [1, 1],
        color_format: format,
        depth_format: VK_FORMAT_D32_SFLOAT,
        depth_aspect: VK_IMAGE_ASPECT_DEPTH_BIT,
        motion_format: VK_FORMAT_R16G16_SFLOAT,
        frame_count: 0,
        duration_ms: 0,
        pq: false,
    };
    let unsupported = FileHeader { color_format: VK_FORMAT_R16G16B16A16_SFLOAT, ..header };
    assert!(Sample::new(ctx, unsupported, 42, 2, true).is_none());
    let mut sample = Sample::new(ctx, header, 42, 2, true).unwrap();
    let usage = VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT;
    let images = std::array::from_fn::<_, 4, _>(|_| {
        OwnImage::new(ctx, [1, 1], format, usage, COLOUR.aspectMask, "sample").unwrap()
    });
    let [source, composed, fallback, real] = images.each_ref().map(|i| i.image);

    ctx.submit_one_shot(ctx.graphics_queue(), |cmd| {
        let general = VK_IMAGE_LAYOUT_GENERAL;
        let present = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR;
        let clear = |image, float32, layout| {
            barrier(
                ctx,
                cmd,
                &[image_barrier(
                    image,
                    COLOUR,
                    VK_IMAGE_LAYOUT_UNDEFINED,
                    general,
                )],
            );
            // SAFETY: the live transfer destination is in GENERAL and covers one mip and layer.
            unsafe {
                (ctx.dev.cmd_clear_color_image)(
                    cmd,
                    image,
                    general,
                    &VkClearColorValue { float32 },
                    1,
                    &COLOUR,
                )
            };
            barrier(ctx, cmd, &[image_barrier(image, COLOUR, general, layout)]);
        };
        clear(source, [1., 0., 0., 1.], general);
        clear(composed, [0., 1., 0., 1.], present);
        clear(fallback, [0., 0., 1., 1.], present);
        clear(real, [1., 1., 1., 1.], present);
        sample.intermediate(ctx, cmd, 0, source);
        sample.composed(ctx, cmd, VK_FORMAT_R16G16B16A16_SFLOAT, &[composed, fallback], real, 1);
        assert!(sample.made.is_none());
        sample.composed(ctx, cmd, format, &[composed, fallback], real, 1);
        Ok(())
    })
    .unwrap();

    let result = sample.collect(&[0; 4]).unwrap();
    assert_eq!(result.generated, [[255, 0, 0, 255]]);
    assert_eq!(
        result.composed,
        [[0, 255, 0, 255], [0, 0, 255, 255], [255; 4]]
    );

    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("capture.bin");
    let retry = Images {
        header: result.header,
        id: result.id,
        input: result.input.clone(),
        surface: result.surface,
        split: result.split,
        generated: vec![],
        composed: result.composed[1..].to_vec(),
    };
    result.save(&path);
    retry.save(&path);
    let first = path.with_extension("frame-42");
    let second = path.with_extension("frame-42-1");
    assert!(first.join("generated-1.png").is_file());
    assert!(first.join("composed-1.png").is_file());
    assert!(second.join("fallback-1.png").is_file());
    assert!(second.join("real.png").is_file());
    assert!(!second.join("generated-1.png").exists());
    assert!(!second.join("composed-1.png").exists());
}
