use super::*;

#[test]
fn missing_clock_cannot_report_full_load_or_trigger_auto_vrs() {
    // The logger, queue watchers and VRS settings are process-wide.
    const CHILD: &str = "GPU_CLOCK_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let dir = std::env::temp_dir().join(format!(
            "jaxe-clock-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "host::clock_tests::missing_clock_cannot_report_full_load_or_trigger_auto_vrs",
                "--nocapture",
            ])
            .current_dir(&dir)
            .env(CHILD, "1")
            .env_remove("JAXE_CARD_CLOCK")
            .env("JAXE_PERF_LOG", "1")
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&result.stdout);
        assert!(
            result.status.success() && out.contains("1 passed"),
            "{out}\n{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let csv = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|f| f.extension().is_some_and(|ext| ext == "csv"))
            .unwrap();
        let rows = std::fs::read_to_string(&csv).unwrap();
        std::fs::remove_file(csv).unwrap();
        std::fs::remove_dir(dir).unwrap();
        let mut lines = rows.lines();
        let header: Vec<_> = lines.next().unwrap().split(',').collect();
        let values: Vec<_> = lines.next().unwrap().split(',').collect();
        assert_eq!(header.len(), values.len());
        let get = |name| values[header.iter().position(|&s| s == name).unwrap()];
        eprintln!(
            "CSV busy {}%, submit {} ms, {out}",
            get("card_busy_pct"),
            get("submit_stood_ms")
        );
        assert_eq!(get("submit_stood_ms"), "2.00");
        assert_eq!(get("present_us"), "33000 33000");
        assert_eq!(get("window_foreground"), "");
        for field in [
            "card_busy_pct",
            "card_idle_ms",
            "card_idle_behind_jaxe_ms",
            "card_idle_title_ms",
            "card_both_queues_ms",
            "graphics_waits_compute_ms",
            "compute_waits_graphics_ms",
        ] {
            assert_eq!(get(field), "NaN", "{field}");
        }
        assert!(out.contains("auto_vrs=0"));
        return;
    }
    assert_eq!(CLOCK_WATCHERS.load(Ordering::Relaxed), 0);
    assert!(!crate::overlay::shown() && !Host::card_clock_held_enabled());
    crate::draw::vrs::test_auto_mode(true);
    let mut previous = true;
    for _ in 0..3 {
        CARD_CLOCK_US[2].store(60000, Ordering::Relaxed);
        card_clock_line(30.0, 33.0, &mut previous);
        assert!(!previous);
    }
    println!("auto_vrs={}", crate::draw::vrs::test_auto_mode(true));
    crate::perflog::second(&crate::perflog::Second {
        intervals: &[33000, 33000],
        fps: 30.,
        ms: 33.,
        preparing: 0.,
        gpu_wait: 2.,
        copy_ms: 0.,
        copy_mb: 0.,
        back_ms: 0.,
        back_mb: 0.,
        draws: 0.,
        dropped: 0.,
        indirect: 0.,
    });
    // The same timing with a real zero-idle sample may trigger Auto.
    let active = clock_sample([0, 0, 60_000, 0, 0, 0], 30., 33., true, true);
    for _ in 0..3 {
        crate::draw::vrs::sample(active.busy, 33., active.stood);
    }
    assert_eq!(crate::draw::vrs::test_auto_mode(false), 1);
    // With Auto disabled, losing the meter must preserve a fixed mode.
    crate::draw::vrs::sample(f64::NAN, 33., active.stood);
    assert_eq!(crate::draw::vrs::test_auto_mode(true), 1);
    crate::draw::vrs::sample(f64::NAN, 33., active.stood);
    assert_eq!(crate::draw::vrs::test_auto_mode(false), 0);
}
