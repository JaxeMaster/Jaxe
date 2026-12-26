//! Only the legacy pairing vtables reach this recorder. A candidate is a complete
//! call even if the stream ends right here. The next matching call can
//! extend it only while both are still owned by the recording thread.
use super::*;
use pairs::Result as Outcome;

fn single_mesh(layout: Option<(u32, &[[u32; 4]])>, max: u32, counted: bool) -> bool {
    max == 1 && !counted && matches!(layout, Some((12, [[crate::indirect::MESH, ..]])))
}

pub(super) extern "system" fn indirect(
    this: This,
    signature: This,
    max: u32,
    arguments: This,
    at: u64,
    count: This,
    count_at: u64,
) {
    if this.is_null()
        || arguments.is_null()
        || !single_mesh(crate::signature::layout(signature), max, !count.is_null())
    {
        return super::indirect(this, signature, max, arguments, at, count, count_at);
    }
    pairs::SINGLE.fetch_add(1, Relaxed);
    let s = stream(this);
    // SAFETY: only the recording thread touches the open chunk.
    let joined = unsafe {
        extend(
            &mut *s.open.get(),
            s.candidate_end.replace(0),
            signature.word(),
            arguments.word(),
            at,
        )
    };
    if joined {
        // The extra call is not a separate stream entry.
        COUNTS[0].fetch_add(1, Relaxed);
        // SAFETY: still on the recording thread.
        if unsafe { (*s.open.get()).len() } >= CHUNK {
            hand_over(this, s);
        }
    } else {
        note(this, single, |w| {
            w.extend([signature.word(), arguments.word(), at]);
            s.candidate_end.set(w.len());
        });
    }
}

// Header, signature, arguments and offset. A different intervening call
// necessarily adds a header and invalidates the remembered end.
fn extend(words: &mut Vec<u64>, end: usize, signature: u64, arguments: u64, at: u64) -> bool {
    if end < 5 || end != words.len() || words[end - 3..end - 1] != [signature, arguments] {
        return false;
    }
    words[end - 5] = pair as Run as usize as u64;
    words[end - 4] = (end + 1) as u64;
    words.push(at);
    true
}

unsafe fn single(this: This, w: *mut u64) {
    // SAFETY: indirect wrote exactly these three words.
    let [sig, args, at] = unsafe { w.cast::<[u64; 3]>().read() };
    execute_indirect(
        this,
        This::unword(sig),
        1,
        This::unword(args),
        at,
        std::ptr::null_mut(),
        0,
    );
}

unsafe fn pair(this: This, w: *mut u64) {
    // SAFETY: extend appended the second offset to a single call.
    let [sig, args, a, b] = unsafe { w.cast::<[u64; 4]>().read() };
    let args = This::unword(args);
    let mut result = Outcome::Arguments;
    if let Some((base, size)) = crate::resource::buffer_bytes(args)
        && let Some(addresses) = pairs::records(base as u64, size, [a, b])
    {
        with_state(this, |list, state| {
            result = state.mesh_pair(list, addresses, pairs::mode());
        });
    }
    pairs::count(result);
    if result == Outcome::Paired {
        for _ in 0..2 {
            crate::frame_lab::note(crate::frame_lab::Op::Indirect);
            count_draw();
        }
    } else {
        for at in [a, b] {
            execute_indirect(
                this,
                This::unword(sig),
                1,
                args,
                at,
                std::ptr::null_mut(),
                0,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_single_uncounted_twelve_byte_mesh_command_can_pair() {
        let mesh = [crate::indirect::MESH, 0, 0, 0];
        let layout = Some((12, std::slice::from_ref(&mesh)));
        assert!(single_mesh(layout, 1, false));
        assert!(!single_mesh(layout, 1, true));
        assert!(!single_mesh(layout, 2, false));
        assert!(!single_mesh(Some((16, &[mesh])), 1, false));
        assert!(!single_mesh(Some((12, &[mesh, mesh])), 1, false));
        assert!(!single_mesh(Some((12, &[[2, 0, 0, 0]])), 1, false));
    }

    #[test]
    fn intervening_calls_and_stream_boundaries_prevent_pairing() {
        let mut words = vec![1, 5, 2, 3, 64];
        let original = words.clone();
        assert!(!extend(&mut words, 0, 2, 3, 80));
        assert!(!extend(&mut words, 5, 1, 3, 80));
        assert!(!extend(&mut words, 5, 2, 4, 80));
        assert_eq!(words, original);
        words.extend([42, 7]);
        assert!(!extend(&mut words, 5, 2, 3, 80));
        words.truncate(5);
        assert!(extend(&mut words, 5, 2, 3, 80));
        assert_eq!(words[1..], [6, 2, 3, 64, 80]);
        assert!(!extend(&mut words, 5, 2, 3, 96));
    }

    #[test]
    fn only_the_opt_in_indirect_method_changes() {
        for newer in [false, true] {
            let normal = table(newer);
            let experiment = pair_table(newer);
            let slot = if newer { newer_slot(59) } else { 59 };
            for i in 0..normal.len() {
                assert_eq!(experiment.0[i] != normal[i], i == slot);
            }
        }
    }
}
