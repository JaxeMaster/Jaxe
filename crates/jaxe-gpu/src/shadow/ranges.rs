//! Trim unchanged ends of staged, CPU-owned objects. A single copy preserves
//! queue ordering and bounds command count even for alternating dirty blocks.
//! Never compare against write-combined upload memory or a direct mapping.
use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

const LIMIT: usize = 96 << 20;
const BLOCK: usize = 256;
static RESERVED: AtomicUsize = AtomicUsize::new(0);

pub(super) struct History {
    images: Vec<u8>,
    valid: bool,
}

impl History {
    pub(super) fn new(len: u64) -> Option<Self> {
        if !(4096..=2 << 20).contains(&len) {
            return None;
        }
        let bytes = len as usize * 2;
        RESERVED
            .fetch_update(Relaxed, Relaxed, |n| {
                (n + bytes <= LIMIT).then_some(n + bytes)
            })
            .ok()?;
        let mut images = Vec::new();
        if images.try_reserve_exact(bytes).is_err() {
            RESERVED.fetch_sub(bytes, Relaxed);
            return None;
        }
        images.resize(bytes, 0);
        Some(Self {
            images,
            valid: false,
        })
    }

    pub(super) fn current(&self) -> &[u8] {
        &self.images[..self.images.len() / 2]
    }

    pub(super) fn stage(
        &mut self,
        upload: &mut [u8],
        read: impl FnOnce(&mut [u8]) -> bool,
    ) -> Range<usize> {
        let n = upload.len();
        let (old, next) = self.images.split_at_mut(n);
        let ok = read(next);
        if !ok {
            next.fill(0);
        }
        let range = if self.valid && ok {
            let mut chunks = old.chunks(BLOCK).zip(next.chunks(BLOCK)).enumerate();
            let Some((first, _)) = chunks.find(|(_, (a, b))| a != b) else {
                return 0..0;
            };
            let last = chunks.rfind(|(_, (a, b))| a != b).map_or(first, |(i, _)| i);
            first * BLOCK..n.min((last + 1) * BLOCK)
        } else {
            0..n
        };
        self.valid = ok;
        old[range.clone()].copy_from_slice(&next[range.clone()]);
        upload[range.clone()].copy_from_slice(&old[range.clone()]);
        range
    }
}

impl Drop for History {
    fn drop(&mut self) {
        RESERVED.fetch_sub(self.images.len(), Relaxed);
    }
}

#[test]
fn partial_copies_reconstruct_each_write_and_recover_after_a_failed_read() {
    let n = 8201;
    let mut h = History::new(n).unwrap();
    let mut gpu = vec![44; n as usize];
    let mut data = vec![7; gpu.len()];
    for (i, expected) in [
        0..8201,
        0..0,
        512..768,
        8192..8201,
        0..8201,
        0..8201,
        0..8201,
    ]
    .into_iter()
    .enumerate()
    {
        match i {
            2 => data[521] += 1,
            3 => data[8200] += 1,
            4 => {
                data[0] += 1;
                data[8192] += 1;
            }
            _ => {}
        }
        let mut upload = vec![255; gpu.len()];
        let range = h.stage(&mut upload, |dst| {
            dst.copy_from_slice(&data);
            i != 5
        });
        assert_eq!(range, expected);
        gpu[range.clone()].copy_from_slice(&upload[range]);
        if i == 5 {
            assert!(gpu.iter().all(|&b| b == 0));
        } else {
            assert_eq!(gpu, data);
        }
    }
    assert!(History::new(4095).is_none());
    assert!(History::new(u64::MAX).is_none());
}

#[test]
#[ignore = "isolated D3D12 staged uploads"]
fn queued_writes_copy_the_changed_offset_and_keep_the_rest_on_the_card() {
    use super::*;
    let host = host().unwrap();
    let mut data = vec![3u8; 8192];
    let object = crate::bufobj::Object::new(
        data.as_ptr() as usize,
        data.len(),
        0,
        0,
        crate::bufobj::Heap::Coherent,
        false,
        false,
    );
    let mut shadow = Shadow::uploaded_copy(object).unwrap();
    assert!(shadow.object_direct.is_none());
    shadow.history = Some(Box::new(Mutex::new(History::new(shadow.len).unwrap())));
    let shadow = Arc::new(shadow);
    owned_upload(&shadow, Upload::First);
    data[3100] = 77;
    owned_upload(&shadow, Upload::Written);
    owned_upload(&shadow, Upload::Written);
    {
        let q = OWNED_SENDS.lock().unwrap();
        assert_eq!(q.sends.len(), 2);
        assert_eq!((q.sends[1].at, q.sends[1].len), (3072, 256));
    }
    let list = host.new_list().unwrap();
    let output = host
        .read_back_buffer(crate::hostmem::Pool::Copies, shadow.len)
        .unwrap();
    list.note_gpu_work();
    // SAFETY: equal-sized live buffers held until the synchronous execute returns.
    unsafe {
        list.list
            .CopyBufferRegion(&output, 0, &shadow.buffer, 0, shadow.len);
    }
    list.close();
    host.execute(&[&list]);
    let mut ptr = std::ptr::null_mut();
    // SAFETY: the CPU reads the completed readback only while mapped.
    unsafe {
        output.Map(0, None, Some(&mut ptr)).unwrap();
        assert_eq!(
            std::slice::from_raw_parts(ptr.cast::<u8>(), data.len()),
            data
        );
        output.Unmap(0, None);
    }
}
