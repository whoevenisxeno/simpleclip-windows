//! The first-run agreement and the Safety tab.

use super::modal::Dialog;
use super::App;
use crate::data::{self, Friend};
use crate::look::theme::{self, pal_ui};
use crate::look::widgets::{self, button_if, quiet_button, small, Section, Tone};
use crate::notice;
use eframe::egui::{self, FontId, RichText};

/// Laid out like SimpleClip's setup guide.
pub fn first_run(app: &mut App, ui: &mut egui::Ui, ctx: &egui::Context) {
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        let width = ui.available_width().min(620.0);
        let side = (ui.available_width() - width) / 2.0;
        ui.horizontal(|ui| {
            ui.add_space(side);
            ui.vertical(|ui| {
                ui.set_width(width);
                let p = pal_ui(ui);
                ui.add_space(12.0);
                ui.label(RichText::new("Before you use Clip sharing").font(FontId::new(30.0, theme::semibold())).color(p.text));
                ui.label(RichText::new("It connects your PC to other computers. Read each one and switch it on to continue.").color(p.text_2));
                ui.add_space(12.0);
                widgets::section(ui, None, |s| {
                    for (i, (title, text)) in notice::AGREE.iter().enumerate() {
                        s.full(|ui| {
                            ui.horizontal(|ui| {
                                let text_width = ui.available_width() - 72.0;
                                ui.vertical(|ui| {
                                    ui.set_width(text_width);
                                    ui.spacing_mut().item_spacing.y = 3.0;
                                    ui.add(egui::Label::new(RichText::new(*title).font(FontId::new(14.5, theme::semibold()))).wrap());
                                    small(ui, *text);
                                });
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    widgets::toggle(ui, &mut app.agree[i]).on_hover_text("I understand");
                                });
                            });
                        });
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                    let all = app.agree.iter().all(|a| *a);
                    if button_if(ui, all, Tone::Primary, None, "I understand, continue") {
                        app.settings.terms = data::TERMS;
                        app.store();
                    }
                    if !app.is_page() && quiet_button(ui, None, "Close").clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
            });
        });
    });
}

fn people(s: &mut Section, list: &mut Vec<Friend>, empty: &str, action: &str) -> bool {
    if list.is_empty() {
        s.full(|ui| small(ui, empty));
    }
    let mut remove = None;
    for (i, f) in list.iter().enumerate() {
        let id = f
            .key_bytes()
            .map(|k| crate::wire::fingerprint(&k))
            .unwrap_or_default();
        s.row(&f.name, &id, |ui| {
            if quiet_button(ui, None, action).clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        list.remove(i);
    }
    remove.is_some()
}

fn text_rows(s: &mut Section, title: &str, text: &str) {
    s.full(|ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        ui.add(
            egui::Label::new(RichText::new(title).font(FontId::new(14.0, theme::semibold())))
                .wrap(),
        );
        small(ui, text);
    });
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    super::heading(
        app,
        ui,
        "Safety",
        "Who can reach you, what is stored, and what to watch out for.",
    );
    widgets::section(ui, Some("Received clips"), |s| {
        let folder = app.settings.download_dir().display().to_string();
        s.row("Save them in", &folder, |ui| {
            if quiet_button(ui, None, "Change\u{2026}").clicked() {
                if let Some(d) = rfd::FileDialog::new().pick_folder() {
                    app.settings.download_dir = Some(d);
                    app.store();
                }
            }
            if app.settings.download_dir.is_some()
                && quiet_button(ui, None, "Use the default").clicked()
            {
                app.settings.download_dir = None;
                app.store();
            }
        });
    });
    widgets::section(ui, Some("Always allowed"), |s| {
        if people(
            s,
            &mut app.settings.friends,
            "Nobody. Everyone has to ask.",
            "Remove",
        ) {
            app.store();
        }
    });
    widgets::section(ui, Some("Blocked"), |s| {
        if people(
            s,
            &mut app.settings.blocked,
            "Nobody is blocked.",
            "Unblock",
        ) {
            app.store();
        }
        s.full(|ui| small(ui, "Blocking goes by sharing key. Someone determined can make a new one, so still check who is asking."));
    });
    widgets::section(ui, Some("Warnings"), |s| {
        for (title, text) in notice::AGREE {
            text_rows(s, title, text);
        }
        for (title, text) in [
            ("Opening a port", notice::OPEN_PORT),
            ("Opening your router", notice::ROUTER),
            ("Connecting by address", notice::TYPED_ADDRESS),
            ("Vaults", notice::VAULT_JOIN),
        ] {
            text_rows(s, title, text);
        }
    });
    widgets::section(ui, Some("Privacy and removal"), |s| {
        text_rows(s, "What is stored", notice::PRIVACY);
        text_rows(s, "Removing the add-on", notice::REMOVE);
        s.row(
            "Delete all sharing data",
            "Your identity, friend lists and vault key. Clips stay.",
            |ui| {
                if quiet_button(ui, None, "Delete\u{2026}").clicked() {
                    app.dialog = Some(Dialog::WipeData);
                }
            },
        );
    });
}
