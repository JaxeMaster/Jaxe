//! Polaris mesh dispatch. Prep shader and root signature adapted from
//! cgz12345/vodka-legacy 4ea86be, larp-nomesh-compat.patch (GPL-3.0-or-later).
//! Only the graphics queue consumes these buffers. Each invocation returns
//! scratch to COMMON so independently recorded lists can execute in any order.
use crate::hostmem::Pool;
use std::sync::OnceLock;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::s;

use crate::host::{Host, host};

pub(crate) mod pairs;

pub(crate) struct Scratch {
    pub time_passes: bool,
    second: OnceLock<Option<ID3D12Resource>>,
    output_bytes: u32,
    max_groups: u32,
    pub chunks: u32,
    pub output: ID3D12Resource,
    pub indirect: ID3D12Resource,
    pub prep: (ID3D12RootSignature, ID3D12PipelineState),
    pub dispatch: ID3D12CommandSignature,
    pub draw: ID3D12CommandSignature,
}
const BYTES: u32 = 32 << 20;
// Each chunk has a dispatch at 0 and a draw at 16. The optional
// per-group ID map follows all command records.
pub(crate) const ARG_BYTES: u64 = 32;
const MAX_GROUPS: u32 = 4096;
const MAX_CHUNKS: u32 = 64;

fn parse_chunks(value: Option<&str>) -> u32 {
    value
        .and_then(|v| v.trim().parse::<u32>().ok())
        .filter(|n| (1..=MAX_CHUNKS).contains(n))
        .unwrap_or(2)
}

pub(crate) fn chunks() -> u32 {
    static COUNT: OnceLock<u32> = OnceLock::new();
    *COUNT.get_or_init(|| {
        let n = parse_chunks(std::env::var("JAXE_POLARIS_MESH_CHUNKS").ok().as_deref());
        tracing::info!(chunks = n, "Polaris indirect mesh scratch");
        n
    })
}

#[test]
fn indirect_continuation_defaults_to_two_and_is_bounded() {
    for v in [None, Some("0"), Some("65"), Some("auto"), Some("-1")] {
        assert_eq!(parse_chunks(v), 2);
    }
    assert_eq!(parse_chunks(Some("1")), 1);
    assert_eq!(parse_chunks(Some("2")), 2);
    assert_eq!(parse_chunks(Some("64")), 64);
}

impl Scratch {
    fn new(h: &Host) -> Option<Self> {
        let requested = chunks();
        // Pack two chunks into one dispatch when possible. Keep the
        // narrow path on allocation failure, reusing it for continuation.
        let wide = requested == 2;
        let output = wide.then(|| h.uav_buffer(Pool::Bind, u64::from(BYTES) * 2))
            .flatten().or_else(|| h.uav_buffer(Pool::Bind, u64::from(BYTES)))?;
        let size = (ARG_BYTES + u64::from(MAX_GROUPS) * 4) * u64::from(requested);
        let indirect = h.uav_buffer(Pool::Bind, size)?;
        let mut scratch = Self::with_buffers(&h.device, output, indirect)?;
        scratch.chunks = requested;
        if wide && scratch.output_bytes >= BYTES * 2 {
            scratch.max_groups = MAX_GROUPS * 2;
            scratch.chunks = 1;
        }
        tracing::info!(
            bytes = scratch.output_bytes,
            groups = scratch.max_groups,
            passes = scratch.chunks,
            "Polaris mesh scratch ready"
        );
        Some(scratch)
    }

    #[cfg(test)]
    pub(crate) fn set_test_pair_output(&self, second: ID3D12Resource) {
        assert!(self.second.set(Some(second)).is_ok());
    }

    /// Keep a second output only when an eligible pair actually arrives.
    /// If either draw needs multiple passes, replay both serially in order.
    pub(crate) fn pair_output(&self) -> Option<&ID3D12Resource> {
        if self.chunks != 1 {
            return None;
        }
        self.second.get_or_init(|| {
            host()?.uav_buffer(Pool::Bind, u64::from(self.output_bytes))
        }).as_ref()
    }

    pub(crate) fn with_buffers(
        device: &ID3D12Device,
        output: ID3D12Resource,
        indirect: ID3D12Resource,
    ) -> Option<Self> {
        // SAFETY: scratch owns both buffers for its lifetime.
        let output_bytes = u32::try_from(unsafe { output.GetDesc() }.Width).ok()?;
        if unsafe { indirect.GetDesc() }.Width < 2 * ARG_BYTES {
            return None;
        }
        Some(Self {
            time_passes: std::env::var("JAXE_POLARIS_TIMES").as_deref() == Ok("1")
                && crate::cardzones::draws_by_pipeline(),
            second: OnceLock::new(),
            output_bytes,
            max_groups: MAX_GROUPS,
            chunks: 1,
            output,
            indirect,
            prep: create_prep_pipeline(device)?,
            dispatch: create_command_signature(
                device,
                D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH,
                12,
            )?,
            draw: create_command_signature(device, D3D12_INDIRECT_ARGUMENT_TYPE_DRAW, 16)?,
        })
    }

    pub fn get() -> Option<&'static Self> {
        static SCRATCH: OnceLock<Option<Scratch>> = OnceLock::new();
        SCRATCH.get_or_init(|| Self::new(host()?)).as_ref()
    }
    pub fn capacity(&self, bytes: u32) -> u32 {
        self.output_bytes.checked_div(bytes).unwrap_or(0).min(self.max_groups)
    }
}
pub(crate) fn safe_indirect_count(available: u64, stride: u32, max: u32, offset: u32) -> u32 {
    if stride < 4 || stride % 4 != 0 || available < 4 || offset % 4 != 0 {
        return 0;
    }
    let stride = u64::from(stride);
    let last = u64::from(u32::MAX) - 3;
    let offset = u64::from(offset);
    if offset > last {
        return 0;
    }
    u64::from(max.min(4096))
        .min(1 + (available - 4) / stride)
        .min(1 + (last - offset) / stride) as u32
}
const PREP_SOURCE: &str = r#"
cbuffer PrepArgs : register(b0) {
    uint max_cmds;
    uint stride_bytes;
    uint group_cap;
    uint max_primitives;
    uint args_offset;
    uint count_offset;
    uint has_count_buf;
    uint extra_chunks;
};

ByteAddressBuffer args_buf  : register(t0);
ByteAddressBuffer count_buf : register(t1);
RWByteAddressBuffer out_ind : register(u0);

// A single dispatch prepares every chunk. Completely overwrite even
// unused commands, since the scratch is reused across calls.
void commands(uint total) {
    for (uint i = 0; i <= extra_chunks; ++i) {
        uint n = min(total, group_cap);
        out_ind.Store3(i * 32, uint3(n, 1, 1));
        out_ind.Store4(i * 32 + 16, uint4(n * max_primitives * 3, 1, 0, 0));
        total -= n;
    }
}

[numthreads(1, 1, 1)]
void main() {
    // The single-record path adds the chunk base in the mesh CS.
    if (max_cmds == 1u && has_count_buf == 0u) {
        uint gx = args_buf.Load(args_offset);
        commands(gx <= 65535u ? gx : 0u);
        return;
    }
    uint num_cmds = min(max_cmds, 4096u);
    if (has_count_buf != 0) {
        num_cmds = min(num_cmds, count_buf.Load(count_offset));
    }
    uint limit = group_cap * (extra_chunks + 1);
    uint map_offset = 32 * (extra_chunks + 1);
    uint emitted = 0;
    for (uint i = 0; i < num_cmds && emitted < limit; ++i) {
        // Only X is supplied. Unfilled records can contain garbage.
        uint gx = args_buf.Load(args_offset + i * stride_bytes);
        if (gx == 0 || gx > 65535u) continue;
        // A record can straddle chunks. Only a new record resets g.
        for (uint g = 0; g < gx && emitted < limit; ++g) {
            out_ind.Store(map_offset + emitted * 4, g);
            emitted++;
        }
    }
    commands(emitted);
}
"#;
pub(crate) fn create_prep_pipeline(
    device: &ID3D12Device,
) -> Option<(ID3D12RootSignature, ID3D12PipelineState)> {
    let params = [
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Constants: D3D12_ROOT_CONSTANTS {
                    ShaderRegister: 0,
                    RegisterSpace: 0,
                    Num32BitValues: 8,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_SRV,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Descriptor: D3D12_ROOT_DESCRIPTOR {
                    ShaderRegister: 0,
                    RegisterSpace: 0,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_SRV,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Descriptor: D3D12_ROOT_DESCRIPTOR {
                    ShaderRegister: 1,
                    RegisterSpace: 0,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_UAV,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Descriptor: D3D12_ROOT_DESCRIPTOR {
                    ShaderRegister: 0,
                    RegisterSpace: 0,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
    ];

    let root_desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: params.len() as u32,
        pParameters: params.as_ptr(),
        ..Default::default()
    };
    let mut sig_blob = None;
    let mut err_blob = None;
    // SAFETY: valid root signature descriptor.
    let ser = unsafe {
        D3D12SerializeRootSignature(
            &root_desc,
            D3D_ROOT_SIGNATURE_VERSION_1_0,
            &mut sig_blob,
            Some(&mut err_blob),
        )
    };
    if let Err(e) = ser {
        tracing::warn!(error = %e, "mesh_emu prep root signature serialization failed");
        return None;
    }
    let sig_blob = sig_blob?;
    // SAFETY: `sig_blob` is a valid serialized root signature.
    let sig_slice = unsafe {
        std::slice::from_raw_parts(
            sig_blob.GetBufferPointer().cast::<u8>(),
            sig_blob.GetBufferSize(),
        )
    };
    let root: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, sig_slice) }.ok()?;

    let mut code = None;
    let mut compile_err = None;
    // SAFETY: `PREP_SOURCE` is valid UTF-8 HLSL.
    let hr = unsafe {
        D3DCompile(
            PREP_SOURCE.as_ptr().cast(),
            PREP_SOURCE.len(),
            s!("mesh_emu_prep"),
            None,
            None,
            s!("main"),
            s!("cs_5_1"),
            0,
            0,
            &mut code,
            Some(&mut compile_err),
        )
    };
    if let Err(e) = hr {
        let msg = compile_err.map(|b| unsafe {
            std::str::from_utf8(std::slice::from_raw_parts(
                b.GetBufferPointer().cast::<u8>(),
                b.GetBufferSize(),
            ))
            .unwrap_or("")
            .to_string()
        });
        tracing::warn!(error = %e, ?msg, "mesh_emu prep CS compilation failed");
        return None;
    }
    let code = code?;
    let pso_desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        pRootSignature: unsafe { std::mem::transmute_copy(&root) },
        CS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: unsafe { code.GetBufferPointer() },
            BytecodeLength: unsafe { code.GetBufferSize() },
        },
        ..Default::default()
    };
    let pso: ID3D12PipelineState = unsafe { device.CreateComputePipelineState(&pso_desc) }.ok()?;

    Some((root, pso))
}

fn create_command_signature(
    device: &ID3D12Device,
    arg_type: D3D12_INDIRECT_ARGUMENT_TYPE,
    stride: u32,
) -> Option<ID3D12CommandSignature> {
    let arg = D3D12_INDIRECT_ARGUMENT_DESC {
        Type: arg_type,
        ..Default::default()
    };
    let desc = D3D12_COMMAND_SIGNATURE_DESC {
        ByteStride: stride,
        NumArgumentDescs: 1,
        pArgumentDescs: &arg,
        NodeMask: 0,
    };
    let mut sig: Option<ID3D12CommandSignature> = None;
    // SAFETY: `desc` has 1 non-root-constant indirect argument, so root signature is null.
    unsafe { device.CreateCommandSignature(&desc, None::<&ID3D12RootSignature>, &mut sig) }.ok()?;
    sig
}

#[test]
#[ignore = "isolated forced legacy D3D12 device with the default Polaris settings"]
fn polaris_defaults_enable_full_dispatch_and_lazy_pairing() {
    let h = host().unwrap();
    assert!(crate::barriers::legacy::enabled());
    assert_eq!(pairs::mode(), pairs::Mode::Execute);
    let s = Scratch::get().unwrap();
    assert_eq!(s.capacity(8192), 8192);
    assert_eq!(s.chunks, 1);
    assert!(s.second.get().is_none());
    let second = s.pair_output().expect("second output on demand");
    // SAFETY: both resources belong to process-lifetime scratch.
    unsafe {
        assert_ne!(second.GetGPUVirtualAddress(), s.output.GetGPUVirtualAddress());
        assert_eq!(second.GetDesc().Width, s.output.GetDesc().Width);
    }
    assert_eq!(h.log_messages(), None);
}
