use super::{BoundAttachment, CommandList, NativeImageHandle, TwinSame, UNRESOLVED, clear_tests::target, rendering_targets};
use crate::vk::ffi::*;

fn attachment(image: VkImage, dxgi_format: u32, format: VkFormat) -> BoundAttachment {
    let mut att = target(image, image, 16, 16, 1, 1);
    att.dxgi_format = dxgi_format;
    att.format = format;
    att.native.as_mut().unwrap().format = format;
    att
}

fn lighting_pass() -> Box<CommandList> {
    let mut list = CommandList::new_boxed(0);
    list.dsv = Some(BoundAttachment {
        twin: attachment(2, 41, VK_FORMAT_R32_SFLOAT).native,
        stencil_twin: attachment(3, 62, VK_FORMAT_R8_UINT).native,
        ..attachment(1, 118, VK_FORMAT_D32_SFLOAT_S8_UINT)
    });
    list.rtvs[0] = Some(attachment(4, 10, VK_FORMAT_R16G16B16A16_SFLOAT));
    list.rtv_count = 1;
    list.targets = rendering_targets(&list.rtvs[..1], list.dsv);
    list
}

fn private_depth(_: u64, _: VkImage) -> Option<(NativeImageHandle, VkImageView)> {
    let depth = attachment(5, 40, VK_FORMAT_D32_SFLOAT);
    Some((depth.native?, depth.view))
}

#[test]
fn read_depth_survives_equal_draws_and_closes_before_an_incompatible_draw() {
    let mut list = lighting_pass();
    let combined = list.targets;
    list.graphics.resolved = 0;
    list.select_read_depth(|| true, private_depth);
    assert_eq!((list.targets.depth, list.targets.stencil), (VK_FORMAT_D32_SFLOAT, VK_FORMAT_UNDEFINED));
    assert!(list.read_depth.unwrap().stencil_twin.is_none());
    assert_eq!(list.graphics.resolved, UNRESOLVED);

    list.rendering = true;
    list.graphics.resolved = 1;
    list.select_read_depth(|| true, private_depth);
    assert!(list.rendering);
    assert_eq!(list.graphics.resolved, 1);

    list.select_read_depth(|| false, private_depth);
    assert!(!list.rendering);
    assert!(list.read_depth.is_none());
    assert_eq!(list.targets, combined);
    assert_eq!(list.graphics.resolved, UNRESOLVED);
}

#[test]
fn a_failed_read_depth_pipeline_retries_with_the_original_targets() {
    for rendering in [false, true] {
        let mut list = lighting_pass();
        let combined = list.targets;
        list.select_read_depth(|| true, private_depth);
        list.rendering = rendering;

        let mut attempts = Vec::new();
        let resolved = list.resolve_with_depth(|list| {
            attempts.push(list.targets.depth);
            list.targets == combined
        });

        assert!(resolved);
        assert_eq!(attempts, [VK_FORMAT_D32_SFLOAT, VK_FORMAT_D32_SFLOAT_S8_UINT]);
        assert!(!list.rendering);
        assert!(list.read_depth.is_none());
    }
}

#[test]
fn read_depth_skips_the_copy_when_the_combined_attachment_is_current() {
    let mut list = lighting_pass();
    list.twin_same = TwinSame::of(list.cmd, &list.dsv.unwrap());
    list.select_read_depth(|| true, private_depth);
    assert!(list.read_depth.is_none());
}

#[test]
fn read_depth_handles_native_d16_unorm_s8_uint_with_r16_unorm_twin() {
    let mut list = CommandList::new_boxed(0);
    list.dsv = Some(BoundAttachment {
        twin: attachment(2, 56, VK_FORMAT_R16_UNORM).native,
        stencil_twin: attachment(3, 62, VK_FORMAT_R8_UINT).native,
        ..attachment(1, 118, VK_FORMAT_D16_UNORM_S8_UINT)
    });
    list.rtvs[0] = Some(attachment(4, 10, VK_FORMAT_R16G16B16A16_SFLOAT));
    list.rtv_count = 1;
    list.targets = rendering_targets(&list.rtvs[..1], list.dsv);

    list.select_read_depth(|| true, |_, _| {
        let depth = attachment(5, 55, VK_FORMAT_D16_UNORM);
        Some((depth.native?, depth.view))
    });
    assert_eq!((list.targets.depth, list.targets.stencil), (VK_FORMAT_D16_UNORM, VK_FORMAT_UNDEFINED));
    assert_eq!(list.read_depth.unwrap().dxgi_format, 55);
    assert!(list.read_depth.unwrap().stencil_twin.is_none());
}
