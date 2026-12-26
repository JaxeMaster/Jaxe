//! Honor the loading producer's existing slot wait before making another batch.

/// # Safety
/// The image must be mapped and no title thread may have started.
pub(crate) unsafe fn install(hash: &str, image: &jaxe_loader::LoadedImage) {
    let Some(hook) = jaxe_game::hooks::hooks(hash).and_then(|h| h.loading_stream.as_ref()) else {
        return;
    };
    let (Ok(at), Ok(_), Ok(wait), Ok(cleanup), Ok(_)) = (
        image.code_address(hook.wait_site),
        image.code_address(hook.wait_site + hook.wait_code.len() as u32 - 1),
        image.code_address(hook.wait),
        image.code_address(hook.cleanup),
        image.code_address(hook.cleanup + hook.cleanup_code.len() as u32 - 1),
    ) else {
        tracing::warn!("hook: loading stream wait outside title code");
        return;
    };
    // SAFETY: mapped code in this known build, checked above.
    if unsafe { std::slice::from_raw_parts(cleanup as *const u8, hook.cleanup_code.len()) }
        != hook.cleanup_code
    {
        tracing::warn!("hook: loading stream cleanup differs from the supported build");
        return;
    }
    let stub = wait_stub(wait);
    let tail = failed_wait_branch(at, cleanup);
    // SAFETY: the matched block has no interior branch targets. The stub
    // preserves the original wait's ABI and shadow space. On failure it
    // branches from title code to the verified epilogue, restoring its frame.
    match unsafe { jaxe_loader::call_stub_with_tail(at, &hook.wait_code, &stub, &tail) } {
        Ok(()) => tracing::info!("hook: loading stream defers batches after a failed slot wait"),
        Err(e) => tracing::warn!("hook: leaving the loading stream unchanged: {e}"),
    }
}

// Keep each call paired with its own return. The title-side conditional
// branch skips batch creation on failure. Negative indices have no slot.
fn wait_stub(wait: usize) -> Vec<u8> {
    let mut code = vec![
        0x85, 0xC9, // test ecx, ecx (stream index)
        0x78, 0x15, // js unregistered
        0x48, 0x83, 0xEC, 0x28, // Win64 shadow space and call alignment
        0x48, 0xB8, // mov rax, wait
    ];
    code.extend_from_slice(&(wait as u64).to_le_bytes());
    code.extend_from_slice(&[
        0xFF, 0xD0, // call rax
        0x48, 0x83, 0xC4, 0x28, // restore stack
        0xC3, // ret to the title-side branch
        0xB0, 0x01, // unregistered: mov al, 1, continue without waiting
        0xC3,
    ]);
    code
}

fn failed_wait_branch(at: usize, cleanup: usize) -> [u8; 8] {
    let delta = i32::try_from(cleanup as i64 - (at + 13) as i64)
        .expect("loading cleanup must be in the same function");
    let mut code = [0x84, 0xC0, 0x0F, 0x84, 0, 0, 0, 0]; // test al, al; jz cleanup
    code[4..].copy_from_slice(&delta.to_le_bytes());
    code
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualFree,
    };

    static WAIT_RESULT: AtomicU8 = AtomicU8::new(0);
    static WAIT_CALLS: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "system" fn slot_wait(index: i32) -> u8 {
        assert_eq!(index, 0);
        WAIT_CALLS.fetch_add(1, Ordering::Relaxed);
        WAIT_RESULT.load(Ordering::Relaxed)
    }

    #[test]
    fn failed_slot_wait_defers_production_and_success_resumes_it() {
        // Use the producer's Win64 frame shape. Returning 1 represents reaching
        // batch creation. The failure path branches through cleanup and returns zero.
        // SAFETY: this test owns and initializes the executable page and runs
        // only its own fixture. Its functions obey the system ABI.
        unsafe {
            let memory = VirtualAlloc(
                std::ptr::null(),
                4096,
                MEM_RESERVE | MEM_COMMIT,
                PAGE_EXECUTE_READWRITE,
            ) as *mut u8;
            assert!(!memory.is_null());
            let mut caller = vec![
                0x55, 0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x40, 0x48, 0x8D, 0x6C, 0x24,
                0x40,
            ];
            let site = memory.add(caller.len()) as usize;
            let wait = memory.add(64) as usize;
            let mut old = [
                0x48, 0x83, 0xEC, 0x20, 0xE8, 0, 0, 0, 0, 0x48, 0x83, 0xC4, 0x20,
            ];
            old[5..9].copy_from_slice(&((wait - (site + 9)) as i32).to_le_bytes());
            caller.extend_from_slice(&old);
            caller.extend_from_slice(&[0xB8, 1, 0, 0, 0]);
            let cleanup = memory.add(caller.len()) as usize;
            caller.extend_from_slice(&[0x48, 0x89, 0xEC, 0x5B, 0x5F, 0x5E, 0x41, 0x5E, 0x5D, 0xC3]);
            std::ptr::copy_nonoverlapping(caller.as_ptr(), memory, caller.len());
            let mut relay = vec![0x48, 0xB8];
            relay.extend_from_slice(&(slot_wait as *const () as u64).to_le_bytes());
            relay.extend_from_slice(&[0xFF, 0xE0]);
            std::ptr::copy_nonoverlapping(relay.as_ptr(), wait as *mut u8, relay.len());
            let produce: unsafe extern "system" fn(i32) -> usize = std::mem::transmute(memory);
            WAIT_RESULT.store(0, Ordering::Relaxed);
            WAIT_CALLS.store(0, Ordering::Relaxed);
            assert_eq!(produce(0), 1, "original producer continues on timeout");
            assert_eq!(WAIT_CALLS.load(Ordering::Relaxed), 1);
            let stub = super::wait_stub(wait);
            let tail = super::failed_wait_branch(site, cleanup);
            // Reject oversized tails without altering the original site.
            let before = std::slice::from_raw_parts(site as *const u8, old.len()).to_vec();
            assert!(jaxe_loader::call_stub_with_tail(site, &old, &stub, &[0x90; 9]).is_err());
            assert_eq!(
                std::slice::from_raw_parts(site as *const u8, old.len()),
                before
            );
            jaxe_loader::call_stub_with_tail(site, &old, &stub, &tail).unwrap();
            for _ in 0..300 {
                assert_eq!(produce(0) as u8, 0, "failed wait reached batch creation");
            }
            assert_eq!(WAIT_CALLS.load(Ordering::Relaxed), 301);
            WAIT_RESULT.store(1, Ordering::Relaxed);
            assert_eq!(produce(0), 1);
            assert_eq!(WAIT_CALLS.load(Ordering::Relaxed), 302);
            for index in [-1, i32::MIN] {
                assert_eq!(
                    produce(index),
                    1,
                    "unregistered stream must keep its old behavior"
                );
            }
            assert_eq!(WAIT_CALLS.load(Ordering::Relaxed), 302);
            assert_ne!(VirtualFree(memory.cast(), 0, MEM_RELEASE), 0);
        }
    }

    #[test]
    #[ignore = "requires JAXE_GAME_DIR with the supported title"]
    fn retail_loading_wait_patch_matches_and_preserves_surrounding_code() {
        let path = std::path::PathBuf::from(std::env::var_os("JAXE_GAME_DIR").unwrap())
            .join("game_scarlett_master.exe");
        let prepared = jaxe_loader::prepare(&std::fs::read(path).unwrap()).unwrap();
        let hash = prepared.original_hash.to_hex();
        assert_eq!(hash.as_str(), jaxe_game::KNOWN_BUILDS[0].blake3);
        let hook = jaxe_game::hooks::hooks(&hash)
            .unwrap()
            .loading_stream
            .as_ref()
            .unwrap();
        let dir = std::env::temp_dir().join(format!("jaxe-loading-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let image = jaxe_loader::load(&prepared, &dir).unwrap();
        let at = image.code_address(hook.wait_site).unwrap();
        // SAFETY: the test owns this private, unstarted mapping.
        unsafe {
            let code = (at - 8) as *const [u8; 29];
            let before = code.read_unaligned();
            super::install("unknown", &image);
            assert_eq!(code.read_unaligned(), before);
            let cleanup = image.code_address(hook.cleanup).unwrap();
            let mut changed_cleanup = hook.cleanup_code;
            changed_cleanup[0] ^= 1;
            jaxe_loader::patch(cleanup, &hook.cleanup_code, &changed_cleanup).unwrap();
            super::install(&hash, &image);
            assert_eq!(code.read_unaligned(), before);
            jaxe_loader::patch(cleanup, &changed_cleanup, &hook.cleanup_code).unwrap();
            let mut changed_wait = hook.wait_code;
            changed_wait[5] ^= 1;
            jaxe_loader::patch(at, &hook.wait_code, &changed_wait).unwrap();
            let changed = code.read_unaligned();
            super::install(&hash, &image);
            assert_eq!(code.read_unaligned(), changed);
            jaxe_loader::patch(at, &changed_wait, &hook.wait_code).unwrap();
            super::install(&hash, &image);
            let after = code.read_unaligned();
            assert_eq!(&after[..8], &before[..8]);
            assert_eq!(&after[21..], &before[21..]);
            assert_eq!(after[8], 0xE8);
            assert_eq!(&after[13..21], &super::failed_wait_branch(at, cleanup));
            let delta = i32::from_le_bytes(after[9..13].try_into().unwrap());
            let stub = (at + 5).wrapping_add_signed(delta as isize);
            let expected = super::wait_stub(image.code_address(hook.wait).unwrap());
            assert_eq!(
                std::slice::from_raw_parts(stub as *const u8, expected.len()),
                expected
            );
            image.unload();
        }
        std::fs::remove_file(dir.join(prepared.file_name())).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
