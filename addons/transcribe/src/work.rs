use sc_core::config::Config;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub const MODEL: &str = "parakeet-tdt-0.6b-v3-int8";
pub const TRIES: u32 = 3;
const SKIP: &str = "ai-edited";
const DEEPEST: u8 = 3;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub from: f64,
    pub to: f64,
    pub text: String,
    pub words: Vec<(f64, String)>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Transcript {
    pub clip: String,
    pub bytes: u64,
    pub seconds: f64,
    pub model: String,
    pub text: String,
    pub lines: Vec<Line>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Problem {
    pub bytes: u64,
    pub tries: u32,
    pub error: String,
}

pub type Problems = HashMap<PathBuf, Problem>;

#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub clip: PathBuf,
    pub out: PathBuf,
    pub bytes: u64,
    modified: SystemTime,
}

pub struct Library {
    main: PathBuf,
    extra: Vec<PathBuf>,
    out: PathBuf,
}

impl Library {
    pub fn new(config: &Config, out: PathBuf) -> Self {
        let main = config.save.resolve_dir();
        let extra = config
            .save
            .trim_directory
            .iter()
            .chain(&config.save.library_folders)
            .filter(|d| !d.as_os_str().is_empty() && !d.starts_with(&main))
            .cloned()
            .collect();
        Library { main, extra, out }
    }

    pub fn transcript_of(&self, clip: &Path) -> Option<PathBuf> {
        let inside = match clip.strip_prefix(&self.main) {
            Ok(rest) => rest.to_path_buf(),
            Err(_) => self.extra.iter().find_map(|d| {
                let rest = clip.strip_prefix(d).ok()?;
                Some(Path::new(d.file_name()?).join(rest))
            })?,
        };
        let mut name = inside.file_name()?.to_os_string();
        name.push(".json");
        Some(self.out.join(inside.with_file_name(name)))
    }

    pub fn forget_deleted(&self) {
        let mut files = Vec::new();
        find(&self.out, 0, &["json"], &mut files);
        for file in files {
            let Some(clip) = read(&file).map(|t| PathBuf::from(t.clip)) else {
                continue;
            };
            let reachable = std::iter::once(&self.main)
                .chain(&self.extra)
                .any(|d| clip.starts_with(d) && d.is_dir());
            if reachable
                && self.transcript_of(&clip).as_ref() == Some(&file)
                && matches!(clip.try_exists(), Ok(false))
                && std::fs::remove_file(&file).is_ok()
            {
                let _ = file.parent().map(std::fs::remove_dir);
            }
        }
    }

    pub fn pending(&self, problems: &Problems) -> Vec<Job> {
        let mut clips = Vec::new();
        for dir in std::iter::once(&self.main).chain(&self.extra) {
            find(dir, 0, &["mp4", "mkv"], &mut clips);
        }
        clips.sort();
        clips.dedup();
        let mut jobs: Vec<Job> = clips
            .into_iter()
            .filter_map(|clip| {
                let meta = std::fs::metadata(&clip).ok()?;
                Some(Job {
                    out: self.transcript_of(&clip)?,
                    bytes: meta.len(),
                    modified: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                    clip,
                })
            })
            .filter(|j| wanted(j, problems))
            .collect();
        jobs.sort_by_key(|j| std::cmp::Reverse(j.modified));
        jobs
    }
}

fn find(dir: &Path, depth: u8, kinds: &[&str], out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for path in entries.flatten().map(|e| e.path()) {
        if path.is_dir() {
            if depth < DEEPEST && path.file_name().is_some_and(|n| n != SKIP) {
                find(&path, depth + 1, kinds, out);
            }
        } else if path
            .extension()
            .is_some_and(|e| kinds.iter().any(|k| e.eq_ignore_ascii_case(k)))
        {
            out.push(path);
        }
    }
}

fn wanted(job: &Job, problems: &Problems) -> bool {
    if problems
        .get(&job.clip)
        .is_some_and(|p| p.bytes == job.bytes && p.tries >= TRIES)
    {
        return false;
    }
    read(&job.out).is_none_or(|t| t.bytes != job.bytes)
}

pub fn read(path: &Path) -> Option<Transcript> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

pub fn write<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    std::fs::write(&tmp, serde_json::to_vec(value)?)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library(name: &str) -> (PathBuf, Library) {
        let root =
            std::env::temp_dir().join(format!("sc-transcribe-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut config = Config::default();
        config.save.directory = Some(root.join("clips"));
        config.save.library_folders = vec![root.join("more")];
        let library = Library::new(&config, root.join("out"));
        (root, library)
    }

    fn put(path: PathBuf, bytes: usize) -> PathBuf {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, vec![0; bytes]).unwrap();
        path
    }

    fn names(jobs: &[Job]) -> Vec<String> {
        let mut out: Vec<String> = jobs
            .iter()
            .map(|j| j.clip.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        out.sort();
        out
    }

    fn done(job: &Job, lines: Vec<Line>) {
        let t = Transcript {
            clip: job.clip.to_string_lossy().replace('\\', "/"),
            bytes: job.bytes,
            seconds: 1.0,
            model: MODEL.into(),
            text: String::new(),
            lines,
        };
        write(&job.out, &t).unwrap();
    }

    #[test]
    fn only_clips_without_a_matching_transcript_are_pending() {
        let (root, library) = library("pending");
        put(root.join("clips/game/a.mp4"), 10);
        let b = put(root.join("clips/game/b.MKV"), 10);
        put(root.join("clips/game/shot.png"), 10);
        put(root.join("clips/ai-edited/edit.mp4"), 10);
        put(root.join("more/c.mp4"), 10);
        let none = Problems::new();
        let jobs = library.pending(&none);
        assert_eq!(names(&jobs), ["a.mp4", "b.MKV", "c.mp4"]);

        for j in &jobs {
            done(j, Vec::new());
        }
        assert!(library.pending(&none).is_empty());

        put(b, 11);
        assert_eq!(names(&library.pending(&none)), ["b.MKV"]);
        std::fs::write(root.join("out/game/a.mp4.json"), "{half").unwrap();
        assert_eq!(names(&library.pending(&none)), ["a.mp4", "b.MKV"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_clip_that_keeps_failing_is_left_alone_until_it_changes() {
        let (root, library) = library("failing");
        let clip = put(root.join("clips/a.mp4"), 10);
        let problem = |tries| {
            let p = Problem {
                bytes: 10,
                tries,
                error: "broken".into(),
            };
            Problems::from([(clip.clone(), p)])
        };
        assert_eq!(library.pending(&problem(TRIES - 1)).len(), 1);
        assert!(library.pending(&problem(TRIES)).is_empty());
        put(clip.clone(), 12);
        assert_eq!(library.pending(&problem(TRIES)).len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_transcript_goes_when_its_clip_does_but_not_when_the_folder_is_away() {
        let (root, library) = library("deleted");
        let a = put(root.join("clips/game/a.mp4"), 10);
        put(root.join("clips/game/b.mp4"), 10);
        put(root.join("clips/solo/c.mp4"), 10);
        put(root.join("more/d.mp4"), 10);
        for j in library.pending(&Problems::new()) {
            done(&j, Vec::new());
        }
        let there = |p: &str| root.join("out").join(p).exists();
        library.forget_deleted();
        assert!(there("game/a.mp4.json") && there("solo/c.mp4.json") && there("more/d.mp4.json"));

        std::fs::remove_file(a).unwrap();
        std::fs::remove_dir_all(root.join("clips/solo")).unwrap();
        std::fs::rename(root.join("more"), root.join("unplugged")).unwrap();
        library.forget_deleted();
        assert!(!there("game/a.mp4.json") && there("game/b.mp4.json"));
        assert!(!there("solo") && there("more/d.mp4.json"));

        std::fs::rename(root.join("clips"), root.join("gone")).unwrap();
        library.forget_deleted();
        assert!(there("game/b.mp4.json"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn transcripts_mirror_the_library_folders() {
        let (root, library) = library("mirror");
        let at = |p: &str| library.transcript_of(&root.join(p));
        assert_eq!(
            at("clips/waterfox/a.mp4"),
            Some(root.join("out/waterfox/a.mp4.json"))
        );
        assert_eq!(at("more/x/c.mp4"), Some(root.join("out/more/x/c.mp4.json")));
        assert_eq!(at("elsewhere/c.mp4"), None);
    }
}
