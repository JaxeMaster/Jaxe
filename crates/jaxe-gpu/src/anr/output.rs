//! ANR's Vulkan bridge cannot mirror the RGB9E5 target used by FidelityFX.
//! Keep that target intact for FSR and the title. Convert only ANR output.
use super::*;
use crate::{
    barriers,
    host::transition,
    reflection::{self, convert},
};

const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_ALL_SHADER_RESOURCE;
const WRITE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
const SOURCE: &str = include_str!("output.hlsl");

#[derive(Default)]
pub(super) struct Pool {
    size: [u32; 2],
    textures: Vec<Arc<ID3D12Resource>>,
}

pub(super) struct Target {
    pub texture: Arc<ID3D12Resource>,
    shader: &'static reflection::Pass,
    heap: ID3D12DescriptorHeap,
    table: D3D12_GPU_DESCRIPTOR_HANDLE,
    size: [u32; 2],
}

impl Pool {
    // Reserve all resources before calling the SDK. No fallible allocation
    // may stand between a successful evaluation and the final output.
    pub fn prepare(
        &mut self,
        before: &HostList,
        after: &HostList,
        out: &ID3D12Resource,
        size: [u32; 2],
    ) -> Option<Target> {
        let device = &crate::host::host()?.device;
        static SHADER: OnceLock<Option<reflection::Pass>> = OnceLock::new();
        let shader = SHADER
            .get_or_init(|| {
                reflection::build(device, SOURCE)
                    .map_err(|why| tracing::warn!(%why, "ANR HDR output conversion unavailable"))
                    .ok()
            })
            .as_ref()?;
        if self.size != size {
            self.textures.clear();
            self.size = size;
        }
        let texture = if let Some(t) = self.textures.iter().find(|t| Arc::strong_count(t) == 1) {
            t.clone()
        } else {
            if self.textures.len() >= 6 {
                return None;
            }
            let t = Arc::new(
                convert::create_texture(device, size, DXGI_FORMAT_R16G16B16A16_FLOAT).ok()?,
            );
            self.textures.push(t.clone());
            t
        };
        let (heap, slot) = convert::views_slot(after, device).ok()?;
        // SAFETY: two typed, single-slice textures. The final list owns
        // the slot until its commands and the preceding SDK list retire.
        let table = unsafe {
            let step = device
                .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
                as usize;
            let offset = convert::slot_offset(slot, step);
            let mut cpu = heap.GetCPUDescriptorHandleForHeapStart();
            let mut gpu = heap.GetGPUDescriptorHandleForHeapStart();
            cpu.ptr += offset;
            gpu.ptr += offset as u64;
            device.CreateShaderResourceView(texture.as_ref(), None, cpu);
            cpu.ptr += step;
            device.CreateUnorderedAccessView(out, None::<&ID3D12Resource>, None, cpu);
            before
                .list
                .ResourceBarrier(&[transition(&texture, READ, WRITE)]);
            gpu
        };
        Some(Target {
            texture,
            shader,
            heap,
            table,
            size,
        })
    }
}

impl Target {
    pub fn finish(self, after: &HostList, success: bool) {
        let cmd = &after.list;
        after.note_gpu_work();
        // SAFETY: restore the intermediate on every path. On failure FSR
        // still owns the original UAV and never samples stale ANR output.
        unsafe {
            cmd.ResourceBarrier(&[transition(&self.texture, WRITE, READ)]);
            if success {
                cmd.SetDescriptorHeaps(&[Some(self.heap.clone())]);
                cmd.SetComputeRootSignature(&self.shader.root);
                cmd.SetPipelineState(&self.shader.pso);
                cmd.SetComputeRootDescriptorTable(0, self.table);
                cmd.Dispatch(self.size[0].div_ceil(8), self.size[1].div_ceil(8), 1);
                barriers::compute_uav_wait(after);
            }
        }
        after.hold(Box::new((self.texture, self.heap)));
    }
}

#[test]
#[ignore = "requires a D3D12 device supporting RGB9E5 UAV stores"]
fn anr_fp16_output_reaches_rgb9e5_including_the_partial_group() {
    use crate::hostmem;
    let host = crate::host::host().unwrap();
    let size = [9, 1];
    let packed = DXGI_FORMAT_R9G9B9E5_SHAREDEXP;
    let out = convert::create_texture(&host.device, size, packed).unwrap();
    let (upload, ptr) = host.upload_buffer(hostmem::Pool::Upload, 256).unwrap();
    let read = host.read_back_buffer(hostmem::Pool::ReadBack, 256).unwrap();
    let before = host.new_list().unwrap();
    let after = host.new_list().unwrap();
    before.note_gpu_work();
    let mut pool = Pool::default();
    let target = pool.prepare(&before, &after, &out, size).unwrap();
    // SAFETY: the aligned one-row footprints fit both buffers. The textures
    // live through synchronous execution and are copied in their copy states.
    unsafe {
        let row = |buffer: &ID3D12Resource, format| D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(buffer),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: format,
                        Width: size[0],
                        Height: 1,
                        Depth: 1,
                        RowPitch: 256,
                    },
                },
            },
        };
        let at = |texture: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(texture),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        // Half floats (1, 0.5, 0.25, 1), then a black pixel.
        let mut pixels = [[0x3c00u16, 0x3800, 0x3400, 0x3c00]; 9];
        pixels[1] = [0; 4];
        ptr.cast::<[[u16; 4]; 9]>().write_unaligned(pixels);
        upload.Unmap(0, None);
        let t = &target.texture;
        before.list.ResourceBarrier(&[
            transition(&out, READ, WRITE),
            transition(t, WRITE, D3D12_RESOURCE_STATE_COPY_DEST),
        ]);
        before.list.CopyTextureRegion(
            &at(t),
            0,
            0,
            0,
            &row(&upload, DXGI_FORMAT_R16G16B16A16_FLOAT),
            None,
        );
        before
            .list
            .ResourceBarrier(&[transition(t, D3D12_RESOURCE_STATE_COPY_DEST, WRITE)]);
        before.close();
        target.finish(&after, true);
        after
            .list
            .ResourceBarrier(&[transition(&out, WRITE, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        after
            .list
            .CopyTextureRegion(&row(&read, packed), 0, 0, 0, &at(&out), None);
        after.close();
        host.execute(&[&before, &after]);
        let mut data = std::ptr::null_mut();
        read.Map(0, None, Some(&mut data)).unwrap();
        let actual = data.cast::<[u32; 9]>().read_unaligned();
        read.Unmap(0, None);
        let mut expected = [(16u32 << 27) | (64 << 18) | (128 << 9) | 256; 9];
        expected[1] = 0;
        assert_eq!(actual, expected);
        assert_eq!(host.log_messages(), None);
        host.device.GetDeviceRemovedReason().unwrap();
    }
}
