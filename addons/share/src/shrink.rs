//! Making a clip smaller before it goes to a vault, with SimpleClip's own
//! compressor. A smaller clip takes less of the vault and loads faster for
//! whoever watches it. The clip on this PC is never changed.

use crate::data::Quality;
use sc_core::compress::{CompressOptions, MAX_MB, MIN_MB};
use sc_ffmpeg::Source;
use std::path::{Path, PathBuf};

const SOUND_KBPS: f64 = 96.0;
/// The compressor aims a little under the size it is given.
const AIM: f64 = 0.93;
/// A clip within this much of the target is left alone: squeezing it again
/// would cost picture quality and save little.
const CLOSE_ENOUGH: f64 = 1.2;

impl Quality {
    pub fn video_kbps(self) -> u32 {
        match self {
            Quality::Small => 2_500,
            Quality::Balanced => 5_000,
            Quality::High => 8_000,
        }
    }

    pub fn max_height(self) -> u32 {
        match self {
            Quality::Small => 720,
            Quality::Balanced | Quality::High => 1080,
        }
    }
}

/// About how big a minute comes out, in megabytes.
pub fn minute_mb(quality: Quality) -> u32 {
    ((f64::from(quality.video_kbps()) + SOUND_KBPS) * 60.0 / 8000.0).round() as u32
}

/// How to compress a clip, or None to send it as it is.
pub fn plan(source: &Source, quality: Quality, max_fps: Option<u32>) -> Option<CompressOptions> {
    let secs = source.secs.max(0.5);
    let now_kbps = source.bytes as f64 * 8.0 / secs / 1000.0;
    let goal_kbps = f64::from(quality.video_kbps()) + SOUND_KBPS;
    let max_fps = max_fps.filter(|f| *f < source.fps);
    if now_kbps <= goal_kbps * CLOSE_ENOUGH && max_fps.is_none() {
        return None;
    }
    let target = (goal_kbps * 1000.0 * secs / 8.0 / AIM / 1_000_000.0).ceil() as u64;
    let target_mb = u32::try_from(target)
        .unwrap_or(MAX_MB)
        .clamp(MIN_MB, MAX_MB);
    Some(CompressOptions {
        target_mb,
        max_height: (source.height > quality.max_height()).then(|| quality.max_height()),
        max_fps,
        mute: false,
    })
}

/// A compressed copy in a folder of its own. Dropping it deletes the copy.
pub struct Copy {
    pub path: PathBuf,
    /// How long the video is, and how long compressing it took.
    pub clip_secs: f64,
    pub took_secs: f64,
    folder: PathBuf,
}

impl Drop for Copy {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn work_dir() -> PathBuf {
    crate::data::dir().join("compressing")
}

/// Clears what a crash or a power cut may have left. Call it only when no
/// compression is running.
pub fn tidy() {
    let _ = std::fs::remove_dir_all(work_dir());
}

/// `step` hears how far along it is, from 0 to 1, and returns false to stop.
/// `Ok(None)` means the clip is best sent as it is.
pub fn shrink(
    file: &Path,
    quality: Quality,
    max_fps: Option<u32>,
    step: &mut dyn FnMut(f32) -> bool,
) -> Result<Option<Copy>, String> {
    let video = file.extension().is_some_and(|e| {
        ["mp4", "mkv", "mov", "webm"]
            .iter()
            .any(|v| e.eq_ignore_ascii_case(v))
    });
    if !video {
        return Ok(None);
    }
    if !crate::decoder::present() {
        return Err("SimpleClip's video files weren't found".into());
    }
    let source = sc_ffmpeg::source_facts(file).map_err(|e| e.to_string())?;
    let Some(options) = plan(&source, quality, max_fps) else {
        return Ok(None);
    };
    let stem = file.file_stem().ok_or("that clip has no name")?;
    let folder = work_dir().join(format!("{:016x}", crate::safe::random_u64()));
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let mut name = stem.to_os_string();
    name.push(".mp4");
    let mut copy = Copy {
        clip_secs: source.secs,
        took_secs: 0.0,
        path: folder.join(name),
        folder,
    };
    let began = std::time::Instant::now();
    sc_ffmpeg::compress_watched(file, &copy.path, &options, step).map_err(|e| e.to_string())?;
    copy.took_secs = began.elapsed().as_secs_f64();
    let made = std::fs::metadata(&copy.path).map_err(|e| e.to_string())?;
    // Not worth a second generation of the picture for a few percent.
    Ok((made.len() * 10 < source.bytes * 9).then_some(copy))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(height: u32, fps: u32, secs: f64, mbit: f64) -> Source {
        Source {
            width: height * 16 / 9,
            height,
            fps,
            secs,
            has_audio: true,
            bytes: (mbit * 1_000_000.0 / 8.0 * secs) as u64,
        }
    }

    #[test]
    fn a_big_recording_is_brought_down_to_the_chosen_quality() {
        let got = plan(&clip(1080, 60, 60.0, 9.6), Quality::Balanced, None).unwrap();
        assert!((38..=45).contains(&got.target_mb), "{}", got.target_mb);
        assert_eq!(got.max_height, None);
        let small = plan(&clip(1440, 60, 60.0, 9.6), Quality::Small, Some(30)).unwrap();
        assert!(small.target_mb < got.target_mb);
        assert_eq!((small.max_height, small.max_fps), (Some(720), Some(30)));
        assert!(small.validate().is_ok());
    }

    #[test]
    fn clips_already_small_enough_are_left_alone() {
        assert_eq!(
            plan(&clip(1080, 60, 30.0, 5.5), Quality::Balanced, None),
            None
        );
        assert_eq!(
            plan(&clip(540, 30, 26.0, 2.8), Quality::Small, Some(60)),
            None
        );
        // A frame rate limit is a change asked for, whatever the size.
        assert!(plan(&clip(1080, 60, 30.0, 4.0), Quality::Balanced, Some(30)).is_some());
    }

    #[test]
    fn very_long_and_very_short_clips_stay_within_the_compressors_range() {
        for secs in [1.0, 2.0, 3600.0] {
            let got = plan(&clip(1080, 60, secs, 40.0), Quality::High, None).unwrap();
            assert!(got.validate().is_ok(), "{secs}: {}", got.target_mb);
        }
    }

    #[test]
    fn each_quality_says_about_how_big_a_minute_is() {
        assert_eq!(minute_mb(Quality::Small), 19);
        assert_eq!(minute_mb(Quality::Balanced), 38);
        assert_eq!(minute_mb(Quality::High), 61);
    }
}
