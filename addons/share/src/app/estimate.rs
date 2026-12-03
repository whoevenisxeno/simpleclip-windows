//! What an upload is expected to cost, shown before it starts.

use super::{background, take, App, Slot};
use crate::look::widgets::small;
use crate::{decoder, safe, speed};
use eframe::egui;
use sc_ffmpeg::Source;
use std::collections::HashMap;
use std::path::PathBuf;

type Read = Vec<(PathBuf, Option<Source>)>;

/// What has been read about files, so each is read once.
#[derive(Default)]
pub struct Facts {
    known: HashMap<PathBuf, Option<Source>>,
    reading: Option<Slot<Read>>,
}

fn read(file: PathBuf) -> (PathBuf, Option<Source>) {
    let video = file
        .extension()
        .is_some_and(|e| !e.eq_ignore_ascii_case("png") && !e.eq_ignore_ascii_case("jpg"));
    let source = (video && decoder::present())
        .then(|| sc_ffmpeg::source_facts(&file).ok())
        .flatten();
    (file, source)
}

impl Facts {
    /// What is already known about a file, without reading it.
    pub fn get(&self, file: &std::path::Path) -> Option<&Source> {
        self.known.get(file).and_then(Option::as_ref)
    }
}

/// One line: the size now, the size to send and about how long it will take.
pub fn line(app: &mut App, ui: &mut egui::Ui, files: &[PathBuf], compress: bool) {
    if let Some(got) = take(&mut app.facts.reading) {
        app.facts.known.extend(got);
    }
    let unread: Vec<PathBuf> = files
        .iter()
        .filter(|f| !app.facts.known.contains_key(*f))
        .cloned()
        .collect();
    if !unread.is_empty() {
        if app.facts.reading.is_none() {
            app.facts.reading = Some(background(ui.ctx(), move || {
                unread.into_iter().map(read).collect()
            }));
        }
        small(ui, "Working out the size\u{2026}");
        return;
    }
    let prefs = &app.settings.prefs;
    let how = compress.then(|| (prefs.quality, prefs.fps_limit()));
    let rates = app.settings.rates;
    let guesses: Vec<speed::Guess> = files
        .iter()
        .map(|f| {
            let bytes = f.metadata().map_or(0, |m| m.len());
            let source = app.facts.known.get(f).and_then(Option::as_ref);
            speed::guess(bytes, source, how, &rates)
        })
        .collect();
    let before: u64 = guesses.iter().map(|g| g.before).sum();
    let after: u64 = guesses.iter().map(|g| g.after).sum();
    let size = if after < before {
        format!(
            "{} \u{2192} about {}",
            safe::size_text(before),
            safe::size_text(after)
        )
    } else if compress {
        format!("{}, already small enough", safe::size_text(before))
    } else {
        safe::size_text(before)
    };
    let time = match speed::total_secs(&guesses, &rates) {
        Some(secs) => format!(
            "about {} at {}/s",
            speed::time_text(secs),
            safe::size_text(rates.upload as u64)
        ),
        None => "time shows once one upload has been measured".to_string(),
    };
    small(ui, format!("{size}  \u{2022}  {time}"));
}
