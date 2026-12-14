//! The one sheet for sending clips: name them, pick a folder in the vault, or
//! pick a friend. Send in SimpleClip, a drop on the vault and Upload clips all
//! come here.

use super::modal::{compress_row, frame_with_footer};
use super::peek;
use super::picker::Target;
use super::thumbs::Source;
use super::{background, file_label, take, App, Slot, Tab};
use crate::look::theme::{self, icon, pal_ui};
use crate::look::widgets::{self, button_if, primary_button, quiet_button, small, Tone};
use crate::media;
use crate::safe;
use crate::vault::Client;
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
    /// Going to the folders for other files, which are kept apart from clips.
    files_mode: bool,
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
            files_mode: folder.as_deref().is_some_and(crate::vault::full_in_files),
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

    /// A name is either left empty, to keep the file\'s own, or can be used.
    fn valid(&self) -> bool {
        self.names
            .iter()
            .all(|n| n.trim().is_empty() || safe::chosen_stem(n).is_some())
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

const SHEET_WIDTH: f32 = 540.0;

fn depth_and_name(folder: &str) -> (usize, String) {
    let depth = folder.matches('/').count();
    let name = match folder {
        "shared" => "Shared".to_string(),
        "mine" => "My folder".to_string(),
        other => other.rsplit('/').next().unwrap_or(other).to_string(),
    };
    (depth, name)
}

/// One folder to pick, indented by how deep it is. The two main places say
/// who can see what is put there.
fn folder_row(ui: &mut egui::Ui, folder: &str, on: bool) -> bool {
    let p = pal_ui(ui);
    let (depth, name) = depth_and_name(folder);
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), egui::Sense::click());
    let fill = if on {
        theme::mix(p.card, p.accent, 0.20)
    } else if response.hovered() {
        p.card_hi
    } else {
        egui::Color32::TRANSPARENT
    };
    ui.painter()
        .rect_filled(rect, egui::Rounding::same(8.0), fill);
    if on {
        ui.painter().rect_stroke(
            rect,
            egui::Rounding::same(8.0),
            egui::Stroke::new(1.0_f32, theme::mix(p.card, p.accent, 0.55)),
        );
    }
    let mut x = rect.left() + 12.0 + depth as f32 * 20.0;
    if theme::has_icons(ui.ctx()) {
        ui.painter().text(
            egui::pos2(x, rect.center().y),
            egui::Align2::LEFT_CENTER,
            icon::FOLDER,
            FontId::new(15.0, theme::icons()),
            if on { p.accent } else { p.text_2 },
        );
        x += 26.0;
    }
    ui.painter().text(
        egui::pos2(x, rect.center().y),
        egui::Align2::LEFT_CENTER,
        name,
        if depth == 0 {
            FontId::new(14.0, theme::semibold())
        } else {
            FontId::proportional(13.5)
        },
        p.text,
    );
    let who = match folder {
        "shared" => "Everyone with a key",
        "mine" => "Only you",
        _ => "",
    };
    if !who.is_empty() {
        ui.painter().text(
            egui::pos2(rect.right() - 12.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            who,
            FontId::proportional(12.0),
            p.text_2,
        );
    }
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.clicked()
}

/// A clip's picture, fitted into `size`, or a tile for other kinds of file.
fn picture(app: &mut App, ui: &mut egui::Ui, file: &Path, size: egui::Vec2) {
    let p = pal_ui(ui);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if !safe::is_media_name(name) {
        return peek::tile(ui, rect, name);
    }
    let round = egui::Rounding::same(8.0);
    ui.painter().rect_filled(rect, round, p.card_hi);
    let source = Source::Local(file.to_path_buf());
    match app.thumbs.get(&source) {
        Some(texture) => {
            let tex = texture.size_vec2();
            let fit = (rect.width() / tex.x).min(rect.height() / tex.y);
            let inner = egui::Rect::from_center_size(rect.center(), tex * fit);
            egui::Image::new(egui::load::SizedTexture::new(texture.id(), inner.size()))
                .rounding(round)
                .paint_at(ui, inner);
        }
        None => {
            if theme::has_icons(ui.ctx()) {
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    icon::CLIPS,
                    FontId::new((rect.height() * 0.3).min(28.0), theme::icons()),
                    p.text_3,
                );
            }
        }
    }
    ui.painter()
        .rect_stroke(rect, round, egui::Stroke::new(1.0_f32, p.line));
}

fn count_text(files: &[PathBuf]) -> String {
    let clips = files
        .iter()
        .filter(|f| {
            f.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(safe::is_clip_name)
        })
        .count();
    let n = files.len();
    let (one, many) = if clips == n {
        ("clip", "clips")
    } else if clips == 0 {
        ("file", "files")
    } else {
        ("item", "items")
    };
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

fn total_text(files: &[PathBuf]) -> String {
    let bytes: u64 = files
        .iter()
        .map(|f| f.metadata().map_or(0, |m| m.len()))
        .sum();
    safe::size_text(bytes)
}

/// The clips on the sheet, each with its picture and a box to rename it. The
/// box stays empty to keep the file's own name. True when Enter was pressed
/// in one.
fn items(app: &mut App, ui: &mut egui::Ui, form: &mut Form) -> bool {
    let p = pal_ui(ui);
    let mut enter = false;
    let one = form.files.len() == 1;
    let files = form.files.clone();
    let card = |ui: &mut egui::Ui, add: &mut dyn FnMut(&mut egui::Ui)| {
        egui::Frame::none()
            .fill(p.bg)
            .rounding(egui::Rounding::same(theme::radius::TILE))
            .stroke(egui::Stroke::new(1.0_f32, p.line))
            .inner_margin(egui::Margin::same(10.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                add(ui);
            });
    };
    let rows = |app: &mut App, ui: &mut egui::Ui, form: &mut Form, enter: &mut bool| {
        for (i, file) in files.iter().enumerate() {
            let own = file_label(file);
            let (stem, ext) = match own.rsplit_once('.') {
                Some((s, e)) if !s.is_empty() => {
                    (s.to_string(), format!(".{}", e.to_ascii_lowercase()))
                }
                _ => (own.clone(), String::new()),
            };
            let bytes = file.metadata().map_or(0, |m| m.len());
            if one {
                // A single clip gets room to be looked at.
                let width = ui.available_width();
                picture(app, ui, file, egui::vec2(width, 150.0));
                ui.add_space(8.0);
            }
            ui.horizontal(|ui| {
                if !one {
                    picture(app, ui, file, egui::vec2(84.0, 48.0));
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&own)
                                    .size(13.5)
                                    .color(p.text)
                                    .family(theme::semibold()),
                            )
                            .truncate(),
                        );
                    });
                    ui.horizontal(|ui| {
                        let hint = widgets::hint(ui, &stem);
                        let name = &mut form.names[i];
                        let edit = ui.add(
                            egui::TextEdit::singleline(name)
                                .hint_text(hint)
                                .char_limit(safe::MAX_CHOSEN)
                                .desired_width(ui.available_width() - 60.0),
                        );
                        if edit.changed() {
                            *name = safe::as_typed(name);
                        }
                        if i == 0 && !form.focused {
                            edit.request_focus();
                            form.focused = true;
                        }
                        *enter |=
                            edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        small(ui, &ext);
                    });
                    small(
                        ui,
                        if form.names[i].is_empty() {
                            format!(
                                "{}  \u{2022}  keeps its name unless you type one",
                                safe::size_text(bytes)
                            )
                        } else {
                            safe::size_text(bytes)
                        },
                    );
                });
            });
            if i + 1 < files.len() {
                ui.add_space(6.0);
                ui.separator();
                ui.add_space(6.0);
            }
        }
    };
    card(ui, &mut |ui| {
        if one {
            rows(app, ui, form, &mut enter);
        } else {
            egui::ScrollArea::vertical()
                .id_salt("send-items")
                .max_height(230.0)
                .auto_shrink([false, true])
                .show(ui, |ui| rows(app, ui, form, &mut enter));
        }
    });
    enter
}

enum Pick {
    Friend(u64, String),
    Upload,
    Invite,
    AddVault,
    Cancel,
}

/// A line of grey print with a faint box behind it, for what the person ought
/// to know before sending.
fn heads_up(ui: &mut egui::Ui, text: &str) {
    let p = pal_ui(ui);
    egui::Frame::none()
        .fill(theme::mix(p.card, p.accent, 0.07))
        .rounding(egui::Rounding::same(theme::radius::CONTROL))
        .stroke(egui::Stroke::new(
            1.0_f32,
            theme::mix(p.card, p.accent, 0.25),
        ))
        .inner_margin(egui::Margin::symmetric(12.0, 9.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            small(ui, text);
        });
}

fn label(ui: &mut egui::Ui, text: &str) {
    let p = pal_ui(ui);
    ui.add_space(14.0);
    ui.label(
        egui::RichText::new(text)
            .size(13.0)
            .color(p.text_2)
            .family(theme::semibold()),
    );
    ui.add_space(2.0);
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
    if let Some((mut folders, problem)) = take(&mut form.listing) {
        // Clips and other files each get only their own folders.
        let roots: Vec<String> = folders
            .iter()
            .filter(|f| !f.contains('/'))
            .cloned()
            .collect();
        if form.files_mode {
            folders.retain(|f| crate::vault::full_in_files(f));
            for root in &roots {
                let top = format!("{root}/{}", crate::vault::FILES_DIR);
                if !folders.contains(&top) {
                    folders.push(top);
                }
            }
            folders.sort_by_key(|f| (f.starts_with("mine"), f.to_lowercase()));
        } else {
            folders.retain(|f| !crate::vault::full_in_files(f));
        }
        if !folders.contains(&form.folder) {
            form.folder = if form.files_mode {
                format!("shared/{}", crate::vault::FILES_DIR)
            } else {
                "shared".into()
            };
        }
        form.folders = folders;
        form.problem = problem;
    }
    let friends: Vec<(u64, String)> = app
        .conns
        .iter()
        .filter(|c| c.verified && !form.for_vault)
        .map(|c| (c.peer.session, c.peer.name.clone()))
        .collect();
    let vault = app.vault.connected() && app.vault.can_write();
    let clips: Vec<PathBuf> = files
        .iter()
        .filter(|f| {
            f.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(safe::is_clip_name)
        })
        .cloned()
        .collect();
    // Clips that are compressed already are not offered it again.
    let library = media::Library::load_cached(&mut app.local_tags);
    let squeezable: Vec<PathBuf> = clips
        .iter()
        .filter(|f| !media::already_compressed(f, library))
        .cloned()
        .collect();
    let form = std::cell::RefCell::new(form);
    let mut pick = None;
    let mut footer_pick = None;
    frame_with_footer(
        ctx,
        "",
        SHEET_WIDTH,
        |ui| {
            let mut form = form.borrow_mut();
            let form = &mut *form;
            let p = pal_ui(ui);
            ui.label(
                egui::RichText::new(format!("Send {}", count_text(&files)))
                    .font(FontId::new(22.0, theme::semibold()))
                    .color(p.text),
            );
            ui.add_space(-2.0);
            small(
                ui,
                if vault {
                    format!("{} in total. Pick where they go.", total_text(&files))
                } else {
                    format!("{} in total.", total_text(&files))
                },
            );
            ui.add_space(10.0);
            if vault {
                if items(app, ui, form) && form.valid() {
                    pick = Some(Pick::Upload);
                }
                label(ui, "Save to");
                egui::Frame::none()
                    .fill(p.bg)
                    .rounding(egui::Rounding::same(theme::radius::TILE))
                    .stroke(egui::Stroke::new(1.0_f32, p.line))
                    .inner_margin(egui::Margin::same(6.0))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("send-folders")
                            .max_height(140.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                for folder in &form.folders {
                                    if folder_row(ui, folder, *folder == form.folder) {
                                        form.folder = folder.clone();
                                    }
                                }
                            });
                    });
                if form.listing.is_some() {
                    small(ui, "Looking for folders\u{2026}");
                }
                if let Some(problem) = &form.problem {
                    small(ui, format!("Couldn't list the folders: {problem}"));
                }
                if !squeezable.is_empty() {
                    label(ui, "Size");
                    egui::Frame::none()
                        .fill(p.bg)
                        .rounding(egui::Rounding::same(theme::radius::TILE))
                        .stroke(egui::Stroke::new(1.0_f32, p.line))
                        .inner_margin(egui::Margin::symmetric(12.0, 10.0))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 6.0;
                            compress_row(app, ui, &mut form.compress, &squeezable);
                            let done = clips.len() - squeezable.len();
                            if done > 0 {
                                small(ui, format!("{done} already compressed, sent as they are."));
                            }
                        });
                }
                ui.add_space(12.0);
                heads_up(
                    ui,
                    if form.folder.starts_with("shared") {
                        "Everyone with a key to this vault can see and download these, and so can \
whoever runs the server. Copies people download stay with them even if you delete it here."
                    } else {
                        "Other members can't see My folder, but whoever runs the server can. \
It is not end-to-end encrypted."
                    },
                );
                if !app.settings.prefs.send_details && !clips.is_empty() {
                    ui.add_space(6.0);
                    small(
                        ui,
                        "Bookmarks and descriptions stay on this PC, as set in Setup.",
                    );
                }
            } else {
                let list: Vec<PathBuf> = files.iter().take(4).cloned().collect();
                for f in &list {
                    ui.horizontal(|ui| {
                        picture(app, ui, f, egui::vec2(64.0, 38.0));
                        ui.vertical(|ui| {
                            ui.label(egui::RichText::new(file_label(f)).size(13.5));
                            small(ui, safe::size_text(f.metadata().map_or(0, |m| m.len())));
                        });
                    });
                }
                if files.len() > 4 {
                    small(ui, format!("and {} more", files.len() - 4));
                }
                ui.add_space(8.0);
                if !app.vault.connected()
                    && quiet_button(ui, Some(icon::FOLDER), "Add a vault").clicked()
                {
                    pick = Some(Pick::AddVault);
                }
            }
            if !friends.is_empty() {
                label(ui, "Or send straight to a friend");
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
        },
        |ui| {
            if !vault {
                return;
            }
            let form = form.borrow();
            let p = pal_ui(ui);
            ui.add_space(14.0);
            let (line, _) =
                ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
            ui.painter().rect_filled(line, 0.0, p.line);
            ui.add_space(12.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let to = format!("Upload to {}", depth_and_name(&form.folder).1);
                if button_if(ui, form.valid(), Tone::Primary, Some(icon::SHARE), &to) {
                    footer_pick = Some(Pick::Upload);
                }
                if quiet_button(ui, None, "Cancel").clicked() {
                    footer_pick = Some(Pick::Cancel);
                }
            });
        },
    );
    let form = form.into_inner();
    let pick = pick.or(footer_pick);
    let mut pick = pick;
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
        Pick::Upload => {
            let chosen = form
                .files
                .into_iter()
                .zip(form.names)
                .map(|(file, name): (PathBuf, String)| (file, safe::chosen_stem(&name)))
                .collect::<Vec<_>>();
            app.upload(chosen, &form.folder, form.compress);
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
        Some(stem) => match file.extension().and_then(|e| e.to_str()) {
            Some(ext) => safe::clean_upload_name(&format!("{stem}.{ext}")),
            None => safe::clean_upload_name(stem),
        },
        None => safe::clean_upload_name(file.file_name()?.to_str()?),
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
    fn a_name_can_stay_empty_but_not_be_unusable() {
        let mut form = Form::new(vec!["a.mp4".into(), "b.mp4".into()], None, true);
        assert_eq!(form.folder, "shared", "Shared is the main place");
        assert!(form.valid(), "empty keeps the file's own name");
        form.names = vec!["one".into(), " - ".into()];
        assert!(!form.valid());
        form.names[1] = "two".into();
        assert!(form.valid());
    }
}
