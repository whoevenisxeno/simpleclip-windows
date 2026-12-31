use crate::app::{ScApp, ToastKind};
use crate::screens::gallery;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub path: PathBuf,
    pub bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Original,
    Trimmed,
    Compressed,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Original => "Original",
            Kind::Trimmed => "Edited",
            Kind::Compressed => "Compressed",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Group {
    pub keep: Vec<Item>,
    pub remove: Vec<Item>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub remove: Vec<Item>,
    pub groups: Vec<Group>,
}

impl Plan {
    pub fn bytes(&self) -> u64 {
        self.remove.iter().map(|i| i.bytes).sum()
    }
}

fn all_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn is_size(s: &str) -> bool {
    s.strip_suffix("mb").is_some_and(all_digits)
}

fn strip_compress(stem: &str) -> Option<&str> {
    let (head, last) = stem.rsplit_once('-')?;
    if is_size(last) {
        return Some(head);
    }
    if all_digits(last) {
        let (earlier, size) = head.rsplit_once('-')?;
        if is_size(size) {
            return Some(earlier);
        }
    }
    None
}

fn strip_trim(stem: &str) -> Option<&str> {
    let (head, last) = stem.rsplit_once('-')?;
    let rest = last.strip_prefix("trim")?;
    (rest.is_empty() || all_digits(rest)).then_some(head)
}

fn source_of(stem: &str) -> Option<&str> {
    strip_compress(stem).or_else(|| strip_trim(stem))
}

pub fn kind_of(path: &Path) -> Kind {
    let stem = stem_of(path);
    if strip_compress(&stem).is_some() {
        Kind::Compressed
    } else if strip_trim(&stem).is_some() {
        Kind::Trimmed
    } else {
        Kind::Original
    }
}

/// The name of the clip a copy was first made from.
pub fn root_of(stem: &str) -> &str {
    let mut current = stem;
    while let Some(source) = source_of(current) {
        current = source;
    }
    current
}

fn stem_of(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase()
}

pub fn plan(items: Vec<Item>) -> Plan {
    let stems: Vec<String> = items.iter().map(|i| stem_of(&i.path)).collect();
    let mut seen: HashMap<&str, usize> = HashMap::new();
    for s in &stems {
        *seen.entry(s.as_str()).or_default() += 1;
    }
    let mut has_descendant: HashSet<&str> = HashSet::new();
    for stem in &stems {
        let mut current = stem.as_str();
        while let Some(source) = source_of(current) {
            has_descendant.insert(source);
            current = source;
        }
    }
    let doomed: Vec<bool> = stems
        .iter()
        .map(|stem| has_descendant.contains(stem.as_str()) && seen.get(stem.as_str()) == Some(&1))
        .collect();
    let remove: Vec<Item> = items
        .iter()
        .zip(&doomed)
        .filter(|(_, d)| **d)
        .map(|(item, _)| item.clone())
        .collect();
    let mut order: Vec<&str> = Vec::new();
    let mut by_root: HashMap<&str, Group> = HashMap::new();
    for ((item, stem), gone) in items.iter().zip(&stems).zip(&doomed) {
        let root = root_of(stem);
        let group = by_root.entry(root).or_insert_with(|| {
            order.push(root);
            Group::default()
        });
        if *gone {
            group.remove.push(item.clone());
        } else {
            group.keep.push(item.clone());
        }
    }
    let groups = order
        .into_iter()
        .filter_map(|root| by_root.remove(root))
        .filter(|g| !g.remove.is_empty())
        .collect();
    Plan { remove, groups }
}

/// What a clean-up did.
#[derive(Debug, Default, PartialEq)]
pub struct Outcome {
    /// Each clip that went, with the copies of it that stay.
    moved: Vec<(Item, Vec<PathBuf>)>,
    /// Clips that could not be moved to the Recycle Bin.
    left: usize,
    /// Clips that stay because a copy of them is broken.
    spared: usize,
}

const SHORTEST: f64 = 0.5;

fn made_from(copy: &str, source: &str) -> bool {
    std::iter::successors(source_of(copy), |s| source_of(s)).any(|s| s == source)
}

/// Whether a copy opens and is as long as it should be. Compressing keeps the
/// length, an edit can change it.
fn plays(copy: &Item, group: &Group, secs: &dyn Fn(&Path) -> Option<f64>) -> bool {
    let Some(len) = secs(&copy.path).filter(|s| *s >= SHORTEST) else {
        return false;
    };
    let stem = stem_of(&copy.path);
    let source = strip_compress(&stem)
        .and_then(|s| group.remove.iter().find(|i| stem_of(&i.path) == s))
        .and_then(|i| secs(&i.path));
    source.is_none_or(|was| (was - len).abs() <= (was * 0.03).max(1.0))
}

fn clean(
    plan: &Plan,
    secs: &dyn Fn(&Path) -> Option<f64>,
    delete: &dyn Fn(&Path) -> bool,
) -> Outcome {
    let mut out = Outcome::default();
    for g in &plan.groups {
        let kept: Vec<(String, &Item, bool)> = g
            .keep
            .iter()
            .map(|k| (stem_of(&k.path), k, plays(k, g, secs)))
            .collect();
        for item in &g.remove {
            let stem = stem_of(&item.path);
            let copies: Vec<_> = kept.iter().filter(|k| made_from(&k.0, &stem)).collect();
            if copies.is_empty() || copies.iter().any(|k| !k.2) {
                out.spared += 1;
            } else if delete(&item.path) {
                let copies = copies.iter().map(|k| k.1.path.clone()).collect();
                out.moved.push((item.clone(), copies));
            } else if item.path.exists() {
                out.left += 1;
            }
        }
    }
    out
}

/// Removes the duplicates that were agreed to, checking the copies first.
pub fn start(app: &mut ScApp) {
    let Some(plan) = app.settings.dupes.take() else {
        return;
    };
    let (tx, rx) = crossbeam_channel::bounded(1);
    let ctx = app.thumbs.ctx.clone();
    std::thread::spawn(move || {
        let _ = tx.send(clean(&plan, &crate::lengths::secs, &gallery::delete));
        ctx.request_repaint();
    });
    app.cleaning = Some(rx);
    app.toast("Checking that the copies play first…", ToastKind::Warn);
}

pub fn poll(app: &mut ScApp) {
    use crossbeam_channel::TryRecvError;
    let out = match app.cleaning.as_ref().map(|rx| rx.try_recv()) {
        None | Some(Err(TryRecvError::Empty)) => return,
        Some(Err(TryRecvError::Disconnected)) => {
            app.cleaning = None;
            app.gallery.rescan();
            app.toast("Couldn’t finish removing duplicates", ToastKind::Error);
            return;
        }
        Some(Ok(out)) => out,
    };
    app.cleaning = None;
    for (item, copies) in &out.moved {
        for copy in copies {
            app.library.inherit(&item.path, copy);
        }
        app.library.forget(&item.path);
        app.thumbs.forget(&item.path);
    }
    app.gallery.rescan();
    let (text, fine) = said(&out);
    app.toast(text, if fine { ToastKind::Ok } else { ToastKind::Warn });
}

fn said(out: &Outcome) -> (String, bool) {
    let clips = |n: usize| match n {
        1 => "1 clip".to_string(),
        n => format!("{n} clips"),
    };
    let mut text = match out.moved.len() {
        0 => "Nothing was removed.".to_string(),
        n => format!(
            "Moved {} to the Recycle Bin ({}).",
            clips(n),
            gallery::size_label(out.moved.iter().map(|(i, _)| i.bytes).sum())
        ),
    };
    if out.left > 0 {
        text += &format!(" {} couldn’t be moved.", clips(out.left));
    }
    if out.spared > 0 {
        text += &format!(
            " {} stayed because a smaller copy doesn’t play properly.",
            clips(out.spared)
        );
    }
    (text, out.left + out.spared == 0)
}

#[cfg(test)]
mod clean_tests {
    use super::*;
    use std::cell::RefCell;

    fn run(clips: &[(&str, Option<f64>)], stuck: &str) -> (Vec<String>, Outcome) {
        let path = |n: &str| PathBuf::from(format!("C:/Clips/{n}.mp4"));
        let known: HashMap<PathBuf, Option<f64>> =
            clips.iter().map(|(n, s)| (path(n), *s)).collect();
        let items = clips.iter().map(|(n, _)| Item {
            path: path(n),
            bytes: 10,
        });
        let gone = RefCell::new(Vec::new());
        let out = clean(&plan(items.collect()), &|p| known[p], &|p| {
            let stem = stem_of(p);
            let went = stem != stuck;
            if went {
                gone.borrow_mut().push(stem);
            }
            went
        });
        (gone.into_inner(), out)
    }

    #[test]
    fn a_copy_that_does_not_open_keeps_everything_it_came_from() {
        let (gone, out) = run(
            &[
                ("a", Some(30.0)),
                ("a-trim", Some(9.0)),
                ("a-trim-10mb", None),
            ],
            "",
        );
        assert!(gone.is_empty());
        assert_eq!(out.spared, 2);
        assert_eq!(
            said(&out),
            (
                "Nothing was removed. 2 clips stayed because a smaller copy doesn’t play properly."
                    .to_string(),
                false
            )
        );
    }

    #[test]
    fn a_compressed_copy_that_was_cut_short_is_not_trusted() {
        assert!(run(&[("a", Some(60.0)), ("a-10mb", Some(20.0))], "")
            .0
            .is_empty());
        assert_eq!(
            run(&[("a", Some(60.0)), ("a-10mb", Some(59.6))], "").0,
            ["a"]
        );
        assert!(run(&[("a", Some(60.0)), ("a-trim", Some(0.1))], "")
            .0
            .is_empty());
        assert_eq!(
            run(&[("a", Some(60.0)), ("a-trim", Some(4.0))], "").0,
            ["a"]
        );
    }

    #[test]
    fn a_broken_original_does_not_hold_up_its_good_copy() {
        assert_eq!(run(&[("a", None), ("a-10mb", Some(30.0))], "").0, ["a"]);
    }

    #[test]
    fn one_group_never_decides_for_another() {
        let (gone, out) = run(
            &[
                ("a", Some(30.0)),
                ("a-10mb", None),
                ("b", Some(30.0)),
                ("b-10mb", Some(30.0)),
            ],
            "",
        );
        assert_eq!(gone, ["b"]);
        assert_eq!(out.spared, 1);
        assert_eq!(out.moved[0].1, [PathBuf::from("C:/Clips/b-10mb.mp4")]);
    }

    #[test]
    fn the_kept_copy_gets_the_note_and_bookmarks_of_what_went() {
        let mut w = crate::app::headless::Window::new("dupes");
        let (a, b) = (w.clip("Ace.mp4"), w.clip("Ace-10mb.mp4"));
        w.app.library.set_note(&a, "the 1v4");
        let id = w.app.library.add_bookmark("Clutch", [1, 2, 3]);
        w.app.library.toggle_bookmark(&a, id);
        let (tx, rx) = crossbeam_channel::bounded(1);
        w.app.cleaning = Some(rx);
        let item = Item {
            path: a.clone(),
            bytes: 10,
        };
        let moved = vec![(item, vec![b.clone()])];
        tx.send(Outcome {
            moved,
            ..Default::default()
        })
        .unwrap();
        w.frame(Vec::new());
        assert_eq!(w.app.library.note(&b), "the 1v4");
        assert_eq!(w.app.library.bookmarks_of(&b).len(), 1);
        assert!(w.app.library.meta(&a).is_none());
        assert!(w.app.toast.is_some());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str) -> Item {
        Item {
            path: PathBuf::from(format!("C:/Clips/{name}.mp4")),
            bytes: 10,
        }
    }

    fn removed(names: &[&str]) -> Vec<String> {
        let plan = plan(names.iter().map(|n| item(n)).collect());
        let mut out: Vec<String> = plan.remove.iter().map(|i| stem_of(&i.path)).collect();
        out.sort();
        out
    }

    #[test]
    fn original_trim_and_compressed_keeps_only_the_compressed_copy() {
        let got = removed(&["sc-apex-1", "sc-apex-1-trim", "sc-apex-1-trim-10mb"]);
        assert_eq!(got, vec!["sc-apex-1", "sc-apex-1-trim"]);
    }

    #[test]
    fn original_and_trim_keeps_the_trim() {
        assert_eq!(removed(&["sc-apex-1", "sc-apex-1-trim"]), vec!["sc-apex-1"]);
    }

    #[test]
    fn a_compressed_original_and_a_separate_trim_drop_only_the_original() {
        let got = removed(&["sc-apex-1", "sc-apex-1-trim", "sc-apex-1-25mb"]);
        assert_eq!(got, vec!["sc-apex-1"]);
    }

    #[test]
    fn a_second_trim_is_a_different_moment_and_is_kept() {
        let got = removed(&[
            "sc-apex-1",
            "sc-apex-1-trim",
            "sc-apex-1-trim2",
            "sc-apex-1-trim-10mb",
        ]);
        assert_eq!(got, vec!["sc-apex-1", "sc-apex-1-trim"]);
    }

    #[test]
    fn numbered_compressions_are_recognised() {
        let got = removed(&["sc-apex-1", "sc-apex-1-10mb-2"]);
        assert_eq!(got, vec!["sc-apex-1"]);
    }

    #[test]
    fn unrelated_clips_are_left_alone() {
        assert!(removed(&["sc-apex-1", "sc-apex-2", "sc-valorant-3-trim"]).is_empty());
    }

    #[test]
    fn two_clips_sharing_a_name_are_never_removed() {
        let mut items = vec![item("Ace"), item("Ace-trim")];
        items.push(Item {
            path: PathBuf::from("D:/Other/Ace.mp4"),
            bytes: 5,
        });
        assert!(plan(items).remove.is_empty());
    }

    #[test]
    fn names_are_matched_without_regard_to_case() {
        assert_eq!(removed(&["Ace", "ace-TRIM"]), vec!["ace"]);
    }

    #[test]
    fn the_plan_adds_up_the_space_freed() {
        let plan = plan(vec![item("a"), item("a-trim")]);
        assert_eq!(plan.remove.len(), 1);
        assert_eq!(plan.bytes(), 10);
    }
}

#[cfg(test)]
mod group_tests {
    use super::*;

    fn item(name: &str, bytes: u64) -> Item {
        Item {
            path: PathBuf::from(format!("C:/Clips/{name}.mp4")),
            bytes,
        }
    }

    #[test]
    fn a_group_shows_what_stays_and_what_goes() {
        let plan = plan(vec![
            item("a", 100),
            item("a-trim", 40),
            item("a-trim-10mb", 10),
            item("other", 5),
        ]);
        assert_eq!(plan.groups.len(), 1);
        let g = &plan.groups[0];
        assert_eq!(g.keep.len(), 1);
        assert_eq!(kind_of(&g.keep[0].path), Kind::Compressed);
        assert_eq!(g.remove.len(), 2);
        assert_eq!(plan.bytes(), 140);
    }

    #[test]
    fn kinds_are_read_from_the_name() {
        assert_eq!(kind_of(Path::new("x/a.mp4")), Kind::Original);
        assert_eq!(kind_of(Path::new("x/a-trim2.mp4")), Kind::Trimmed);
        assert_eq!(kind_of(Path::new("x/a-trim-25mb.mp4")), Kind::Compressed);
    }
}
