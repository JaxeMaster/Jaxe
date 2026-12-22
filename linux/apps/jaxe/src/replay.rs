use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use anyhow::{Context, Result, bail};
use jaxe_gpu::vk::dlssg::replay::diff_heatmap_rgba;

pub struct Export<'a> {
    out: &'a Path,
    size: [u32; 2],
    keep: bool,
    sample: Option<usize>,
    pub frames: Option<PathBuf>,
    saved_references: std::collections::BTreeSet<usize>,
}

impl<'a> Export<'a> {
    pub fn new(out: &'a Path, size: [u32; 2], keep: bool, sample: Option<usize>) -> Result<Self> {
        std::fs::create_dir_all(out).with_context(|| format!("creating {}", out.display()))?;
        let frames = sample.map(|_| -> Result<_> {
            let mut frames = out.join("frames");
            let mut attempt = 1;
            loop {
                match std::fs::create_dir(&frames) {
                    Ok(()) => break,
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                        attempt += 1;
                        frames = out.join(format!("frames-{attempt}"));
                    }
                    Err(e) => return Err(e).with_context(|| format!("creating {}", frames.display())),
                }
            }
            println!("Sample directory: {}", frames.display());
            Ok(frames)
        }).transpose()?;
        Ok(Self {
            out,
            size,
            keep,
            sample,
            frames,
            saved_references: Default::default(),
        })
    }

    pub fn sample(
        &mut self,
        step: usize,
        phase: usize,
        label: &str,
        rgba: &[u8],
        reference: Option<(&str, &[u8])>,
    ) -> Result<(), String> {
        if Some(step) != self.sample {
            return Ok(());
        }
        // Keep the original names for single-phase exports and the first intermediate.
        let phase_suffix = if phase == 0 { String::new() } else { format!("_phase{}", phase + 1) };
        let [width, height] = self.size;
        let frames = self.frames.as_ref().expect("selected sample has an export directory");
        let save = |name: &str, suffix: &str, pixels: &[u8]| {
            let path = frames.join(format!("{name}_step{step:04}{phase_suffix}{suffix}.png"));
            image::save_buffer(&path, pixels, width, height, image::ColorType::Rgba8)
                .map_err(|why| format!("{}: {why}", path.display()))
        };
        save(label, "", rgba)?;
        if let Some((name, other)) = reference {
            save(label, "_heatmap", &diff_heatmap_rgba(rgba, other))?;
            if self.saved_references.insert(phase) {
                save(name, "", other)?;
            }
        }
        Ok(())
    }

    pub fn video(&self, label: &str, fps: f64) -> Result<Video> {
        let [width, height] = self.size;
        let scratch = (!self.keep)
            .then(|| tempfile::tempdir_in(self.out))
            .transpose()?;
        let dir = scratch.as_ref().map_or(self.out, tempfile::TempDir::path);
        let path = dir.join(format!("{label}.mp4"));
        let fps_str = format!("{fps:.3}");
        let child = Command::new("ffmpeg")
            .args([
                "-y",
                "-loglevel",
                "error",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
                "-s",
                &format!("{width}x{height}"),
                "-r",
                &fps_str,
                "-i",
                "-",
                "-c:v",
                "libx264",
                "-preset",
                "fast",
                "-crf",
                "14",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&path)
            .stdin(Stdio::piped())
            .spawn()
            .with_context(|| format!("failed to start ffmpeg for {}", path.display()))?;
        Ok(Video {
            child,
            path,
            _scratch: scratch,
        })
    }
}

pub struct Video {
    child: Child,
    path: PathBuf,
    _scratch: Option<tempfile::TempDir>,
}

impl Video {
    pub fn frame(&mut self, rgba: &[u8]) -> Result<(), String> {
        self.child
            .stdin
            .as_mut()
            .ok_or("writing frame to ffmpeg")?
            .write_all(rgba)
            .map_err(|_| "writing frame to ffmpeg".to_owned())
    }

    fn finish(&mut self) -> Result<()> {
        let status = self.child.wait().context("waiting for ffmpeg")?;
        if !status.success() {
            bail!("ffmpeg exited with {status}");
        }
        Ok(())
    }

    pub fn score(mut self, reference: Option<&mut Self>) -> Result<Option<f64>> {
        self.finish()?;
        let Some(reference) = reference else {
            return Ok(None);
        };
        reference.finish()?;
        Ok(compute_vmaf_ffmpeg(&self.path, &reference.path))
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        let _ = self.child.wait();
    }
}

fn vmaf_command(generated: &Path, reference: &Path) -> Command {
    let mut command = Command::new("ffmpeg");
    command
        .args(["-hide_banner", "-i"])
        .arg(generated)
        .arg("-i")
        .arg(reference)
        // libvmaf treats a dash in log_path as a literal file name. The score is on stderr.
        .args(["-lavfi", "libvmaf", "-f", "null", "-"]);
    command
}

fn compute_vmaf_ffmpeg(gen_mp4: &Path, gt_mp4: &Path) -> Option<f64> {
    let output = vmaf_command(gen_mp4, gt_mp4).output().ok()?;
    if !output.status.success() {
        return None;
    }
    vmaf_score(&output.stderr)
}

fn vmaf_score(stderr: &[u8]) -> Option<f64> {
    String::from_utf8_lossy(stderr)
        .lines()
        .rev()
        .find_map(|line| {
            let (_, value) = line.split_once("VMAF score:")?;
            value
                .split_whitespace()
                .next()?
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_without_a_continuous_interval_skips_only_the_sample() {
        let dir = tempfile::tempdir().unwrap();
        let mut export = Export::new(dir.path(), [1, 1], false, None).unwrap();
        export.sample(0, 0, "test", &[1, 2, 3, 255], None).unwrap();
        assert!(export.frames.is_none());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn each_phase_keeps_its_own_image_and_reference_at_the_selected_step() {
        let dir = tempfile::tempdir().unwrap();
        let mut export = Export::new(dir.path(), [1, 1], false, Some(1)).unwrap();
        let first = [90, 1, 3, 255];
        let second = [2, 60, 7, 255];

        export.sample(0, 0, "test", &second, None).unwrap();
        export.sample(1, 0, "test", &first, Some(("ref", &second))).unwrap();
        export.sample(1, 1, "test", &second, Some(("ref", &first))).unwrap();

        let frames = dir.path().join("frames");
        let read = |file: &str| image::open(frames.join(file)).unwrap().into_rgba8().into_raw();
        assert_eq!(std::fs::read_dir(&frames).unwrap().count(), 6);
        assert_eq!(read("test_step0001.png"), first);
        assert_eq!(read("test_step0001_phase2.png"), second);
        assert_eq!(read("ref_step0001.png"), second);
        assert_eq!(read("ref_step0001_phase2.png"), first);
        assert_eq!(read("test_step0001_phase2_heatmap.png"), diff_heatmap_rgba(&second, &first));

        let mut retry = Export::new(dir.path(), [1, 1], false, Some(1)).unwrap();
        retry.sample(1, 0, "test", &second, None).unwrap();
        assert_eq!(std::fs::read_dir(retry.frames.unwrap()).unwrap().count(), 1);
        assert_eq!(read("test_step0001.png"), first);
    }

    #[test]
    fn replay_scoring_uses_stderr_without_writing_a_filter_log() {
        let cmd = vmaf_command(Path::new("generated frames.mp4"), Path::new("reference.mp4"));
        let args: Vec<_> = cmd.get_args().collect();
        assert!(!args.iter().any(|arg| arg.to_string_lossy().contains("log_path=")));
        assert!(args.windows(3).any(|a| a == ["-f", "null", "-"]));
        let stderr = b"[libvmaf @ 0x123] VMAF score: 77.032152\n[libvmaf] VMAF score: nan\n";
        assert_eq!(vmaf_score(stderr), Some(77.032152));
        assert_eq!(vmaf_score(b"VMAF score: inf\n"), None);
    }
}
