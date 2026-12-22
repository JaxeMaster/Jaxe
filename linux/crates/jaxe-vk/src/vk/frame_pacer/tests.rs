use super::*;

const MS: u64 = 1_000_000;

/// Simulated single-GPU FIFO pipeline paced by the title frame pacer's controller under Frame Generation.
#[derive(Debug)]
struct SimResult {
    avg_queuing_delay_ms: f64,
    p95_queuing_delay_ms: f64,
    gpu_utilization: f64,
    avg_title_fps: f64,
}

fn simulate_gpu_bound_fg(
    interval_ns: u64,
    frames: usize,
    cpu_work_ns: u64,
    gpu_work_fn: impl Fn(usize) -> u64,
) -> SimResult {
    let mut ctrl = Controller::default();
    let mut cpu_now: u64 = 0;
    let mut gpu_free_at: u64 = 0;
    let mut in_flight: VecDeque<(u64, u64, u64)> = VecDeque::new(); // (gpu_done, gpu_dur, queuing_delay)

    let mut queuing_delays = Vec::with_capacity(frames);
    let mut total_gpu_busy: u64 = 0;
    let first_gpu_start = cpu_work_ns;

    for i in 0..frames {
        while let Some(&(done, dur, qd)) = in_flight.front() {
            if done <= cpu_now || in_flight.len() >= 2 {
                in_flight.pop_front();
                cpu_now = cpu_now.max(done);
                ctrl.on_frame(dur, qd);
            } else {
                break;
            }
        }
        let (deadline, _) = ctrl.next_deadline(cpu_now, interval_ns);
        cpu_now = cpu_now.max(deadline);

        cpu_now += cpu_work_ns;
        let gpu_start = gpu_free_at.max(cpu_now);
        let gpu_dur = gpu_work_fn(i);
        let gpu_done = gpu_start + gpu_dur;
        let queuing_delay = gpu_start - cpu_now;
        gpu_free_at = gpu_done;
        total_gpu_busy += gpu_dur;

        in_flight.push_back((gpu_done, gpu_dur, queuing_delay));

        // Discard 10-frame warmup from steady-state stats.
        if i >= 10 {
            queuing_delays.push(queuing_delay);
        }
    }

    queuing_delays.sort_unstable();
    let p95 = queuing_delays[queuing_delays.len() * 95 / 100];
    let avg_qd = queuing_delays.iter().sum::<u64>() as f64 / queuing_delays.len() as f64 / 1e6;
    let span = gpu_free_at.saturating_sub(first_gpu_start).max(1);
    let gpu_util = total_gpu_busy as f64 / span as f64;
    let avg_fps = (frames as f64 * 1e9) / span as f64;

    SimResult {
        avg_queuing_delay_ms: avg_qd,
        p95_queuing_delay_ms: p95 as f64 / 1e6,
        gpu_utilization: gpu_util,
        avg_title_fps: avg_fps,
    }
}

#[test]
fn leaving_span_pacing_preserves_deadlines_without_carrying_a_pause_into_the_next_frame() {
    let mut c = Controller::default();
    c.next_deadline(100 * MS, MS);
    c.prior_end_ns = 103 * MS;
    c.on_span(30 * MS, 0, 5 * MS, true);
    c.leave_span();

    assert_eq!(c.next_deadline(101 * MS, 0), (130 * MS, false));
    assert_eq!(c.prior_end_ns, 0);
    c.on_span(15 * MS, 5 * MS, 0, true);
    assert_eq!(c.wait_time(0), 15 * MS);
}

#[test]
fn the_next_input_uses_the_gpu_estimate_unless_the_cap_is_slower() {
    let mut ctrl = Controller::default();
    ctrl.on_frame(16 * MS, 10 * MS);
    let (start, _) = ctrl.next_deadline(0, 0);
    assert_eq!(start, 12 * MS);
    assert_eq!(ctrl.next_deadline(start, 22_222_000).0, start + 22_222_000);
}

#[test]
fn title_frame_pacer_keeps_gpu_queue_latency_low_under_framegen_without_losing_fps() {
    let steady = simulate_gpu_bound_fg(0, 80, 5 * MS, |_| 16 * MS);
    assert!(steady.avg_queuing_delay_ms < 3.0, "{steady:?}");
    assert!(steady.p95_queuing_delay_ms < 3.5, "{steady:?}");
    assert!(steady.gpu_utilization > 0.98, "{steady:?}");
}

#[test]
fn fractional_frame_interval_45fps_fg_stays_exact_and_low_latency() {
    let capped = simulate_gpu_bound_fg(22_222_000, 80, 4 * MS, |_| 15 * MS);
    assert!(capped.avg_queuing_delay_ms < 0.5, "{capped:?}");
    assert!((capped.avg_title_fps - 45.0).abs() < 1.0, "{capped:?}");
}

#[test]
fn handles_gpu_frametime_spike_and_recovers_cleanly() {
    let spike = simulate_gpu_bound_fg(0, 100, 5 * MS, |i| {
        if (30..45).contains(&i) { 26 * MS } else { 16 * MS }
    });
    assert!(spike.avg_queuing_delay_ms < 4.0, "{spike:?}");
    assert!(spike.gpu_utilization > 0.96, "{spike:?}");
}

#[test]
fn compute_frame_metrics_excludes_idle_bubbles_between_submits() {
    // 1 tick = 1 ns for simplicity.
    let cal = Calibration::new(0, 0, 1.0);
    // Submit 1 (title render): [0ms .. 44ms], submitted at 0ms -> 0ms delay
    // Idle bubble (acquire wait): [44ms .. 50ms] (6ms idle!)
    // Submit 2 (FSR FG compose): [50ms .. 53ms], submitted at 44ms -> 6ms wait
    let slots = [
        QuerySlot {
            query_idx: 0,
            submit_ts: 0,
            cmds: 1,
        },
        QuerySlot {
            query_idx: 2,
            submit_ts: 44 * MS,
            cmds: 1,
        },
    ];
    let gpu_ts = [0, 44 * MS, 50 * MS, 53 * MS];
    let (frame_time, min_delay) = compute_frame_metrics(&slots, &gpu_ts, &cal).unwrap();
    assert_eq!(
        frame_time,
        47 * MS,
        "idle 6ms bubble must not inflate GPU frame_time"
    );
    assert_eq!(min_delay, 0);
}

#[test]
fn calibration_tracks_clock_drift_smoothly() {
    // 1 tick = 10 ns
    let mut cal = Calibration::new(1_000_000, 100_000_000, 10.0);
    // 1 second later: expected device_ts = 1_000_000 + 100_000_000 = 101_000_000, actual has +400 ticks drift.
    cal.update(101_000_400, 1_100_000_000);
    assert_eq!(cal.device_to_host_ns(101_000_200), 1_100_001_000);
}

#[test]
fn translates_vk_submit_info_with_timeline_semaphore_to_submit2() {
    let wait_sems = [11u64];
    let wait_stages = [0x0000_0400u32]; // COLOR_ATTACHMENT_OUTPUT
    let cmds = [22usize, 33usize];
    let sig_sems = [44u64];
    let wait_vals = [7u64];
    let sig_vals = [8u64];
    let timeline = VkTimelineSemaphoreSubmitInfo {
        sType: VK_STRUCTURE_TYPE_TIMELINE_SEMAPHORE_SUBMIT_INFO,
        pNext: null(),
        waitSemaphoreValueCount: 1,
        pWaitSemaphoreValues: wait_vals.as_ptr(),
        signalSemaphoreValueCount: 1,
        pSignalSemaphoreValues: sig_vals.as_ptr(),
    };
    let submit = VkSubmitInfo {
        sType: VK_STRUCTURE_TYPE_SUBMIT_INFO,
        pNext: (&raw const timeline).cast(),
        waitSemaphoreCount: 1,
        pWaitSemaphores: wait_sems.as_ptr(),
        pWaitDstStageMask: wait_stages.as_ptr(),
        commandBufferCount: 2,
        pCommandBuffers: cmds.as_ptr(),
        signalSemaphoreCount: 1,
        pSignalSemaphores: sig_sems.as_ptr(),
    };

    let translated =
        unsafe { translate_submit_info(&[submit]) }.expect("should translate timeline submit");
    assert_eq!(translated.len(), 1);
    let s2 = translated[0].view().raw();
    assert_eq!(s2.sType, VK_STRUCTURE_TYPE_SUBMIT_INFO_2);
    assert_eq!(s2.waitSemaphoreInfoCount, 1);
    assert_eq!(s2.commandBufferInfoCount, 2);
    assert_eq!(s2.signalSemaphoreInfoCount, 1);
    unsafe {
        assert_eq!((*s2.pWaitSemaphoreInfos).semaphore, 11);
        assert_eq!((*s2.pWaitSemaphoreInfos).value, 7);
        assert_eq!((*s2.pWaitSemaphoreInfos).stageMask, 0x0000_0400);
        assert_eq!((*s2.pCommandBufferInfos).commandBuffer, 22);
        assert_eq!((*s2.pCommandBufferInfos.add(1)).commandBuffer, 33);
        assert_eq!((*s2.pSignalSemaphoreInfos).semaphore, 44);
        assert_eq!((*s2.pSignalSemaphoreInfos).value, 8);
    }

    // Unknown pNext safely returns None so caller falls back to raw vkQueueSubmit.
    let unknown = BaseInStructure {
        s_type: 999_999,
        p_next: null(),
    };
    let bad = VkSubmitInfo {
        pNext: (&raw const unknown).cast(),
        ..submit
    };
    assert!(unsafe { translate_submit_info(&[bad]) }.is_none());
}

#[test]
#[ignore = "hardware: requires a Vulkan GPU with VK_KHR_calibrated_timestamps and 64-bit graphics timestamps"]
fn real_gpu_pacer_records_and_evaluates_calibrated_timestamps() {
    let ctx = VkContext::global().unwrap();
    assert!(supported(ctx), "{}", ctx.device_name);
    let bytes = 1 << 20;
    let dst = ctx
        .create_buffer(bytes, VK_BUFFER_USAGE_TRANSFER_DST_BIT, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT, false)
        .unwrap();
    let wait = || pacer(ctx).unwrap().controller.lock().unwrap().wait_time(0);
    let mut timed = false;
    for frame in 0..12 {
        assert!(input(ctx, 0));
        timed |= wait() > 0;
        ctx.submit_one_shot(ctx.graphics_queue(), |cmd| {
            unsafe { (ctx.dev.cmd_fill_buffer)(cmd, dst.buffer, 0, bytes, frame) };
            Ok(())
        })
        .unwrap();
        end_frame(ctx);
    }
    assert!(input(ctx, 0));
    timed |= wait() > 0;
    disable();
    assert!(!is_active());
    assert!(timed, "no pacing from GPU timestamps on {}", ctx.device_name);
    assert_eq!(wait(), 0);
}
