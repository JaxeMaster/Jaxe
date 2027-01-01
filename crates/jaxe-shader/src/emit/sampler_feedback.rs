//! Adapted from ReVIctory 6f224ed. Opt-in native MinMip feedback at one translated sampling instruction.
use std::cell::Cell;

use super::bitcode::{Attr, Term, V, pred};
use super::{HostShader, ShaderError, shader::Shader};

/// An explicit-LOD 2D pixel sample and its feedback descriptor.
#[derive(Clone, Copy, Debug)]
pub struct SamplerFeedback {
    /// Byte offset in the native program.
    pub instruction: usize,
    /// Host shader-visible heap index of the sampled texture.
    pub texture_descriptor: u32,
    /// Host shader-visible heap index of the paired MinMip feedback UAV.
    pub descriptor: u32,
}

thread_local! {
    static COUNTERS: Cell<Option<u32>> = const { Cell::new(None) };
    static SITE: Cell<Option<SamplerFeedback>> = const { Cell::new(None) };
    static EMITTED: Cell<bool> = const { Cell::new(false) };
}

/// Translate one pixel shader variant that writes MinMip sampling feedback.
///
/// The caller must execute this variant only on a feedback-capable device
/// and bind a feedback UAV paired with the exact source texture at this
/// sample for every executing lane. The descriptor must stay live and in
/// UAV state for the execution. Keep this variant outside ordinary shader
/// caches because the descriptor index is embedded in the code.
pub fn translate_with_sampler_feedback(
    container: &[u8],
    target: SamplerFeedback,
) -> Result<HostShader, ShaderError> {
    with_site(target, || super::translate(container))
}

pub(super) fn with_site<T>(
    target: SamplerFeedback,
    emit: impl FnOnce() -> Result<T, ShaderError>,
) -> Result<T, ShaderError> {
    struct Restore(Option<SamplerFeedback>, bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            SITE.set(self.0);
            EMITTED.set(self.1);
        }
    }
    let limit = match super::shader::view_heap_limit() {
        0 => 1_000_000,
        n => n.min(1_000_000),
    };
    if target.texture_descriptor == target.descriptor
        || target.descriptor >= limit
        || target.texture_descriptor >= limit
    {
        return Err(ShaderError::Unsupported {
            offset: target.instruction,
            what: "feedback needs a distinct in-range UAV",
        });
    }
    let _restore = Restore(SITE.replace(Some(target)), EMITTED.replace(false));
    let out = emit()?;
    if !EMITTED.get() {
        return Err(ShaderError::Unsupported {
            offset: target.instruction,
            what: "sampler feedback requires an unguarded explicit-LOD 2D pixel sample",
        });
    }
    Ok(out)
}

pub(super) fn emitted(yes: bool) {
    if tracking() {
        EMITTED.set(yes);
    }
}

pub(super) fn at(offset: usize) -> Option<SamplerFeedback> {
    SITE.get().filter(|target| target.instruction == offset)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn write_if_target(
    shader: &mut Shader,
    block: usize,
    target: SamplerFeedback,
    texture_index: V,
    texture: V,
    sampler: V,
    coords: [V; 4],
    lod: V,
) -> usize {
    let expected = shader.m.i32(target.texture_descriptor);
    let matches_target = shader.m.cmp(block, pred::EQ, texture_index, expected);
    let write = shader.m.new_block();
    let next = shader.m.new_block();
    shader
        .m
        .terminate(block, Term::CondBr(matches_target, write, next));
    // Match DXC's SM 6.6 heap handle for FeedbackTexture2D<MinMip>.
    const FEEDBACK_2D_UAV: (u32, u32) = (0x1011, 0);
    let slot = shader.m.i32(target.descriptor);
    let feedback = shader.heap_handle(write, slot, false, false, FEEDBACK_2D_UAV);
    let [u, v, unused_z, unused_w] = coords;
    shader.op(
        write,
        "writeSamplerFeedbackLevel",
        Attr::NoUnwind,
        shader.t.void,
        176,
        &[feedback, texture, sampler, u, v, unused_z, unused_w, lod],
    );
    emitted(true);
    shader.m.terminate(write, Term::Br(next));
    next
}

pub(super) fn tracking() -> bool {
    SITE.get().is_some() || COUNTERS.get().is_some()
}

/// Instrument unguarded explicit-LOD pixel samples. Bind a private raw
/// UAV with one u32 per title slot. Never persist as ordinary translation.
pub fn translate_with_mip_counters(container: &[u8], slot: u32) -> Result<HostShader, ShaderError> {
    if slot <= super::shader::view_title_limit() || slot >= super::shader::view_heap_limit() {
        return Err(ShaderError::Unsupported {
            offset: 0,
            what: "mip counter slot outside private heap range",
        });
    }
    with_counters(slot, || super::translate(container))
}

pub(super) fn with_counters<T>(
    slot: u32,
    emit: impl FnOnce() -> Result<T, ShaderError>,
) -> Result<T, ShaderError> {
    struct Restore(Option<u32>, bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            COUNTERS.set(self.0);
            EMITTED.set(self.1);
        }
    }
    let _restore = Restore(COUNTERS.replace(Some(slot)), EMITTED.replace(false));
    let out = emit()?;
    if !EMITTED.get() {
        return Err(ShaderError::Unsupported {
            offset: 0,
            what: "no eligible explicit-LOD pixel samples",
        });
    }
    Ok(out)
}

pub(super) fn count(shader: &mut Shader, block: usize, texture: V, lod: V) {
    use super::bitcode::Bin;
    let Some(slot) = COUNTERS.get() else { return };
    let h = shader.report_handle(block, slot);
    let zero = shader.m.i32(0);
    let one = shader.m.i32(1);
    let stride = shader.m.i32(4);
    let limit = shader.m.i32(super::shader::view_title_limit());
    let title = shader.m.cmp(block, pred::IULT, texture, limit);
    // Keep every atomic in bounds. Private and null handles add zero.
    let index = shader.m.select(block, title, texture, zero);
    let byte = shader.m.bin(block, Bin::Mul, index, stride);
    let boundary = shader.m.f32(1.0f32.to_bits());
    let fine = shader.m.cmp(block, pred::OLT, lod, boundary);
    let amount = shader.m.select(block, fine, one, zero);
    let amount = shader.m.select(block, title, amount, zero);
    let int = shader.t.i32;
    let unused = shader.m.undef(int);
    shader.op(
        block,
        "atomicBinOp.i32",
        Attr::NoUnwind,
        int,
        78,
        &[h, zero, byte, unused, unused, amount],
    );
    emitted(true);
}
