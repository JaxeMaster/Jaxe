use super::*;
use crate::descriptor::View;
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

#[test]
#[ignore = "isolated D3D12 debug device, JAXE_DRIVE_BENCH=1 JAXE_SMOKE_POLARIS=1 JAXE_D3D12_DEBUG=1"]
fn placed_alias_is_readable_after_copy_and_reuse() {
    let h = crate::host::host().expect("D3D12");
    let _: ID3D12InfoQueue = h.device.cast().expect("debug layer");
    // The title resource and placement registry live until process exit.
    let mem = Box::leak(vec![0u8; 2 << 20].into_boxed_slice());
    let addr = (mem.as_mut_ptr() as u64).next_multiple_of(65536);
    let d = ResourceDesc {
        dimension: 3,
        alignment: 0,
        width: 128,
        height: 128,
        depth_or_array_size: 1,
        mip_levels: 1,
        format: 28,
        sample_count: 1,
        sample_quality: 0,
        layout: 0,
        flags: 1,
    };
    let mut src = std::ptr::null();
    assert_eq!(
        create_at_address(
            std::ptr::null(),
            addr,
            &d,
            0,
            std::ptr::null(),
            &RESOURCE_IIDS[0],
            &mut src
        ),
        S_OK
    );
    // R32_FLOAT SRV over an RGBA8_UNORM target, same texel size.
    let words = [3, 0, 0, 0, 128, 0, 128, 65537, 41, 1, 0, 0, 0, 0];
    let mut desc = [0u32; 16];
    desc[0] = 41;
    desc[1] = 4;
    desc[2] = D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING;
    desc[4] = 1;
    desc[10] = addr as u32;
    desc[11] = (addr >> 32) as u32;
    let placed = View::Placed(false, words, desc);
    let Some(View::Shader(id, _)) = crate::descriptor::host::placed_texture(&placed) else {
        panic!("placed view")
    };
    let dst = id as This;
    assert_ne!(src, dst);
    assert_eq!(alias_of(dst), Some(src));
    let dest = host_copy(dst).unwrap();
    let source = host_copy(src).unwrap();
    assert_eq!(source.rest(), None);
    if !crate::barriers::legacy::enabled() {
        assert_eq!(dest.rest(), None);
        return;
    }
    for _ in 0..2 {
        let list = h.new_list_for(crate::allocators::DIRECT).unwrap();
        let dbg: ID3D12DebugCommandList = list.list.cast().unwrap();
        for i in 0..3 {
            if i == 2 {
                list.uses(src, &source, 4);
            }
            crate::draw::read_placed_srv(&list, &placed);
            // SAFETY: subresource zero belongs to the live single-mip texture.
            let ok = unsafe { dbg.AssertResourceState(&dest.texture, 0, 0xc0) }.as_bool();
            assert!(ok, "read {i}: {:?}", h.log_messages());
        }
        list.close();
        assert_eq!(h.log_messages(), None);
    }
    assert_eq!(dest.rest(), Some(0));
}
