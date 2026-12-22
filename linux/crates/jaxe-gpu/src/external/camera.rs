use super::{constants, upscaler_dispatches, words};
use crate::vk::ffi::VkImage;
use std::sync::Mutex;

type Pose = [[f32; 3]; 4];

struct View {
    sequence: u64,
    depth: [VkImage; 2],
    motion: VkImage,
    vertical_scale: f32,
    jitter_ndc: [f32; 2],
    pose: Pose,
    look: Option<jaxe_win32::look::Origin>,
}

static VIEW: Mutex<Option<View>> = Mutex::new(None);

fn read(table: u32) -> Option<(Pose, f32, [f32; 2])> {
    let data = words::<52>(constants(table, 9)?)?.map(f32::from_bits);
    if !data.iter().all(|v| v.is_finite())
        || data[12..16] != [0.0, 0.0, 0.0, 1.0]
        || data[16] <= 0.0
        || data[21] <= 0.0
        || data[27] != -1.0
        || data[51] != 1.0
    {
        return None;
    }
    let [right, up, back] = [0, 1, 2].map(|i| [data[i], data[4 + i], data[8 + i]]);
    for (axis, inverse) in [right, up, back].iter().zip(data[32..44].as_chunks::<4>().0) {
        if (axis.iter().map(|v| v * v).sum::<f32>() - 1.0).abs() > 0.001
            || axis.iter().zip(inverse).any(|(a, b)| (a - b).abs() > 0.001)
        {
            return None;
        }
    }
    let direction = [
        up[1] * right[2] - up[2] * right[1],
        up[2] * right[0] - up[0] * right[2],
        up[0] * right[1] - up[1] * right[0],
    ];
    if direction
        .iter()
        .zip(back)
        .any(|(a, b)| (a + b).abs() > 0.001)
    {
        return None;
    }
    let position = [-data[48], -data[49], -data[50]];
    Some((
        [position, up, right, back.map(|v| -v)],
        data[21],
        [-data[24], data[25]],
    ))
}

pub(crate) fn observe(table: u32, depth: [VkImage; 2], motion: VkImage) {
    let sequence = upscaler_dispatches();
    let mut view = VIEW.lock().unwrap_or_else(|e| e.into_inner());
    if view
        .as_ref()
        .is_some_and(|v| v.sequence == sequence && v.depth == depth && v.motion == motion)
    {
        return;
    }
    if let Some((pose, vertical_scale, jitter_ndc)) = read(table) {
        *view = Some(View {
            sequence,
            depth,
            motion,
            vertical_scale,
            jitter_ndc,
            pose,
            look: jaxe_win32::look::origin(),
        });
    }
}

pub fn take(
    depth: VkImage,
    motion: VkImage,
    render: [u32; 2],
    jitter: [f32; 2],
    fov: f32,
) -> Option<(Pose, Option<jaxe_win32::look::Origin>)> {
    let v = VIEW.lock().unwrap_or_else(|e| e.into_inner()).take()?;
    (v.sequence == upscaler_dispatches()
        && depth != 0
        && v.depth.contains(&depth)
        && motion != 0
        && v.motion == motion
        && (0..2).all(|i| (v.jitter_ndc[i] * render[i] as f32 * 0.5 - jitter[i]).abs() < 0.001)
        && (v.vertical_scale * (0.5 * fov).tan() - 1.0).abs() < 0.001)
        .then_some((v.pose, v.look))
}
