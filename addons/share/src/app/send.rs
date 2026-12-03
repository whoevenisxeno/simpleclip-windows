//! The one sheet for sending clips: name them, pick a folder in the vault, or
//! pick a friend. Send in SimpleClip, a drop on the vault and Upload clips all
//! come here.

use super::modal::{compress_row, frame};
use super::picker::Target;
use super::{background, file_label, take, vaultui, App, Slot, Tab};
use crate::look::theme::{self, icon, pal_ui};
use crate::look::widgets::{self, button_if, primary_button, quiet_button, small, Tone};
use crate::vault::Client;
use crate::{notice, safe};
use eframe::egui::{self, FontId};
use std::path::{Path, PathBuf};

/// Vault folders as full paths, and what went wrong while listing them.
type Folders = (Vec<String>, Option<String>);

/// What has been chosen so far for the clips on the sheet.
pub struct Form {
    files: Vec<PathBuf>,
    names: Vec<String>,
    /// A full path in the vault.
    folder: String,
    compress: bool,
    /// Where it was opened from the vault page, friends are not offered.
    for_vault: bool,
    folders: Vec<String>,
    listing: Option<Slot<Folders>>,
    problem: Option<String>,
    focused: bool,
}

fn list_folders(client: &Client) -> Folders {
    let mut out = Vec::new();
    let mut problem = None;
    for root in ["shared", "mine"] {
        out.push(root.to_string());
        match client.all(root) {
            Ok(entries) => {
                let mut inside: Vec<String> = entries
                    .into_iter()
                    .filter(|e| e.dir)
                    .map(|e| format!("{root}/{}", e.path))
                    .collect();
                inside.sort_by_key(|p| p.to_lowercase());
                out.extend(inside);
            }
            // Not everyone has a folder of their own, so only Shared matters.
            Err(e) if root == "shared" => problem = Some(e),
            Err(_) => {
                out.pop();
            }
        }
    }
    (out, problem)
}

impl Form {
    fn new(files: Vec<PathBuf>, folder: Option<String>, compress: bool) -> Self {
        Self {
            names: vec![String::new(); files.len()],
            files,
            for_vault: folder.is_some(),
            folder: folder.unwrap_or_else(|| "shared".into()),
            compress,
            folders: vec!["shared".into(), "mine".into()],
            listing: None,
            problem: None,
            focused: false,
        }
    }

    /// Made-up folders, for the screenshots.
    pub fn demo(files: Vec<PathBuf>) -> Self {
        let mut form = Self::new(files, None, true);
        form.folders = [
            "shared",
            "shared/Best of November",
            "shared/Tournament",
            "shared/Tournament/finals",
            "mine",
            "mine/keep",
        ]
        .map(String::from)
        .to_vec();
        form.names = vec!["triple-kill".into(), "my-ace".into()];
        form
    }

    /// Every clip has a name that can be used.
    fn named(&self) -> bool {
        self.names.iter().all(|n| safe::chosen_stem(n).is_some())
    }
}

impl App {
    /// Asks what to call these clips and where they go. `folder` is given when
    /// the question comes from the vault page.
    pub fn open_send(&mut self, ctx: &egui::Context, files: Vec<PathBuf>, folder: Option<String>) {
        let compress = self.settings.prefs.compress;
        let mut form = Form::new(files.clone(), folder, compress);
        if let Some(client) = self.vault.client() {
            form.listing = Some(background(ctx, move || list_folders(&client)));
        }
        self.send = Some(files);
        self.form = Some(form);
    }

    /// Carries over the choice made while ticking clips.
    pub fn set_send_compress(&mut self, on: bool) {
        if let Some(form) = &mut self.form {
            form.compress = on;
        }
    }
}

fn depth_and_name(folder: &str) -> (usize, String) {
    let depth = folder.matches('/').count();
    let name = match folder {
        "shared" => "Shared".to_string(),
        "mine" => "My folder".to_string(),
        other => other.rsplit('/').next().unwrap_or(other).to_string(),
    };
    (depth, name)
}

/// One folder to pick, indented by how deep it is.
fn folder_row(ui: &mut egui::Ui, folder: &str, on: bool) -> bool {
    let p = pal_ui(ui);
    let (depth, name) = depth_and_name(folder);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), egui::Sense::click());
    let fill = if on {
        theme::mix(p.card, p.accent, 0.22)
    } else if response.hovered() {
        p.card_hi
    } else {
        egui::Color32::TRANSPARENT
    };
    ui.painter()
        .rect_filled(rect, egui::Rounding::same(7.0), fill);
    let x = rect.left() + 10.0 + depth as f32 * 18.0;
    let font = if depth == 0 {
        FontId::new(14.0, theme::semibold())
    } else {
        FontId::proportional(13.5)
    };
    ui.painter().text(
        egui::pos2(x, rect.center().y),
        egui::Align2::LEFT_CENTER,
        name,
        font,
        p.text,
    );
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.clicked()
}

/// The name boxes. True when Enter was pressed in one.
fn names(ui: &mut egui::Ui, form: &mut Form) -> bool {
    let mut enter = false;
    let one = form.files.len() == 1;
    for (i, (file, name)) in form.files.iter().zip(&mut form.names).enumerate() {
        if !one {
            small(ui, file_label(file));
        }
        ui.horizontal(|ui| {
            let ext = file
                .extension()
                .map(|e| format!(".{}", e.to_string_lossy().to_ascii_lowercase()))
                .unwrap_or_default();
            let hint = widgets::hint(ui, "Name this clip");
            let edit = ui.add(
                egui::TextEdit::singleline(name)
                    .hint_text(hint)
                    .char_limit(safe::MAX_CHOSEN)
                    .desired_width(ui.available_width() - 56.0),
            );
            if edit.changed() {
                *name = safe::as_typed(name);
            }
            if i == 0 && !form.focused {
                edit.request_focus();
                form.focused = true;
            }
            enter |= edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            small(ui, ext);
        });
    }
    enter
}

enum Pick {
    Friend(u64, String),
    /// Upload, under the typed names or the ones the files have.
    Upload {
        named: bool,
    },
    Invite,
    AddVault,
    Cancel,
}

pub fn sheet(app: &mut App, ctx: &egui::Context) {
    let Some(files) = app.send.clone() else {
        app.form = None;
        return;
    };
    // Clips handed over by SimpleClip arrive without a form.
    if app.form.as_ref().is_none_or(|f| f.files != files) {
        app.open_send(ctx, files.clone(), None);
    }
    let Some(mut form) = app.form.take() else {
        return;
    };
    if let Some((folders, problem)) = take(&mut form.listing) {
        if !folders.contains(&form.folder) {
            form.folder = "shared".into();
        }
        form.folders = folders;
        form.problem = problem;
    }
    let title = match files.as_slice() {
        [_] => "Send this clip".to_string(),
        many => format!("Send {} clips", many.len()),
    };
    let friends: Vec<(u64, String)> = app
        .conns
        .iter()
        .filter(|c| c.verified && !form.for_vault)
        .map(|c| (c.peer.session, c.peer.name.clone()))
        .collect();
    let vault = app.vault.connected() && app.vault.can_write();
    let mut pick = None;
    frame(ctx, &title, 480.0, |ui| {
        if vault {
            small(ui, "Name (spaces become -)");
            if names(ui, &mut form) && form.named() {
                pick = Some(Pick::Upload { named: true });
            }
            ui.add_space(8.0);
            small(ui, "Save to");
            egui::ScrollArea::vertical()
                .id_salt("send-folders")
                .max_height(156.0)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    for folder in &form.folders {
                        if folder_row(ui, folder, *folder == form.folder) {
                            form.folder = folder.clone();
                        }
                    }
                });
            if form.listing.is_some() {
                small(ui, "Looking for folders\u{2026}");
            }
            if let Some(problem) = &form.problem {
                small(ui, format!("Couldn't list the folders: {problem}"));
            }
            ui.add_space(6.0);
            compress_row(app, ui, &mut form.compress, &files);
            small(
                ui,
                if form.folder.starts_with("shared") {
                    notice::UPLOAD_SHARED
                } else {
                    notice::UPLOAD_MINE
                },
            );
            if !app.settings.prefs.send_details {
                small(
                    ui,
                    "Bookmarks and descriptions stay on this PC, as set in Setup.",
                );
            }
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                let to = format!("Upload to {}", depth_and_name(&form.folder).1);
                if button_if(ui, form.named(), Tone::Primary, Some(icon::SHARE), &to) {
                    pick = Some(Pick::Upload { named: true });
                }
                if quiet_button(ui, None, "Use default name").clicked() {
                    pick = Some(Pick::Upload { named: false });
                }
                if quiet_button(ui, None, "Cancel").clicked() {
                    pick = Some(Pick::Cancel);
                }
            });
        } else {
            for f in files.iter().take(4) {
                small(ui, file_label(f));
            }
            if !app.vault.connected()
                && quiet_button(ui, Some(icon::FOLDER), "Add a vault").clicked()
            {
                pick = Some(Pick::AddVault);
            }
        }
        if !friends.is_empty() {
            ui.add_space(8.0);
            small(ui, "Or send straight to a friend");
            for (session, name) in &friends {
                if primary_button(ui, Some(icon::SHARE), &format!("Send to {name}")).clicked() {
                    pick = Some(Pick::Friend(*session, name.clone()));
                }
            }
        } else if !form.for_vault
            && quiet_button(ui, Some(icon::SHARE), "Connect to a friend").clicked()
        {
            pick = Some(Pick::Invite);
        }
        if !vault && quiet_button(ui, None, "Cancel").clicked() {
            pick = Some(Pick::Cancel);
        }
    });
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        pick = Some(Pick::Cancel);
    }
    let Some(pick) = pick else {
        app.form = Some(form);
        return;
    };
    app.send = None;
    match pick {
        Pick::Friend(session, name) => {
            app.picked(ctx, &Target::Friend { session, name }, files);
            app.back_to_clips();
        }
        Pick::Upload { named } => {
            let chosen = form
                .files
                .into_iter()
                .zip(form.names)
                .map(|(file, name): (PathBuf, String)| {
                    let name = named.then(|| safe::chosen_stem(&name)).flatten();
                    (file, name)
                })
                .collect::<Vec<_>>();
            app.upload(chosen, &form.folder, form.compress);
            app.note(
                true,
                format!("Uploading to {}", vaultui::pretty(&form.folder)),
            );
            app.back_to_clips();
        }
        // These need more from the page, so the clips wait there.
        Pick::AddVault => {
            app.ready = files;
            app.tab = Tab::Vault;
        }
        Pick::Invite => {
            app.ready = files;
            app.tab = Tab::Friends;
        }
        Pick::Cancel => app.back_to_clips(),
    }
}

/// The file name a clip gets in the vault: the one chosen, keeping the file's
/// own kind.
pub fn upload_name(file: &Path, chosen: Option<&str>) -> Option<String> {
    match chosen {
        Some(stem) => {
            let ext = file.extension()?.to_str()?;
            safe::clean_name(&format!("{stem}.{ext}"))
        }
        None => safe::clean_name(file.file_name()?.to_str()?),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chosen_name_keeps_the_files_kind() {
        let file = Path::new("C:/clips/sc-apex-20261203.MP4");
        assert_eq!(
            upload_name(file, Some("triple-kill")).as_deref(),
            Some("triple-kill.mp4")
        );
        assert_eq!(
            upload_name(file, None).as_deref(),
            Some("sc-apex-20261203.mp4")
        );
    }

    #[test]
    fn every_clip_needs_a_name_unless_the_default_is_used() {
        let mut form = Form::new(vec!["a.mp4".into(), "b.mp4".into()], None, true);
        assert_eq!(form.folder, "shared", "Shared is the main place");
        assert!(!form.named());
        form.names = vec!["one".into(), " - ".into()];
        assert!(!form.named());
        form.names[1] = "two".into();
        assert!(form.named());
    }
}
