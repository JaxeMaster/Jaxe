use super::*;
use crate::d3d12x::backend::NativeImageHandle;
use crate::d3d12x::textures;
use crate::external::rr;
use crate::host_rt::parts::Part;
use crate::vk::compute::Storage;
use crate::vk::dlssg::OwnImage;
use crate::vk::ffi::{
    VK_FORMAT_R8G8B8A8_UNORM, VK_FORMAT_R16_SFLOAT, VK_FORMAT_R16G16B16A16_SFLOAT, VK_IMAGE_TYPE_2D,
    VK_IMAGE_USAGE_SAMPLED_BIT, VK_IMAGE_USAGE_STORAGE_BIT, VkCommandBuffer, VkFormat, VkImage,
};
use crate::vk::ngx::{NgxImageViewInfoVk, Reconstruction};
use crate::vk::{NativeImage, VkContext, dlssg};
use std::sync::atomic::{AtomicUsize, Ordering};

static USERS: AtomicUsize = AtomicUsize::new(0);
static MATERIAL: Mutex<Option<Material>> = Mutex::new(None);

pub(crate) struct Tracking;

#[derive(Default)]
pub(super) struct Borrowed {
    views: [[OnceLock<Arc<NativeImage>>; 2]; 3],
}

pub(crate) fn track() -> Tracking {
    USERS.fetch_add(1, Ordering::Relaxed);
    Tracking
}

impl Drop for Tracking {
    fn drop(&mut self) {
        if USERS.fetch_sub(1, Ordering::Relaxed) == 1 {
            MATERIAL.lock().unwrap_or_else(|e| e.into_inner()).take();
            HIT.lock().unwrap_or_else(|e| e.into_inner()).take();
        }
    }
}

pub(crate) fn enabled() -> bool {
    USERS.load(Ordering::Relaxed) != 0
}

struct Material {
    frame: u64,
    sequence: u64,
    depth: [u64; 2],
    motion: (u64, u64),
    targets: [(u64, NativeImageHandle); 3],
}

pub(crate) fn observe(depth: [u64; 2], motion: (u64, u64), targets: [(u64, NativeImageHandle); 3]) {
    let frame = crate::frame::current();
    let sequence = crate::external::upscaler_dispatches();
    *MATERIAL.lock().unwrap_or_else(|e| e.into_inner()) = Some(Material {
        frame,
        sequence,
        depth,
        motion,
        targets,
    });
}

pub(super) struct Inputs {
    pub images: [RawImage; 3],
    pub view: [[f32; 4]; 4],
    pub projection: [[f32; 4]; 4],
    resources: Resources,
}

pub(super) struct Resources {
    _held: [Arc<NativeImage>; 3],
    sources: [Option<Arc<NativeImage>>; 3],
}

fn sampled(native: Arc<NativeImage>, format: i32, size: [u32; 2]) -> Option<Arc<NativeImage>> {
    let desc = &native.desc;
    if [desc.width, desc.height] != size
        || desc.image_type != VK_IMAGE_TYPE_2D
        || desc.array_layers != 1
        || desc.samples != 1
        || native.default_view == 0
        || native.format_info.vk_format as i32 != format
        || native.effective_usage & VK_IMAGE_USAGE_SAMPLED_BIT == 0
    {
        return None;
    }
    Some(native)
}

impl Borrowed {
    pub(super) fn bind(&self, inputs: Inputs, raw: &mut RawFrame) -> Resources {
        for ((source, plane), views) in inputs
            .resources
            .sources
            .iter()
            .zip([&mut raw.color, &mut raw.motion, &mut raw.depth])
            .zip(&self.views)
        {
            let Some(native) = source else { continue };
            if views
                .iter()
                .any(|slot| Arc::ptr_eq(slot.get_or_init(|| Arc::clone(native)), native))
            {
                plane.view = native.default_view;
            }
        }
        inputs.resources
    }
}

pub(super) fn take(u: &Upscale, frame: &Frame, raw: &RawFrame) -> Option<Inputs> {
    let material = MATERIAL.lock().unwrap_or_else(|e| e.into_inner()).take()?;
    if material.sequence != crate::external::upscaler_dispatches()
        || !material.depth.contains(&u.depth.image)
        || u.depth.image == 0
        || material.motion.1 != u.motion.image
        || u.motion.image == 0
        || !(frame.fov > 0.0
            && frame.fov < std::f32::consts::PI
            && frame.near > 0.0
            && frame.far > 0.0)
        || !frame.camera?.as_flattened().iter().all(|v| v.is_finite())
    {
        return None;
    }
    let view = dlssg::invert(&dlssg::view_to_world(&frame.camera?, [0.; 3]))?;
    let inverted = raw.depth_inverted != 0;
    let (near, far) = if inverted && frame.near > frame.far {
        (frame.far, frame.near)
    } else {
        (frame.near, frame.far)
    };
    let infinite = frame.context_flags & FFX_DEPTH_INFINITE != 0 || far.is_infinite();
    if !near.is_finite() || (!infinite && far <= near) {
        return None;
    }
    let projection = dlssg::view_to_clip(
        frame.fov,
        frame.output[0] as f32 / frame.output[1] as f32,
        near,
        far,
        inverted,
        infinite,
    );
    if !view
        .as_flattened()
        .iter()
        .chain(projection.as_flattened())
        .all(|v| v.is_finite())
    {
        return None;
    }
    let size = [u.color.description[2], u.color.description[3]];
    let [a, b, c] = material
        .targets
        .map(|(va, h)| sampled(textures::native_at(va, h.image)?.0, h.format as i32, size));
    let held = [a?, b?, c?];
    let images = held.each_ref().map(|i| RawImage {
        image: i.image,
        view: i.default_view,
        format: i.format_info.vk_format as i32,
        layout: VK_IMAGE_LAYOUT_GENERAL as i32,
        aspect: VK_IMAGE_ASPECT_COLOR_BIT,
        x: 0,
        y: 0,
    });
    let sources = std::array::from_fn(|i| {
        let plane = [raw.color, raw.motion, raw.depth][i];
        if (i == 0 && plane.format != VK_R16G16B16A16_SFLOAT as i32)
            || plane.image == raw.output.image
        {
            return None;
        }
        let native = &u.inputs.as_ref()?[i];
        if native.image != plane.image {
            return None;
        }
        sampled(native.clone(), plane.format, frame.render)
    });
    Some(Inputs {
        images,
        view,
        projection,
        resources: Resources {
            sources,
            _held: held,
        },
    })
}

pub(crate) fn lighting_materials(
    frame: u64,
    depth: Option<u64>,
    motion: Option<u64>,
    size: [u32; 2],
) -> Option<[Arc<NativeImage>; 4]> {
    let ([(ba, b), (na, n), (sa, s)], (ma, motion)) = {
        let material = MATERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let m = material.as_ref()?;
        if frame.wrapping_sub(m.frame) > 1
            || crate::external::upscaler_dispatches().wrapping_sub(m.sequence) > 1
            || depth.is_some_and(|d| !m.depth.contains(&d))
            || motion.is_some_and(|v| v != m.motion.1)
        {
            return None;
        }
        (m.targets, m.motion)
    };
    Some([
        sampled(textures::native_at(ba, b.image)?.0, b.format as i32, size)?,
        sampled(textures::native_at(na, n.image)?.0, n.format as i32, size)?,
        sampled(textures::native_at(sa, s.image)?.0, s.format as i32, size)?,
        sampled(textures::native_at(ma, motion)?.0, crate::vk::ffi::VK_FORMAT_R16G16_SFLOAT as i32, size)?,
    ])
}

struct Hit<T> {
    pending: Option<(u64, VkImage)>,
    size: [u32; 2],
    image: Arc<T>,
}

static HIT: Mutex<Option<Hit<OwnImage>>> = Mutex::new(None);

fn take_with_hit<T, M>(
    slot: &Mutex<Option<Hit<T>>>,
    dispatch: u64,
    motion: VkImage,
    size: [u32; 2],
    materials: impl FnOnce() -> Option<M>,
) -> Option<(M, Arc<T>)> {
    let lock = || slot.lock().unwrap_or_else(|e| e.into_inner());
    let (sequence, source) = lock().as_ref().filter(|hit| hit.size == size)?.pending?;
    // Reflection and upscale lists can be recorded one dispatch apart.
    if dispatch.wrapping_sub(sequence) > 1 || source != motion {
        return None;
    }
    let inputs = materials()?;
    let mut slot = lock();
    let hit = slot.as_mut()?;
    if hit.size != size || hit.pending != Some((sequence, motion)) {
        return None;
    }
    hit.pending = None;
    Some((inputs, hit.image.clone()))
}

pub(crate) fn native_enabled() -> bool {
    enabled()
        && backend::get()
            .and_then(|vk| vk.ctx.ngx.as_ref())
            .is_some_and(|d| d.reconstruction)
}

fn guide(ctx: &'static VkContext, size: [u32; 2], format: VkFormat) -> Result<Arc<OwnImage>, String> {
    OwnImage::new(
        ctx,
        size,
        format,
        VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_STORAGE_BIT,
        VK_IMAGE_ASPECT_COLOR_BIT,
        "DLSS RR guide",
    )
    .map(Arc::new)
}

pub(crate) fn capture_hit(
    cmd: VkCommandBuffer,
    motion: VkImage,
    size: [u32; 2],
    inputs: [Arc<NativeImage>; 3],
) -> Option<()> {
    let ctx = backend::get()?.ctx;
    static PASS: OnceLock<Result<Storage<4, 0, 0, 3>, String>> = OnceLock::new();
    let pass = PASS
        .get_or_init(|| {
            Storage::new(
                ctx,
                include_bytes!(concat!(env!("OUT_DIR"), "/hit.raw.spv")),
                "DLSS RR hit distance",
            )
            .map_err(|why| {
                tracing::warn!(%why, "DLSS RR hit distance unavailable");
                why.to_string()
            })
        })
        .as_ref()
        .ok()?;
    let mut slot = HIT.lock().unwrap_or_else(|e| e.into_inner());
    let image = match slot.as_ref() {
        Some(hit) if hit.size == size => hit.image.clone(),
        _ => guide(ctx, size, VK_FORMAT_R16_SFLOAT).ok()?,
    };
    let [hit, rays, depth] = inputs.each_ref().map(|i| i.default_view);
    dlssg::barrier(ctx, cmd, image.to_general().as_slice());
    // Each half-resolution reflection sample covers four render pixels.
    unsafe {
        pass.dispatch(
            cmd,
            [hit, rays, depth, image.view],
            [],
            [],
            [size[0].div_ceil(16), size[1].div_ceil(16), 1],
        )
    };
    dlssg::barrier(ctx, cmd, &[]);
    sync::hold(cmd, (inputs, image.clone()));
    *slot = Some(Hit {
        pending: Some((crate::external::upscaler_dispatches(), motion)),
        size,
        image,
    });
    Some(())
}

pub(super) struct Native {
    _tracking: Tracking,
    materials: Option<([u32; 2], [Arc<OwnImage>; 3])>,
}

impl Native {
    pub(super) fn new() -> Self {
        Self {
            _tracking: track(),
            materials: None,
        }
    }

    pub(super) fn prepare(
        &mut self,
        u: &Upscale,
        frame: &Frame,
        raw: &RawFrame,
    ) -> Result<Option<Reconstruction>, String> {
        let size = frame.render;
        let materials = || take(u, frame, raw);
        let (inputs, hit) = if rr::active(Part::Reflections) {
            let dispatch = crate::external::upscaler_dispatches();
            let Some((inputs, hit)) = take_with_hit(&HIT, dispatch, u.motion.image, size, materials)
            else {
                return Ok(None);
            };
            (inputs, Some(hit))
        } else {
            let Some(inputs) = materials() else {
                return Ok(None);
            };
            (inputs, None)
        };
        let ctx = backend::get().ok_or("no Vulkan device")?.ctx;
        static PASS: OnceLock<Result<Storage<6, 0, 0, 3>, String>> = OnceLock::new();
        let pass = PASS
            .get_or_init(|| {
                Storage::new(
                    ctx,
                    include_bytes!(concat!(env!("OUT_DIR"), "/materials.raw.spv")),
                    "DLSS RR materials",
                )
                .map_err(|why| why.to_string())
            })
            .as_ref()
            .map_err(Clone::clone)?;
        if self.materials.as_ref().is_none_or(|(old, _)| *old != size) {
            let normals = guide(ctx, size, VK_FORMAT_R16G16B16A16_SFLOAT)?;
            let albedo = || guide(ctx, size, VK_FORMAT_R8G8B8A8_UNORM);
            self.materials = Some((size, [normals, albedo()?, albedo()?]));
        }
        let (_, outputs) = self.materials.as_ref().unwrap();
        let fresh: smallvec::SmallVec<[_; 3]> =
            outputs.iter().filter_map(|i| i.to_general()).collect();
        dlssg::barrier(ctx, u.cmd, &fresh);
        let [base, normal, specular] = inputs.images.map(|i| i.view);
        let [n, d, s] = outputs.each_ref().map(|i| i.view);
        unsafe {
            pass.dispatch(
                u.cmd,
                [base, normal, specular, n, d, s],
                [],
                [],
                [size[0].div_ceil(8), size[1].div_ceil(8), 1],
            )
        };
        let data = Reconstruction {
            materials: outputs.each_ref().map(|i| NgxImageViewInfoVk::from(i.as_ref())),
            hit_distance: hit.as_deref().map(NgxImageViewInfoVk::from),
            guide_bytes: outputs.iter().chain(&hit).map(|i| i.allocation_bytes).sum(),
            view: inputs.view,
            projection: inputs.projection,
        };
        sync::hold(u.cmd, (inputs, hit, outputs.clone()));
        Ok(Some(data))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hit_capture_can_be_used_once_on_this_dispatch_or_the_next() {
        let size = [64, 64];
        let motion = 7;
        let slot = Mutex::new(Some(Hit {
            pending: Some((10, motion)),
            size,
            image: Arc::new(()),
        }));
        let evaluate = |dispatch, inputs| take_with_hit(&slot, dispatch, motion, size, || inputs);
        assert!(evaluate(10, None).is_none());
        let (_, image) = evaluate(10, Some(1)).unwrap();
        let mut fresh = Some(2);
        assert!(take_with_hit(&slot, 11, motion, size, || fresh.take()).is_none());
        assert_eq!(fresh, Some(2));

        let capture = |sequence| {
            slot.try_lock().unwrap().as_mut().unwrap().pending = Some((sequence, motion));
        };
        capture(11);
        let replaced = take_with_hit(&slot, 12, motion, size, || {
            capture(12);
            Some(3)
        });
        assert!(replaced.is_none());
        let (_, reused) = evaluate(13, Some(4)).unwrap();
        assert!(Arc::ptr_eq(&image, &reused));
        assert!(evaluate(13, Some(5)).is_none());
    }
}
