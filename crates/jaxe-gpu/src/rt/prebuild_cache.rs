//! One Ready device per process. Cache sizing only, never build results or GPU addresses.
use super::*;
use jaxe_shader::emit::rdna4;
use std::cell::RefCell;
use std::collections::HashMap;

type Info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO;
type Inputs = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS;
type Geometry = D3D12_RAYTRACING_GEOMETRY_DESC;

#[derive(Default)]
struct Sizes {
    shapes: HashMap<Vec<u64>, Info>,
    key: Vec<u64>,
}

thread_local! { static LOCAL: RefCell<Sizes> = RefCell::default(); }

impl Sizes {
    // host_inputs uses arrays only. For DXR prebuild the actual addresses are
    // irrelevant, but null and non-null inputs have different meanings.
    fn key(&mut self, i: &Inputs, descs: &[Geometry]) -> bool {
        if i.DescsLayout != D3D12_ELEMENTS_LAYOUT_ARRAY {
            return false;
        }
        let key = &mut self.key;
        key.clear();
        key.extend([i.Type.0 as u64, i.Flags.0 as u64, i.NumDescs as u64]);
        if i.Type == D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL {
            // SAFETY: This is the TLAS member selected by host_inputs.
            key.push(u64::from(unsafe { i.Anonymous.InstanceDescs } != 0));
            return true;
        }
        if i.Type != D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL
            || descs.len() != i.NumDescs as usize
            || descs.len() > 256
        {
            return false;
        }
        for d in descs {
            if d.Type != D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES {
                return false;
            }
            // SAFETY: Type checked above.
            let t = unsafe { d.Anonymous.Triangles };
            key.extend([
                d.Flags.0 as u64,
                t.VertexFormat.0 as u64,
                t.VertexCount as u64,
                t.VertexBuffer.StrideInBytes,
                t.IndexFormat.0 as u64,
                t.IndexCount as u64,
                u64::from(t.Transform3x4 != 0),
                u64::from(t.VertexBuffer.StartAddress != 0),
                u64::from(t.IndexBuffer != 0),
            ]);
        }
        true
    }

    fn get(&mut self, i: &Inputs, descs: &[Geometry], query: impl FnOnce() -> Info) -> Info {
        if !self.key(i, descs) {
            return query();
        }
        if let Some(size) = self.shapes.get(&self.key) {
            return *size;
        }
        let size = query();
        if size.ResultDataMaxSizeInBytes != 0 {
            if self.shapes.len() >= 128 {
                self.shapes.clear();
            }
            self.shapes.insert(self.key.clone(), size);
        }
        size
    }
}

pub(super) fn sizes(ready: &Ready, i: &Inputs, descs: &[Geometry]) -> Info {
    let query = || {
        let mut info = Info::default();
        // SAFETY: Both callers keep the host_inputs array live through this call.
        unsafe {
            ready
                .device
                .GetRaytracingAccelerationStructurePrebuildInfo(i, &mut info)
        };
        info
    };
    if !rdna4::enabled(rdna4::PREBUILD) {
        return query();
    }
    LOCAL.with(|cell| match cell.try_borrow_mut() {
        Ok(mut cache) => cache.get(i, descs, query),
        Err(_) => query(),
    })
}

#[test]
fn prebuild_reuses_shapes_but_respects_presence_flags_and_stride() {
    let mut c = Sizes::default();
    let mut d = Geometry::default();
    d.Type = D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES;
    d.Anonymous.Triangles.VertexBuffer.StartAddress = 256;
    let calls = std::cell::Cell::new(0);
    let query = || {
        calls.set(calls.get() + 1);
        Info {
            ResultDataMaxSizeInBytes: 4096,
            ..Info::default()
        }
    };
    for (n, addr, stride, flags) in [
        (1, 256, 12, 0),
        (1, 512, 12, 0),
        (2, 0, 12, 0),
        (3, 0, 16, 0),
        (4, 0, 16, 1),
    ] {
        d.Anonymous.Triangles.VertexBuffer.StartAddress = addr;
        d.Anonymous.Triangles.VertexBuffer.StrideInBytes = stride;
        d.Flags = D3D12_RAYTRACING_GEOMETRY_FLAGS(flags);
        let descs = [d];
        c.get(&host_inputs(false, 0, 1, &descs, 0), &descs, query);
        assert_eq!(calls.get(), n);
    }
    for (n, count, ptr) in [(5, 10, 1), (5, 10, 2), (6, 11, 2), (7, 11, 0)] {
        c.get(&host_inputs(true, 0, count, &[], ptr), &[], query);
        assert_eq!(calls.get(), n);
    }
    assert_eq!(c.shapes.len(), 7);
}

#[test]
#[ignore = "isolated native RDNA4 with JAXE_RDNA4=prebuild"]
fn rdna4_cached_sizes_match_all_three_driver_fields() {
    let ready = make_ready().unwrap();
    assert!(rdna4::enabled(rdna4::PREBUILD));
    // SAFETY: this is a live nonzero buffer. Prebuild only inspects presence.
    let address = unsafe { ready.empty.GetGPUVirtualAddress() };
    let mut d = Geometry::default();
    d.Type = D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES;
    d.Anonymous.Triangles.VertexFormat =
        windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32G32B32_FLOAT;
    d.Anonymous.Triangles.VertexBuffer.StartAddress = address;
    d.Anonymous.Triangles.VertexBuffer.StrideInBytes = 12;
    for top in [true, false] {
        for count in [3, 300, 3] {
            d.Anonymous.Triangles.VertexCount = count;
            let descs = [d];
            let i = host_inputs(top, ALLOW_UPDATE, count, &descs, address);
            let mut reference = Info::default();
            // SAFETY: descriptions and device live through the call.
            unsafe {
                ready
                    .device
                    .GetRaytracingAccelerationStructurePrebuildInfo(&i, &mut reference)
            };
            assert_ne!(reference.ResultDataMaxSizeInBytes, 0);
            let cached = sizes(&ready, &i, &descs);
            assert_eq!(
                cached.ResultDataMaxSizeInBytes,
                reference.ResultDataMaxSizeInBytes
            );
            assert_eq!(
                cached.ScratchDataSizeInBytes,
                reference.ScratchDataSizeInBytes
            );
            assert_eq!(
                cached.UpdateScratchDataSizeInBytes,
                reference.UpdateScratchDataSizeInBytes
            );
        }
    }
    LOCAL.with(|cell| assert_eq!(cell.borrow().shapes.len(), 4));
}
