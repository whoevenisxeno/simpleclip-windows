//! Which things in the vault you haven't seen yet. A file is new when someone
//! else added it after this PC first listed the vault, and stays new until
//! its card has been in front of you for a moment.

use crate::data;
use crate::vault::Entry;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// How long a card has to stay on screen to count as seen.
const LOOK: Duration = Duration::from_secs(3);
/// A longer pause between frames means the page was away, so the looking
/// starts over.
const GAP: Duration = Duration::from_millis(1500);

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Place {
    /// Anything added up to this time was there before we started counting.
    since: u64,
    seen: BTreeSet<String>,
}

#[derive(Default)]
pub struct Fresh {
    file: Option<PathBuf>,
    /// By vault address and root.
    places: BTreeMap<String, Place>,
    looking: HashMap<String, Instant>,
    last: Option<Instant>,
}

/// Stays the same when a file is moved or renamed, so neither makes it new.
pub fn mark(e: &Entry) -> String {
    format!("{}:{}", e.added, e.sha)
}

impl Fresh {
    pub fn load() -> Self {
        Self::at(data::dir().join("seen.json"))
    }

    fn at(file: PathBuf) -> Self {
        let places = std::fs::read_to_string(&file)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        Self {
            file: Some(file),
            places,
            ..Default::default()
        }
    }

    fn save(&self) {
        let Some(file) = &self.file else { return };
        let tmp = file.with_extension("tmp");
        // Losing this only brings a few labels back, so failing is quiet.
        let _ = std::fs::write(
            &tmp,
            serde_json::to_string(&self.places).unwrap_or_default(),
        )
        .and_then(|()| std::fs::rename(&tmp, file));
    }

    /// Takes note of a listing. The first one of a place counts as seen, or
    /// everything would be new.
    pub fn listed(&mut self, place: &str, entries: &[Entry]) {
        if self.places.contains_key(place) {
            return;
        }
        let since = entries
            .iter()
            .filter(|e| !e.dir)
            .map(|e| e.added)
            .max()
            .unwrap_or(0);
        self.places.insert(
            place.to_string(),
            Place {
                since,
                seen: BTreeSet::new(),
            },
        );
        self.save();
    }

    pub fn is_new(&self, place: &str, e: &Entry, me: &str) -> bool {
        !e.dir
            && e.owner != me
            && self
                .places
                .get(place)
                .is_some_and(|p| e.added > p.since && !p.seen.contains(&mark(e)))
    }

    /// Called every frame with the new files in front of you right now.
    pub fn look(&mut self, place: &str, marks: &[String], now: Instant) {
        if self.last.is_some_and(|t| now.duration_since(t) > GAP) {
            self.looking.clear();
        }
        self.last = Some(now);
        self.looking.retain(|m, _| marks.contains(m));
        let Some(known) = self.places.get_mut(place) else {
            return;
        };
        let mut changed = false;
        for m in marks {
            let from = *self.looking.entry(m.clone()).or_insert(now);
            if now.duration_since(from) >= LOOK {
                changed |= known.seen.insert(m.clone());
            }
        }
        if changed {
            self.save();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, owner: &str, added: u64) -> Entry {
        Entry {
            name: name.into(),
            path: name.into(),
            owner: owner.into(),
            added,
            sha: name.into(),
            ..Default::default()
        }
    }

    fn watch(fresh: &mut Fresh, marks: &[String], from: Instant, millis: u64) {
        for t in (0..=millis).step_by(500) {
            fresh.look("v", marks, from + Duration::from_millis(t));
        }
    }

    #[test]
    fn only_what_others_add_later_is_new_until_it_has_been_looked_at() {
        let path = std::env::temp_dir().join(format!("sc-seen-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut f = Fresh::at(path.clone());
        let old = file("old.mp4", "sam", 100);
        f.listed("v", std::slice::from_ref(&old));
        assert!(!f.is_new("v", &old, "me"));

        let theirs = file("theirs.mp4", "sam", 200);
        let mine = file("mine.mp4", "me", 200);
        f.listed("v", &[old.clone(), theirs.clone(), mine.clone()]);
        assert!(f.is_new("v", &theirs, "me"));
        assert!(!f.is_new("v", &mine, "me"));

        let marks = [mark(&theirs)];
        let start = Instant::now();
        // A glance is not enough.
        watch(&mut f, &marks, start, 2000);
        assert!(f.is_new("v", &theirs, "me"));
        // Going away and coming back starts over.
        watch(&mut f, &marks, start + Duration::from_secs(60), 2000);
        assert!(f.is_new("v", &theirs, "me"));
        watch(&mut f, &marks, start + Duration::from_secs(120), 3000);
        assert!(!f.is_new("v", &theirs, "me"));

        // Remembered next time, and after it is moved.
        let mut again = Fresh::at(path.clone());
        again.listed("v", &[]);
        let mut moved = theirs.clone();
        moved.path = "folder/theirs.mp4".into();
        assert!(!again.is_new("v", &moved, "me"));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn scrolling_a_card_away_resets_its_time() {
        let mut f = Fresh::default();
        f.listed("v", &[]);
        let theirs = file("a.mp4", "sam", 5);
        let marks = [mark(&theirs)];
        let start = Instant::now();
        watch(&mut f, &marks, start, 2000);
        f.look("v", &[], start + Duration::from_millis(2500));
        watch(&mut f, &marks, start + Duration::from_millis(3000), 2000);
        assert!(f.is_new("v", &theirs, "me"));
    }
}
