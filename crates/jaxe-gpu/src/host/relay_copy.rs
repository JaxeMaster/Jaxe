//! A buffer-only COPY queue owned by the landing thread. Independent of
//! the texture streaming queue and its admission budget.
use super::*;

pub(super) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::automatic(&ON, "JAXE_RELAY_COPY_QUEUE") && !crate::queues::one()
}

pub(super) struct Lane {
    queue: ID3D12CommandQueue,
    ready: ID3D12Fence,
}

impl Lane {
    pub(super) fn new(host: &Host) -> Option<(Self, Prelude)> {
        if !enabled() {
            return None;
        }
        let list = host.own_pair_for(D3D12_COMMAND_LIST_TYPE_COPY)?;
        // SAFETY: the queue, matching allocator/list and fence are private.
        unsafe {
            let queue = host
                .device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_COPY,
                    ..Default::default()
                })
                .ok()?;
            let ready = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).ok()?;
            Some((Self { queue, ready }, list))
        }
    }

    // SAFETY: caller serializes the handoff against all title writers and
    // retains resources until done. Only buffers decaying to COMMON between
    // executes may cross here. A failed submission cannot be retried.
    pub(super) unsafe fn execute(
        &self,
        graphics: &ID3D12CommandQueue,
        lists: &[Option<ID3D12CommandList>],
        done: &ID3D12Fence,
        value: u64,
    ) -> windows::core::Result<()> {
        unsafe {
            graphics.Signal(&self.ready, value)?;
            self.queue.Wait(&self.ready, value)?;
            crate::paging::execute(&self.queue, lists);
            self.queue.Signal(done, value)?;
            graphics.Wait(done, value)
        }
    }
}

#[test]
#[ignore = "isolated D3D12 device with separate graphics and copy queues"]
fn relay_copy_reads_between_two_graphics_writes() {
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    let h = host().unwrap();
    let f = h.make_relay_fetch().unwrap();
    let lane = f.copy.as_ref().unwrap();
    let graphics = &h.queues[crate::queues::GRAPHICS];
    const SIZE: u64 = 65536;
    let (src, ptr) = h.upload_buffer(Pool::Upload, 2 * SIZE).unwrap();
    let middle = h.uav_buffer(Pool::Copies, SIZE).unwrap();
    let (back, data) = h.shared_buffer(Pool::ReadBack, SIZE).unwrap();
    let (tail, last) = h.shared_buffer(Pool::ReadBack, SIZE).unwrap();
    let before = h.own_pair().unwrap();
    let after = h.own_pair().unwrap();
    let read = h.own_pair().unwrap();
    // SAFETY: isolated device. All allocations and allocators live past
    // the final graphics fence, including the intervening COPY work.
    unsafe {
        ptr.write_bytes(17, SIZE as usize);
        ptr.add(SIZE as usize).write_bytes(95, SIZE as usize);
        src.Unmap(0, None);
        for (pair, dst, from, offset) in [
            (&before, &middle, &src, 0),
            (&f.list, &back, &middle, 0),
            (&after, &middle, &src, SIZE),
            (&read, &tail, &middle, 0),
        ] {
            pair.0.Reset().unwrap();
            pair.1.Reset(&pair.0, None).unwrap();
            pair.1.CopyBufferRegion(dst, 0, from, offset, SIZE);
            pair.1.Close().unwrap();
        }
        let exec = |pair: &Prelude| [Some(pair.1.cast::<ID3D12CommandList>().unwrap())];
        crate::paging::execute(graphics, &exec(&before));
        lane.execute(graphics, &exec(&f.list), &f.fence, 1).unwrap();
        crate::paging::execute(graphics, &exec(&after));
        crate::paging::execute(graphics, &exec(&read));
        graphics.Signal(&f.fence, 2).unwrap();
        f.fence.SetEventOnCompletion(2, f.event).unwrap();
        assert_eq!(WaitForSingleObject(f.event, 10000), WAIT_OBJECT_0);
        CloseHandle(f.event).unwrap();
        h.device.GetDeviceRemovedReason().unwrap();
        for (ptr, byte) in [(data, 17), (last, 95)] {
            assert!(
                std::slice::from_raw_parts(ptr, SIZE as usize)
                    .iter()
                    .all(|&b| b == byte)
            );
        }
    }
}
