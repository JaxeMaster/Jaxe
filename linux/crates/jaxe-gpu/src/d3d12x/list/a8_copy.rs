use crate::d3d12x::backend::{
    NativeImageHandle, VK_IMAGE_ASPECT_COLOR_BIT, VkBufferImageCopy2, VkExtent3D, VkImageCopy2,
    VkImageSubresourceLayers, VkOffset3D,
};
use crate::d3d12x::{backend, sync};
use crate::vk::ffi::{VK_FORMAT_A8_UNORM_KHR, VK_FORMAT_R8_UNORM};
use crate::vk::{NativeImage, VkBufferAlloc};
use std::{
    ptr,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

static STAGED_COPIES: AtomicU64 = AtomicU64::new(0);

pub(crate) fn staged_count() -> u64 {
    STAGED_COPIES.load(Ordering::Relaxed)
}

pub(crate) fn per_frame(delta_copies: u64, delta_frames: u64) -> f64 {
    if delta_frames == 0 {
        0.0
    } else {
        delta_copies as f64 / delta_frames as f64
    }
}

pub(crate) struct Copy {
    _keep: [Arc<dyn Send + Sync>; 2],
    regions: Regions,
    src_handle: NativeImageHandle,
    dst_handle: NativeImageHandle,
}

pub(crate) struct Recorded {
    pub cmd: backend::VkCommandBuffer,
    pool: backend::VkCommandPool,
    _buffer: VkBufferAlloc,
    _copy: Arc<Copy>,
}

impl Drop for Recorded {
    fn drop(&mut self) {
        if let Some(vk) = backend::get() {
            vk.destroy_command_pool(self.pool);
        }
    }
}

pub(super) fn invalid() {
    tracing::error!("an A8 texture copy outside its images is not recorded");
}

impl Copy {
    pub(super) fn new(
        src: Arc<NativeImage>,
        dst: Arc<NativeImage>,
        regions: Regions,
        src_handle: NativeImageHandle,
        dst_handle: NativeImageHandle,
    ) -> Self {
        Self {
            _keep: [src, dst],
            regions,
            src_handle,
            dst_handle,
        }
    }

    #[cfg(test)]
    pub(crate) fn for_test(
        keep_src: Arc<dyn Send + Sync>,
        keep_dst: Arc<dyn Send + Sync>,
        src_handle: NativeImageHandle,
        dst_handle: NativeImageHandle,
        copies: &[VkImageCopy2],
    ) -> Option<Self> {
        let regions = pack(src_handle, dst_handle, copies)?;
        Some(Self {
            _keep: [keep_src, keep_dst],
            regions,
            src_handle,
            dst_handle,
        })
    }

    pub(crate) fn record(self: &Arc<Self>, lane: usize) -> Result<Recorded, backend::VkResult> {
        let Some(vk) = backend::get() else {
            return Err(-3);
        };
        let family = vk.lane_family(lane);
        let recorded = self.record_inner(vk, family).ok_or_else(|| {
            tracing::error!(
                lane,
                "no scratch buffer or submission command buffer for an A8 texture copy"
            );
            -2
        })?;
        STAGED_COPIES.fetch_add(1, Ordering::Relaxed);
        Ok(recorded)
    }

    fn record_inner(self: &Arc<Self>, vk: &backend::VkBackend, family: u32) -> Option<Recorded> {
        use backend::*;
        let alloc = vk
            .ctx
            .create_buffer(
                self.regions.bytes,
                VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT,
                VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT,
                false,
            )
            .ok()?;
        let buffer = alloc.buffer;
        let pool = vk.create_family_pool(family)?;
        let mut recorded = Recorded { cmd: 0, pool, _buffer: alloc, _copy: Arc::clone(self) };
        let cmd = vk.allocate_command_buffer(pool, false)?;
        if !vk.begin_command_buffer(cmd) {
            return None;
        }
        sync::memory_barrier(cmd);
        let scratch = VkBufferMemoryBarrier2 {
            sType: VK_STRUCTURE_TYPE_BUFFER_MEMORY_BARRIER_2,
            pNext: ptr::null(),
            srcStageMask: VK_PIPELINE_STAGE_2_COPY_BIT,
            srcAccessMask: VK_ACCESS_2_TRANSFER_WRITE_BIT,
            dstStageMask: VK_PIPELINE_STAGE_2_COPY_BIT,
            dstAccessMask: VK_ACCESS_2_TRANSFER_READ_BIT,
            srcQueueFamilyIndex: VK_QUEUE_FAMILY_IGNORED,
            dstQueueFamilyIndex: VK_QUEUE_FAMILY_IGNORED,
            buffer,
            offset: 0,
            size: self.regions.bytes,
        };
        unsafe {
            vk.ctx.image_to_buffer(cmd, (self.src_handle.image, VK_IMAGE_LAYOUT_GENERAL), buffer, &self.regions.from);
            vk.ctx.barriers(cmd, &[], &[scratch], &[]);
            vk.ctx.buffer_to_image(cmd, buffer, (self.dst_handle.image, VK_IMAGE_LAYOUT_GENERAL), &self.regions.into);
        }
        sync::memory_barrier(cmd);
        if !vk.end_command_buffer(cmd) {
            return None;
        }
        recorded.cmd = cmd;
        Some(recorded)
    }
}

pub(super) fn needs_staging(
    src_dxgi: u32,
    dst_dxgi: u32,
    src: NativeImageHandle,
    dst: NativeImageHandle,
) -> bool {
    src_dxgi == 65
        && dst_dxgi == 65
        && matches!(
            (src.format, dst.format),
            (VK_FORMAT_A8_UNORM_KHR, VK_FORMAT_R8_UNORM)
                | (VK_FORMAT_R8_UNORM, VK_FORMAT_A8_UNORM_KHR)
        )
}

pub(super) struct Regions {
    pub bytes: u64,
    pub from: Vec<VkBufferImageCopy2>,
    pub into: Vec<VkBufferImageCopy2>,
}

fn mip_size(base: u32, level: u32) -> u32 {
    base.checked_shr(level).unwrap_or(0).max(1)
}

fn fits(
    image: NativeImageHandle,
    layers: VkImageSubresourceLayers,
    offset: VkOffset3D,
    extent: VkExtent3D,
) -> bool {
    if layers.aspectMask != VK_IMAGE_ASPECT_COLOR_BIT
        || layers.mipLevel >= image.mip_levels
        || layers.layerCount == 0
        || layers
            .baseArrayLayer
            .checked_add(layers.layerCount)
            .is_none_or(|end| end > image.array_layers)
    {
        return false;
    }
    if image.dimension == 4 {
        if layers.baseArrayLayer != 0 || layers.layerCount != 1 {
            return false;
        }
    } else if offset.z != 0 || extent.depth != 1 {
        return false;
    }
    let mip = |base: u32| mip_size(base, layers.mipLevel);
    let axis = |at: i32, count: u32, limit: u32| {
        count != 0
            && u32::try_from(at)
                .ok()
                .and_then(|at| at.checked_add(count))
                .is_some_and(|end| end <= limit)
    };
    axis(offset.x, extent.width, mip(image.width))
        && axis(offset.y, extent.height, mip(image.height))
        && axis(offset.z, extent.depth, mip(image.depth))
}

pub(super) fn pack(
    src: NativeImageHandle,
    dst: NativeImageHandle,
    copies: &[VkImageCopy2],
) -> Option<Regions> {
    if src.samples != 1 || dst.samples != 1 || copies.is_empty() {
        return None;
    }
    let mut packed = Regions {
        bytes: 0,
        from: Vec::with_capacity(copies.len()),
        into: Vec::with_capacity(copies.len()),
    };
    for copy in copies {
        let extent = copy.extent;
        let layers = copy.srcSubresource.layerCount;
        if layers != copy.dstSubresource.layerCount
            || !fits(src, copy.srcSubresource, copy.srcOffset, extent)
            || !fits(dst, copy.dstSubresource, copy.dstOffset, extent)
        {
            return None;
        }
        let buffer_offset = packed.bytes.checked_add(3)? & !3;
        let bytes = [extent.width, extent.height, extent.depth, layers]
            .into_iter()
            .try_fold(1u64, |bytes, n| bytes.checked_mul(u64::from(n)))?;
        let region = |image, offset| VkBufferImageCopy2 {
            imageOffset: offset,
            ..VkBufferImageCopy2::packed(buffer_offset, image, [extent.width, extent.height, extent.depth])
        };
        packed.from.push(region(copy.srcSubresource, copy.srcOffset));
        packed.into.push(region(copy.dstSubresource, copy.dstOffset));
        packed.bytes = buffer_offset.checked_add(bytes)?;
    }
    Some(packed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(format: u32) -> NativeImageHandle {
        NativeImageHandle {
            image: 1,
            format,
            width: 9,
            height: 5,
            depth: 1,
            mip_levels: 3,
            array_layers: 4,
            samples: 1,
            dimension: 3,
        }
    }

    fn region(mip_level: u32, layer_count: u32) -> VkImageCopy2 {
        let layers = VkImageSubresourceLayers {
            aspectMask: VK_IMAGE_ASPECT_COLOR_BIT,
            mipLevel: mip_level,
            baseArrayLayer: 1,
            layerCount: layer_count,
        };
        VkImageCopy2 {
            srcOffset: VkOffset3D { x: 1, y: 0, z: 0 },
            ..VkImageCopy2::whole(layers, layers, [3, 1, 1])
        }
    }

    #[test]
    fn stages_only_identical_guest_a8_with_a_native_format_split() {
        let a = image(VK_FORMAT_A8_UNORM_KHR);
        let r = image(VK_FORMAT_R8_UNORM);
        let rgba = image(crate::vk::ffi::VK_FORMAT_R8G8B8A8_UNORM);
        assert!(needs_staging(65, 65, a, r));
        assert!(needs_staging(65, 65, r, a));
        assert!(!needs_staging(65, 65, a, a));
        assert!(!needs_staging(65, 65, r, r));
        assert!(!needs_staging(65, 61, a, r));
        assert!(!needs_staging(61, 65, r, a));
        assert!(!needs_staging(61, 61, r, r));
        assert!(!needs_staging(65, 65, a, rgba));
        assert!(!needs_staging(28, 28, rgba, rgba));
    }

    #[test]
    fn packs_partial_array_regions_without_losing_either_image_location() {
        let a = image(VK_FORMAT_A8_UNORM_KHR);
        let r = image(VK_FORMAT_R8_UNORM);
        let plan = pack(r, a, &[region(0, 3), region(1, 1)]).unwrap();
        assert_eq!(plan.bytes, 15);
        assert_eq!(plan.from[0].bufferOffset, 0);
        assert_eq!(plan.from[0].bufferRowLength, 0);
        assert_eq!(plan.from[0].bufferImageHeight, 0);
        assert_eq!(plan.from[1].bufferOffset, 12);
        assert_eq!(plan.into[1].bufferOffset, 12);
        assert_eq!(plan.into[0].imageSubresource.layerCount, 3);
        assert_eq!(plan.from[1].imageSubresource.mipLevel, 1);
        assert_eq!(plan.from[0].imageOffset.x, 1);
        assert_eq!(plan.into[0].imageOffset.x, 0);
    }

    #[test]
    fn packs_mip_chain_dimensions_and_one_byte_texel_pitch() {
        let a = NativeImageHandle {
            width: 9,
            height: 5,
            mip_levels: 4,
            array_layers: 2,
            ..image(VK_FORMAT_A8_UNORM_KHR)
        };
        let r = NativeImageHandle {
            format: VK_FORMAT_R8_UNORM,
            ..a
        };
        let copies: Vec<VkImageCopy2> = (0..4)
            .map(|mip| {
                let layers = VkImageSubresourceLayers {
                    aspectMask: VK_IMAGE_ASPECT_COLOR_BIT,
                    mipLevel: mip,
                    baseArrayLayer: 0,
                    layerCount: 2,
                };
                VkImageCopy2::whole(layers, layers, [mip_size(a.width, mip), mip_size(a.height, mip), 1])
            })
            .collect();
        let plan = pack(a, r, &copies).unwrap();
        assert_eq!(plan.bytes, 114);
        let offsets: Vec<u64> = plan.from.iter().map(|c| c.bufferOffset).collect();
        assert_eq!(offsets, [0, 92, 108, 112]);
        assert_eq!(
            plan.into.iter().map(|c| c.bufferOffset).collect::<Vec<_>>(),
            offsets
        );
        for (mip, (from, into)) in plan.from.iter().zip(&plan.into).enumerate() {
            assert_eq!(from.bufferRowLength, 0);
            assert_eq!(from.bufferImageHeight, 0);
            assert_eq!(into.bufferRowLength, 0);
            assert_eq!(into.bufferImageHeight, 0);
            assert_eq!(from.imageSubresource.mipLevel, mip as u32);
            assert_eq!(into.imageSubresource.mipLevel, mip as u32);
            assert_eq!(from.imageSubresource.layerCount, 2);
            assert_eq!(into.imageSubresource.layerCount, 2);
        }
    }

    #[test]
    fn refuses_invalid_bounds_and_multisampling() {
        let a = image(VK_FORMAT_A8_UNORM_KHR);
        let r = image(VK_FORMAT_R8_UNORM);
        assert!(pack(a, r, &[]).is_none());
        assert!(pack(a, r, &[region(0, 4)]).is_none());
        assert!(pack(a, r, &[region(2, 1)]).is_none());
        assert!(pack(a, NativeImageHandle { samples: 4, ..r }, &[region(0, 1)]).is_none());
        assert!(pack(NativeImageHandle { samples: 2, ..a }, r, &[region(0, 1)]).is_none());
        let mut bad = region(0, 1);
        bad.srcOffset.x = -1;
        assert!(pack(a, r, &[bad]).is_none());
        let mut mismatch_layers = region(0, 1);
        mismatch_layers.dstSubresource.layerCount = 2;
        assert!(pack(a, r, &[mismatch_layers]).is_none());
        let mut zero_extent = region(0, 1);
        zero_extent.extent.width = 0;
        assert!(pack(a, r, &[zero_extent]).is_none());
    }

    #[test]
    fn treats_3d_slices_as_depth_not_array_layers() {
        let a = NativeImageHandle {
            depth: 8,
            dimension: 4,
            array_layers: 1,
            ..image(VK_FORMAT_A8_UNORM_KHR)
        };
        let r = NativeImageHandle {
            format: VK_FORMAT_R8_UNORM,
            ..a
        };
        let mut copy = region(1, 1);
        copy.srcSubresource.baseArrayLayer = 0;
        copy.dstSubresource.baseArrayLayer = 0;
        copy.dstOffset.z = 2;
        copy.extent.depth = 2;
        let packed = pack(a, r, &[copy]).unwrap();
        assert_eq!(packed.bytes, 6);
        assert_eq!(packed.into[0].imageExtent.depth, 2);
        assert_eq!(packed.into[0].imageOffset.z, 2);
        copy.dstOffset.z = 3;
        assert!(pack(a, r, &[copy]).is_none());
    }

    #[test]
    fn packs_a_copy_between_a_2d_image_and_a_3d_slice() {
        let flat = image(VK_FORMAT_A8_UNORM_KHR);
        let volume = NativeImageHandle {
            format: VK_FORMAT_R8_UNORM,
            depth: 4,
            array_layers: 1,
            dimension: 4,
            ..flat
        };
        let mut copy = region(0, 1);
        copy.dstSubresource.baseArrayLayer = 0;
        copy.dstOffset.z = 3;
        let packed = pack(flat, volume, &[copy]).unwrap();
        assert_eq!(packed.bytes, 3);
        assert_eq!(packed.from[0].imageSubresource.baseArrayLayer, 1);
        assert_eq!(packed.into[0].imageOffset.z, 3);
    }
}
