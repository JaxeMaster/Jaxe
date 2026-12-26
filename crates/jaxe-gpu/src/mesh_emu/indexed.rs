//! Optional RX 5000 unpack pass. Reuse shared vertices only when all
//! interpolants are vertex data. Cull a whole triangle before indexing.
use super::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_UINT;

pub(crate) struct Indexed {
    pub buffer: ID3D12Resource,
    bytes: u32,
    pipeline: (ID3D12RootSignature, ID3D12PipelineState),
    pub draw: ID3D12CommandSignature,
}

impl Indexed {
    pub(super) fn new(h: &Host, bytes: u32) -> Option<Self> {
        Some(Self {
            buffer: h.uav_buffer(Pool::Bind, u64::from(bytes))?,
            bytes,
            pipeline: create_mesh_pipeline(&h.device, SOURCE)?,
            draw: create_command_signature(
                &h.device,
                D3D12_INDIRECT_ARGUMENT_TYPE_DRAW_INDEXED,
                20,
            )?,
        })
    }

    pub fn capacity(&self, primitives: u32) -> u32 {
        (self.bytes / 12).checked_div(primitives).unwrap_or(0)
    }

    /// The caller transitions output to non-pixel SRV and the index buffer
    /// to UAV together, and owns the list and scratch through the draw.
    pub unsafe fn record(
        &self,
        list: &ID3D12GraphicsCommandList,
        s: &Scratch,
        info: &jaxe_shader::emit::MeshEmu,
        count: u32,
        at: Option<u64>,
    ) {
        use crate::host::transition;
        let position = info
            .vertex_outputs
            .iter()
            .find(|o| o.kind == 3 && o.cols == 4)
            .map_or(u32::MAX, |o| {
                info.vertex_offset_bytes() + 4 * o.dword_offset
            });
        let args = [
            info.group_bytes(),
            info.max_primitives,
            info.max_vertices,
            info.vertex_stride_bytes(),
            position,
            0,
            0,
            0,
        ];
        let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        let ia = D3D12_RESOURCE_STATE_INDEX_BUFFER;
        // SAFETY: process-owned resources, one dispatch per mesh group.
        unsafe {
            let buffer = self.buffer.GetGPUVirtualAddress();
            list.SetComputeRootSignature(&self.pipeline.0);
            list.SetPipelineState(&self.pipeline.1);
            list.SetComputeRoot32BitConstants(0, 8, args.as_ptr().cast(), 0);
            list.SetComputeRootShaderResourceView(1, s.output.GetGPUVirtualAddress());
            list.SetComputeRootUnorderedAccessView(3, buffer);
            if let Some(at) = at {
                s.execute(list, &s.dispatch, at);
            } else {
                list.Dispatch(count, 1, 1);
            }
            list.ResourceBarrier(&[transition(&self.buffer, uav, ia)]);
            list.IASetIndexBuffer(Some(&D3D12_INDEX_BUFFER_VIEW {
                BufferLocation: buffer,
                SizeInBytes: self.bytes,
                Format: DXGI_FORMAT_R32_UINT,
            }));
        }
    }
}

pub(crate) const SOURCE: &str = r#"
cbuffer Layout : register(b0) {
    uint group_bytes, prims, vertices, stride_bytes, pos;
};
ByteAddressBuffer mesh : register(t0);
RWByteAddressBuffer indices : register(u0);

[numthreads(64, 1, 1)]
void main(uint3 group : SV_GroupID, uint lane : SV_GroupIndex) {
    uint base = group.x * group_bytes;
    for (uint p = lane; p < prims; p += 64) {
        uint word = mesh.Load(base + 4 * p);
        uint3 vid = (word >> uint3(0, 10, 20)) & 511;
        bool valid = (word & 0x80000000u) == 0 && all(vid < vertices);
        if (valid && pos != 0xffffffffu) {
            [unroll] for (uint i = 0; i < 3; ++i) {
                uint4 bits = mesh.Load4(base + pos + vid[i] * stride_bytes);
                valid = valid && all((bits & 0x7f800000u) != 0x7f800000u);
            }
        }
        // Sentinel routes to the same finite off-screen VS output as the serial path.
        indices.Store3((group.x * prims + p) * 12,
            valid ? group.x * vertices + vid : uint3(0x7fffffffu, 0x7fffffffu, 0x7fffffffu));
    }
}
"#;
