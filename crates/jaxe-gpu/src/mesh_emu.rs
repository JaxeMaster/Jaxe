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
    pub paired: bool,
    pub output: ID3D12Resource,
    pub indirect: ID3D12Resource,
    pub prep: (ID3D12RootSignature, ID3D12PipelineState),
    pub dispatch: ID3D12CommandSignature,
    pub draw: ID3D12CommandSignature,
}
const BYTES: u32 = 32 << 20;
// Dispatch at 0, draw at 16, followed by one u32 local group ID per
// emitted group. Both consumers only read this buffer after preparation.
pub(crate) const MAP_OFFSET: u64 = 32;
const MAX_GROUPS: u32 = 4096;
impl Scratch {
    fn new(h: &Host) -> Option<Self> {
        // Keep the full serial capacity in each half. Allocation failure
        // leaves both direct and indirect work on the original path.
        let pair = (pairs::mode() == pairs::Mode::Execute)
            .then(|| h.uav_buffer(Pool::Bind, u64::from(BYTES) * 2))
            .flatten();
        let output = pair.or_else(|| h.uav_buffer(Pool::Bind, u64::from(BYTES)))?;
        let indirect = h.uav_buffer(Pool::Bind, MAP_OFFSET + u64::from(MAX_GROUPS) * 4)?;
        Self::with_buffers(&h.device, output, indirect)
    }

    pub(crate) fn with_buffers(
        device: &ID3D12Device,
        output: ID3D12Resource,
        indirect: ID3D12Resource,
    ) -> Option<Self> {
        // SAFETY: the two live buffers are owned by the scratch object.
        let paired = unsafe {
            output.GetDesc().Width >= u64::from(BYTES) * 2 && indirect.GetDesc().Width >= 64
        };
        Some(Self {
            time_passes: std::env::var("JAXE_POLARIS_TIMES").as_deref() == Ok("1")
                && crate::cardzones::draws_by_pipeline(),
            paired,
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
        BYTES.checked_div(bytes).unwrap_or(0).min(MAX_GROUPS)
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
    uint dispatch_arg_offset;
};

ByteAddressBuffer args_buf  : register(t0);
ByteAddressBuffer count_buf : register(t1);
RWByteAddressBuffer out_ind : register(u0);

[numthreads(1, 1, 1)]
void main() {
    // Fast path for single-record indirect mesh dispatches without a count
    // buffer (nearly 100% of GTA VI's indirect mesh draws): no loop and no
    // slot map writes. The mesh CS uses local_group directly (base_group = 0).
    if (max_cmds == 1u && has_count_buf == 0u) {
        uint gx = args_buf.Load(args_offset + dispatch_arg_offset);
        uint emitted = (gx > 0u && gx <= 65535u) ? min(gx, group_cap) : 0u;
        out_ind.Store3(0, uint3(emitted, 1, 1));
        out_ind.Store4(16, uint4(emitted * max_primitives * 3, 1, 0, 0));
        return;
    }
    uint num_cmds = min(max_cmds, 4096u);
    if (has_count_buf != 0) {
        uint c = count_buf.Load(count_offset);
        if (c < num_cmds) num_cmds = c;
    }
    uint emitted = 0;
    for (uint i = 0; i < num_cmds && emitted < group_cap; ++i) {
        uint base = args_offset + i * stride_bytes + dispatch_arg_offset;
        // The console supplies only X for indirect mesh dispatches; unfilled
        // slots can hold X > 65535 (see indirect.rs).
        uint gx = args_buf.Load(base);
        if (gx == 0 || gx > 65535u) continue;
        for (uint g = 0; g < gx && emitted < group_cap; ++g) {
            out_ind.Store(32 + emitted * 4, g);
            emitted++;
        }
    }
    out_ind.Store3(0, uint3(emitted, 1, 1));
    out_ind.Store4(16, uint4(emitted * max_primitives * 3, 1, 0, 0));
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
