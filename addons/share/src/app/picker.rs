//! Choosing clips: your own library, as in Clips, with a tick on each one.

use super::library::{self, Entry, Group, Item, Setup, View};
use super::thumbs::Source;
use super::{vaultui, App};
use crate::look::theme::{self, icon, pal, pal_ui};
use crate::look::widgets::{button_if, quiet_button, small, Tone};
use crate::{media, safe};
use eframe::egui::{self, FontId, RichText};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    /// A folder in the vault, as a full path.
    Vault(String),
    Friend {
        session: u64,
        name: String,
    },
    ShareList,
}

pub struct Picker {
    pub target: Target,
    pub items: Vec<Item>,
    pub view: View,
    /// Make this upload smaller. It starts as set in Setup.
    pub compress: bool,
}

pub fn item_of(c: &media::LocalClip) -> Item {
    Item {
        id: c.path.to_string_lossy().into_owned(),
        name: c.name.clone(),
        game: c.game.clone(),
        taken: c.taken,
        bytes: c.bytes,
        folder: c.folder.clone(),
        tags: c.tags.clone(),
        note: c.note.clone(),
        owner: String::new(),
        dir: false,
        count: 0,
        preview: Source::Local(c.path.clone()),
        can_change: true,
        badge: c.edited.then_some("Edited"),
        new: 0,
    }
}

impl App {
    pub fn open_picker(&mut self, target: Target) {
        let library = media::Library::load();
        let folders = media::clip_folders(&self.settings.clips_dirs);
        let items = media::scan(&folders, &library)
            .iter()
            .map(item_of)
            .collect();
        self.picker = Some(Picker {
            target,
            items,
            view: View::new(Group::Date),
            compress: self.settings.prefs.compress,
        });
    }

    /// Does what the picker was opened for, with these files.
    pub fn picked(&mut self, ctx: &egui::Context, target: &Target, files: Vec<PathBuf>) {
        if files.is_empty() {
            return;
        }
        match target {
            Target::Vault(folder) => {
                let files: Vec<PathBuf> = files
                    .into_iter()
                    .filter(|f| {
                        f.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(crate::safe::is_clip_name)
                    })
                    .collect();
                if files.is_empty() {
                    return self.note(
                        false,
                        "Only clips go here: videos and SimpleClip's own screenshots. Other files go on the Other files page",
                    );
                }
                let compress = self.picker.as_ref().map(|p| p.compress);
                self.open_send(ctx, files, Some(folder.clone()));
                if let Some(compress) = compress {
                    self.set_send_compress(compress);
                }
            }
            Target::Friend { session, name } => self.offer_all(*session, name, &files),
            Target::ShareList => self.add_shares(files),
        }
        self.picker = None;
    }

    pub fn offer_all(&mut self, session: u64, name: &str, files: &[PathBuf]) {
        let mut asked = 0;
        for file in files {
            match self.node.offer(session, file) {
                Ok(()) => asked += 1,
                Err(e) => {
                    self.note(false, e);
                    break;
                }
            }
        }
        if asked > 0 {
            let what = if asked == 1 {
                "a clip".into()
            } else {
                format!("{asked} clips")
            };
            self.note(true, format!("Asked {name} to take {what}"));
        }
    }
}

fn title(target: &Target) -> String {
    match target {
        Target::Vault(folder) => format!("Upload to {}", vaultui::pretty(folder)),
        Target::Friend { name, .. } => format!("Send to {name}"),
        Target::ShareList => "Add to your share list".into(),
    }
}

fn chosen(picker: &Picker) -> (Vec<PathBuf>, u64) {
    let picked: Vec<&Item> = picker
        .items
        .iter()
        .filter(|i| picker.view.selected.contains(&i.id))
        .collect();
    (
        picked.iter().map(|i| PathBuf::from(&i.id)).collect(),
        picked.iter().map(|i| i.bytes).sum(),
    )
}

/// The bar that stays at the bottom while choosing.
pub fn footer(app: &mut App, ctx: &egui::Context, free: bool) {
    let Some(picker) = &app.picker else {
        return;
    };
    let target = picker.target.clone();
    let compress = picker.compress;
    // Clips and other files are uploaded from their own pages.
    let any_file = false;
    let (files, bytes) = chosen(picker);
    let p = pal(ctx);
    let (mut confirm, mut cancel, mut browse) = (false, false, false);
    egui::TopBottomPanel::bottom("picker-footer")
        .frame(
            egui::Frame::none()
                .fill(p.card)
                .stroke(egui::Stroke::new(1.0_f32, p.line))
                .inner_margin(egui::Margin::symmetric(28.0, 12.0)),
        )
        .show(ctx, |ui| {
            ui.add_enabled_ui(free, |ui| {
                ui.horizontal(|ui| {
                    let n = files.len();
                    let word = if n == 1 { "clip" } else { "clips" };
                    let label = match &target {
                        _ if n == 0 => "Tick the clips you want".to_string(),
                        Target::Vault(_) => format!("Continue with {n} {word}"),
                        Target::Friend { name, .. } => format!("Send {n} {word} to {name}"),
                        Target::ShareList => format!("Share {n} {word}"),
                    };
                    confirm = button_if(ui, n > 0, Tone::Primary, Some(icon::SHARE), &label);
                    cancel = quiet_button(ui, None, "Cancel").clicked();
                    if n > 0 {
                        small(ui, format!("{n} {word} ticked, {}", safe::size_text(bytes)));
                    }
                    if matches!(target, Target::Vault(_)) {
                        small(ui, "Names, folder and size come next.");
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        browse = quiet_button(
                            ui,
                            Some(icon::FOLDER),
                            if any_file {
                                "Browse any file\u{2026}"
                            } else {
                                "Browse other files\u{2026}"
                            },
                        )
                        .clicked();
                    });
                });
            });
        });
    if let Some(picker) = &mut app.picker {
        picker.compress = compress;
    }
    if confirm {
        app.picked(ctx, &target, files);
    } else if browse {
        let files = if any_file {
            app.browse_any_files()
        } else {
            app.browse_files()
        };
        app.picked(ctx, &target, files);
    } else if cancel {
        app.picker = None;
    }
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let Some(mut picker) = app.picker.take() else {
        return;
    };
    let p = pal_ui(ui);
    let mut cancel = false;
    ui.horizontal(|ui| {
        cancel = quiet_button(ui, Some(icon::BACK), "Back").clicked();
        ui.label(
            RichText::new(title(&picker.target))
                .font(FontId::new(20.0, theme::semibold()))
                .color(p.text),
        );
    });
    library::toolbar(
        ui,
        &mut picker.view,
        &[
            (Group::Date, "Date"),
            (Group::Game, "Game"),
            (Group::Bookmark, "Bookmark"),
        ],
        |ui| {
            small(ui, format!("{} clips on this PC", picker.items.len()));
        },
    );
    let menu = |_: &[&Item]| Vec::<Entry<()>>::new();
    let setup = Setup {
        picking: true,
        menu: &menu,
        empty: "No clips found in your clips folders. Use Browse other files.",
    };
    let outs = library::show(
        ui,
        &mut picker.view,
        &mut app.thumbs,
        &picker.items,
        "",
        &setup,
    );
    let escape = outs.is_empty()
        && picker.view.selected.is_empty()
        && !ui.ctx().wants_keyboard_input()
        && ui.input(|i| i.key_pressed(egui::Key::Backspace));
    if !cancel && !escape {
        app.picker = Some(picker);
    }
}
