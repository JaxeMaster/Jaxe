//! Only the pairing vtables reach this recorder. A candidate is a complete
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
    let s = stream(this);
    // SAFETY: only the recording thread touches the open chunk.
    let joined = unsafe {
        let words = &mut *s.open.get();
        let end = s.candidate_end.replace(0);
        pairs::single(words, end);
        extend(
            words,
            end,
            jaxe_shader::emit::rdna1(),
            signature.word(),
            arguments.word(),
            at,
        )
    };
    if joined {
        // The extra call is not a separate stream entry.
        COUNTS[0].fetch_add(1, Relaxed);
        // SAFETY: still on the recording thread.
        if full(s, unsafe { (*s.open.get()).len() }) {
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
fn extend(words: &mut Vec<u64>, end: usize, rdna1: bool, signature: u64, arguments: u64, at: u64) -> bool {
    // Both calls already passed single_mesh. RDNA1 can bind separate
    // argument views. Preserve both originals in case replay declines.
    if end < 5 || end != words.len()
        || (!rdna1 && words[end - 3..end - 1] != [signature, arguments])
    {
        return false;
    }
    words[end - 5] = pair as Run as usize as u64;
    words[end - 4] = (end + 3) as u64;
    words.extend([signature, arguments, at]);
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
    // SAFETY: extend wrote two complete single-call payloads.
    let calls = unsafe { w.cast::<[[u64; 3]; 2]>().read() };
    let mut result = Outcome::Arguments;
    let inputs = calls.map(|[_, args, at]| {
        crate::resource::buffer_bytes(This::unword(args)).map(|(base, size)| (base as u64, size, at))
    });
    if let [Some(a), Some(b)] = inputs
        && let Some(addresses) = pairs::records([a, b])
    {
        with_state(this, |list, state| {
            result = state.mesh_pair(list, addresses, pairs::mode());
        });
    }
    pairs::count(result);
    let consumed = result.consumed();
    for _ in 0..consumed {
        crate::frame_lab::note(crate::frame_lab::Op::Indirect);
        count_draw();
    }
    for [sig, args, at] in calls.into_iter().skip(consumed) {
        execute_indirect(this, This::unword(sig), 1, This::unword(args), at, std::ptr::null_mut(), 0);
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
        assert!(!extend(&mut words, 0, true, 2, 3, 80));
        assert!(!extend(&mut words, 5, false, 1, 3, 80));
        assert!(!extend(&mut words, 5, false, 2, 4, 80));
        assert_eq!(words, original);
        words.extend([42, 7]);
        assert!(!extend(&mut words, 5, false, 2, 3, 80));
        words.truncate(5);
        assert!(extend(&mut words, 5, false, 2, 3, 80));
        assert_eq!(words[1..], [8, 2, 3, 64, 2, 3, 80]);
        assert!(!extend(&mut words, 5, false, 2, 3, 96));
    }

    #[test]
    fn rdna1_equivalent_calls_keep_both_original_resources_and_offsets() {
        let mut words = vec![1, 5, 2, 3, 64];
        assert!(extend(&mut words, 5, true, 7, 9, 0));
        assert_eq!(words[1..], [8, 2, 3, 64, 7, 9, 0]);
        let mut separated = vec![1, 5, 2, 3, 64, 42, 7];
        assert!(!extend(&mut separated, 5, true, 7, 9, 0));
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
