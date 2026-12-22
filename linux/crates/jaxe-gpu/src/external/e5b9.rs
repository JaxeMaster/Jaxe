//! FidelityFX's FSR 3.1 fallback output is FP16, while the title's after image is RGB9E5. Vulkan lists
//! `E5B9G9R9_UFLOAT_PACK32` without `BLIT_DST` (and without storage or color-attachment support), so the
//! `vkCmdBlitImage2` cannot legally write it. Pack the values in a compute pass into an owned R32_UINT
//! image and copy the packed words into the title's image, whose format supports transfer destinations.

use std::sync::{Arc, OnceLock};

use crate::d3d12x::backend::{self, NativeImageHandle};
use crate::d3d12x::sync;
use crate::vk::NativeImage;
use crate::vk::compute::Storage;
use crate::vk::ffi::*;

const GROUP: u32 = 8;
const SPV: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/e5b9.raw.spv"));

pub(crate) fn record(
    cmd: VkCommandBuffer,
    source: &Arc<NativeImage>,
    packed: &Arc<NativeImage>,
    target: &NativeImageHandle,
) -> Result<(), String> {
    let source_view = source
        .typed_storage_view()
        .map_err(|e| format!("source view: {e}"))?;
    let packed_view = packed
        .typed_storage_view()
        .map_err(|e| format!("packed view: {e}"))?;
    let ctx = backend::get().ok_or("no Vulkan backend")?.ctx;
    static PASS: OnceLock<Result<Storage<2, 0, 0>, String>> = OnceLock::new();
    let pass = PASS.get_or_init(|| {
        Storage::new(ctx, SPV, "FSR output packed as RGB9E5").map_err(|e| e.to_string())
    }).as_ref().map_err(Clone::clone)?;
    static ONCE: OnceLock<()> = OnceLock::new();
    if ONCE.set(()).is_ok() {
        tracing::info!(
            "FidelityFX: the title's RGB9E5 output is packed on the card (its format has no blit destination)"
        );
    }
    sync::memory_barrier(cmd);
    let (w, h) = (packed.desc.width, packed.desc.height);
    unsafe { pass.dispatch(cmd, [source_view, packed_view], [], [], [w.div_ceil(GROUP), h.div_ceil(GROUP), 1]) };
    sync::memory_barrier(cmd);
    let layers = VkImageSubresourceLayers::single(VK_IMAGE_ASPECT_COLOR_BIT, 0, 0);
    let region = VkImageCopy2::whole(layers, layers, [w, h, 1]);
    unsafe { ctx.copy_image(cmd, (packed.image, VK_IMAGE_LAYOUT_GENERAL), (target.image, VK_IMAGE_LAYOUT_GENERAL), &[region]) };
    sync::hold(cmd, (source.clone(), packed.clone()));
    Ok(())
}
