use crate::draw::{self, Lit};
use crate::layout::Board;
use crate::place::{self, Rect};
use crate::settings::Settings;
use crate::tape::{self, Event, Player};
use ab_glyph::FontVec;
use sc_core::edit::Plan;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

const REPLACE_WAIT: Duration = Duration::from_secs(60);
const SIDE: &str = "keys-part";

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Added,
    Beside(PathBuf),
    Quiet,
}

fn plain(e: sc_ffmpeg::Error) -> String {
    let e = e.to_string();
    e.trim_start_matches("ffmpeg: ").to_string()
}

pub fn scale_for(height: u32) -> f32 {
    (height as f32 / 1080.0).clamp(0.25, 4.0)
}

struct Sprite {
    lit: Lit,
    x: i32,
    y: i32,
    stamp: sc_ffmpeg::Stamp,
}

pub fn burn(
    clip: &Path,
    (start, secs): (f64, f64),
    events: &[Event],
    s: &Settings,
    font: Option<&FontVec>,
    work: &Path,
) -> Result<Outcome, String> {
    let before = stamp(clip).map_err(|e| format!("the clip could not be read: {e}"))?;
    let info = sc_ffmpeg::media_info(clip).map_err(plain)?;
    // Trimmed while an earlier clip got its keys: `start` is no longer where it starts.
    if info.duration + 1.0 < secs {
        return Err("it was edited first".into());
    }
    if !tape::pressed_during(events, start, start + info.duration) {
        return Ok(Outcome::Quiet);
    }
    std::fs::create_dir_all(work).map_err(|e| e.to_string())?;
    let picture = work.join("picture.mp4");
    let joined = work.join("joined.mp4");
    let board = Board::new(s.layout, s.mouse);
    let unit = draw::unit_for(s.layout, s.size, scale_for(info.height));
    let opacity = s.opacity as f32 / 100.0;
    let mut player = Player::new(events);
    let mut sprite: Option<Sprite> = None;
    let mut paint = |t: f64, c: &mut sc_ffmpeg::Canvas| {
        let lit = player.at(&board, start + t);
        if sprite.as_ref().is_none_or(|sp| sp.lit != lit) {
            let img = draw::render(&board, s.theme, unit, opacity, font, &lit);
            let screen = Rect::new(0, 0, c.width as i32, c.height as i32);
            let (x, y) = place::place(screen, (img.w, img.h), s.at);
            sprite = Some(Sprite {
                lit,
                x,
                y,
                stamp: sc_ffmpeg::Stamp::from_rgba(img.w as usize, img.h as usize, &img.rgba()),
            });
        }
        if let Some(sp) = &sprite {
            c.stamp(sp.x as i64, sp.y as i64, &sp.stamp);
        }
    };
    let mut plan = Plan::whole(info.duration);
    plan.volume = 0.0;
    let done = sc_ffmpeg::render_painted(
        clip,
        &picture,
        &plan,
        &sc_ffmpeg::EditProgress::default(),
        Some(&mut paint),
    )
    .map_err(plain)
    .and_then(|_| sc_ffmpeg::with_sound_of(&picture, clip, &joined).map_err(plain));
    let _ = std::fs::remove_file(&picture);
    if let Err(e) = done {
        let _ = std::fs::remove_file(&joined);
        let _ = std::fs::remove_dir(work);
        return Err(e);
    }
    let out = replace(clip, before, &joined, REPLACE_WAIT);
    let _ = std::fs::remove_file(&joined);
    let _ = std::fs::remove_dir(work);
    out
}

pub fn report(done: &Result<Outcome, String>) -> String {
    let one = |s: &str| s.replace(['\n', '\r', '\t'], " ");
    match done {
        Ok(Outcome::Added) => "added".into(),
        Ok(Outcome::Quiet) => "quiet".into(),
        Ok(Outcome::Beside(p)) => format!("beside\t{}", one(&p.to_string_lossy())),
        Err(e) => format!("error\t{}", one(e)),
    }
}

pub fn read_report(line: &str) -> Result<Outcome, String> {
    let line = line.trim();
    let (kind, rest) = line.split_once('\t').unwrap_or((line, ""));
    match kind {
        "added" => Ok(Outcome::Added),
        "quiet" => Ok(Outcome::Quiet),
        "beside" => Ok(Outcome::Beside(PathBuf::from(rest))),
        "error" => Err(rest.to_string()),
        _ => Err("the helper stopped without an answer".into()),
    }
}

/// Each process works in a folder named after itself, see `owner`.
pub fn work_dir(dir: &Path, pid: u32) -> PathBuf {
    dir.join("work").join(pid.to_string())
}

fn side_of(clip: &Path) -> PathBuf {
    let mut name = clip.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.{SIDE}", std::process::id()));
    clip.with_file_name(name)
}

fn owner(name: &str) -> Option<u32> {
    let name = name
        .strip_suffix(SIDE)
        .map_or(name, |n| n.trim_end_matches('.'));
    name.rsplit('.').next()?.parse().ok()
}

fn left_behind(dir: &Path, alive: &impl Fn(u32) -> bool) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            owner(&name).is_none_or(|pid| !alive(pid))
        })
        .map(|e| e.path())
        .collect()
}

/// Removes what a process that was stopped halfway left in the work folder and
/// beside the clips.
pub fn tidy(dir: &Path, clips: &[PathBuf], alive: impl Fn(u32) -> bool) {
    for path in left_behind(&dir.join("work"), &alive) {
        let _ = std::fs::remove_dir_all(&path).or_else(|_| std::fs::remove_file(&path));
    }
    let mut folders: Vec<&Path> = clips.iter().filter_map(|c| c.parent()).collect();
    folders.sort();
    folders.dedup();
    for folder in folders {
        for path in left_behind(folder, &alive) {
            if path.extension().is_some_and(|e| e == SIDE) {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

type Stamp = (u64, SystemTime);

fn stamp(clip: &Path) -> std::io::Result<Stamp> {
    let meta = std::fs::metadata(clip)?;
    Ok((meta.len(), meta.modified()?))
}

pub fn beside(clip: &Path) -> PathBuf {
    let stem = clip
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "clip".into());
    (0..)
        .map(|n| match n {
            0 => clip.with_file_name(format!("{stem}-keys.mp4")),
            n => clip.with_file_name(format!("{stem}-keys-{n}.mp4")),
        })
        .find(|p| !p.exists())
        .unwrap()
}

fn replace(clip: &Path, before: Stamp, new: &Path, wait: Duration) -> Result<Outcome, String> {
    let side = side_of(clip);
    if std::fs::rename(new, &side).is_err() {
        if let Err(e) = std::fs::copy(new, &side) {
            let _ = std::fs::remove_file(&side);
            return Err(format!("could not write next to the clip: {e}"));
        }
    }
    let until = Instant::now() + wait;
    loop {
        match stamp(clip) {
            Ok(now) if now != before => break,
            Ok(_) if std::fs::rename(&side, clip).is_ok() => return Ok(Outcome::Added),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let _ = std::fs::remove_file(&side);
                return Ok(Outcome::Quiet);
            }
            _ if Instant::now() >= until => break,
            _ => std::thread::sleep(Duration::from_millis(500)),
        }
    }
    let to = beside(clip);
    match std::fs::rename(&side, &to) {
        Ok(()) => Ok(Outcome::Beside(to)),
        Err(e) => {
            let _ = std::fs::remove_file(&side);
            Err(format!("could not save the clip with keys: {e}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sc-keys-burn-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_new_file_takes_the_clips_place() {
        let dir = temp("replace");
        let clip = dir.join("clip.mp4");
        let new = dir.join("work.mp4");
        std::fs::write(&clip, b"old").unwrap();
        std::fs::write(&new, b"new").unwrap();
        assert_eq!(
            replace(&clip, stamp(&clip).unwrap(), &new, Duration::ZERO).unwrap(),
            Outcome::Added
        );
        assert_eq!(std::fs::read(&clip).unwrap(), b"new");
        assert!(!side_of(&clip).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_clip_held_open_gets_a_copy_beside_it() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = temp("busy");
        let clip = dir.join("clip.mp4");
        let new = dir.join("work.mp4");
        std::fs::write(&clip, b"old").unwrap();
        std::fs::write(&new, b"new").unwrap();
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&clip)
            .unwrap();
        let before = stamp(&clip).unwrap();
        let out = replace(&clip, before, &new, Duration::from_millis(600)).unwrap();
        drop(held);
        assert_eq!(out, Outcome::Beside(dir.join("clip-keys.mp4")));
        assert_eq!(std::fs::read(&clip).unwrap(), b"old");
        assert_eq!(std::fs::read(dir.join("clip-keys.mp4")).unwrap(), b"new");
        assert!(!side_of(&clip).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_clip_edited_meanwhile_is_kept_and_a_deleted_one_stays_deleted() {
        let dir = temp("changed");
        let clip = dir.join("clip.mp4");
        let new = dir.join("work.mp4");
        std::fs::write(&clip, b"old").unwrap();
        std::fs::write(&new, b"new").unwrap();
        let before = stamp(&clip).unwrap();
        std::fs::write(&clip, b"edited").unwrap();
        let out = replace(&clip, before, &new, Duration::ZERO).unwrap();
        assert_eq!(out, Outcome::Beside(dir.join("clip-keys.mp4")));
        assert_eq!(std::fs::read(&clip).unwrap(), b"edited");
        assert_eq!(std::fs::read(dir.join("clip-keys.mp4")).unwrap(), b"new");

        std::fs::remove_file(dir.join("clip-keys.mp4")).unwrap();
        std::fs::remove_file(&clip).unwrap();
        std::fs::write(&new, b"new").unwrap();
        let out = replace(&clip, before, &new, Duration::ZERO).unwrap();
        assert_eq!(out, Outcome::Quiet);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_what_a_finished_process_left_behind_is_tidied() {
        let dir = temp("tidy");
        let clips = dir.join("clips");
        std::fs::create_dir_all(&clips).unwrap();
        for pid in ["11", "22"] {
            std::fs::create_dir_all(dir.join("work").join(pid)).unwrap();
            std::fs::write(dir.join("work").join(pid).join("joined.mp4"), b"x").unwrap();
        }
        std::fs::write(dir.join("work").join("events.txt"), b"x").unwrap();
        for name in [
            "a.mp4",
            "a.mp4.11.keys-part",
            "a.mp4.22.keys-part",
            "b.mp4.keys-part",
            "33",
        ] {
            std::fs::write(clips.join(name), b"x").unwrap();
        }
        tidy(&dir, &[clips.join("a.mp4"), clips.join("b.mp4")], |pid| {
            pid == 22
        });
        let names = |dir: &Path| {
            let mut all: Vec<String> = std::fs::read_dir(dir)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            all.sort();
            all
        };
        assert_eq!(names(&dir.join("work")), ["22"]);
        assert_eq!(names(&clips), ["33", "a.mp4", "a.mp4.22.keys-part"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn copies_beside_get_a_free_name() {
        let dir = temp("names");
        let clip = dir.join("Game 1.mp4");
        assert_eq!(beside(&clip), dir.join("Game 1-keys.mp4"));
        std::fs::write(dir.join("Game 1-keys.mp4"), b"x").unwrap();
        assert_eq!(beside(&clip), dir.join("Game 1-keys-1.mp4"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn answers_from_the_helper_read_back() {
        for done in [
            Ok(Outcome::Added),
            Ok(Outcome::Quiet),
            Ok(Outcome::Beside(PathBuf::from(r"C:\clips\a b-keys.mp4"))),
            Err("no video stream".to_string()),
        ] {
            assert_eq!(read_report(&format!("{}\r\n", report(&done))), done);
        }
        assert_eq!(read_report(&report(&Err("a\nb".into()))), Err("a b".into()));
        assert!(read_report("").is_err());
    }

    #[test]
    fn the_size_follows_the_clip_height() {
        assert_eq!(scale_for(1080), 1.0);
        assert_eq!(scale_for(2160), 2.0);
        assert!((scale_for(720) - 0.6667).abs() < 0.001);
    }
}
