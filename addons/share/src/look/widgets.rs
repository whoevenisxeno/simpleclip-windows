//! Copied from SimpleClip (crates/sc-gui/src/widgets.rs) so the add-on looks the same
//! without depending on the app's code.
#![allow(dead_code)]

use super::theme::{self, mix, pal_ui};
use egui::{
    pos2, vec2, Align, Align2, Color32, FontId, Layout, Rect, Response, RichText, Rounding, Sense,
    Stroke, Ui,
};

pub fn page_title(ui: &mut Ui, title: &str, subtitle: Option<&str>) {
    let p = pal_ui(ui);
    ui.add_space(6.0);
    ui.label(
        RichText::new(title)
            .font(FontId::new(30.0, theme::semibold()))
            .color(p.text),
    );
    if let Some(s) = subtitle {
        ui.add_space(-4.0);
        ui.label(RichText::new(s).size(14.0).color(p.text_2));
    }
    ui.add_space(14.0);
}

pub fn caption(ui: &mut Ui, text: &str) {
    let p = pal_ui(ui);
    ui.add_space(6.0);
    ui.label(
        RichText::new(text)
            .font(FontId::new(15.0, theme::semibold()))
            .color(p.text),
    );
    ui.add_space(-2.0);
}

pub fn toggle(ui: &mut Ui, on: &mut bool) -> Response {
    let p = pal_ui(ui);
    let (rect, mut resp) = ui.allocate_exact_size(vec2(40.0, 23.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_with_time(resp.id, *on, 0.12);
    let off = mix(p.card_hi, p.text, 0.12);
    let radius = rect.height() / 2.0;
    ui.painter()
        .rect_filled(rect, Rounding::same(radius), mix(off, p.accent, t));
    let knob = pos2(
        egui::lerp((rect.left() + radius)..=(rect.right() - radius), t),
        rect.center().y,
    );
    let knob_col = mix(Color32::WHITE, theme::on_accent(&p), t);
    ui.painter().circle_filled(knob, radius - 3.0, knob_col);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let p = pal_ui(ui);
    let font = FontId::new(13.0, egui::FontFamily::Proportional);
    let mut changed = false;
    let widths: Vec<f32> = options
        .iter()
        .map(|(_, l)| {
            ui.painter()
                .layout_no_wrap((*l).to_string(), font.clone(), p.text)
                .size()
                .x
                + 26.0
        })
        .collect();
    let total: f32 = widths.iter().sum::<f32>() + 4.0;
    let (rect, outer) = ui.allocate_exact_size(vec2(total, 32.0), Sense::hover());
    let base = outer.id;
    ui.painter()
        .rect_filled(rect, Rounding::same(theme::radius::CONTROL), p.card);
    ui.painter().rect_stroke(
        rect,
        Rounding::same(theme::radius::CONTROL),
        Stroke::new(1.0_f32, p.line),
    );
    let mut starts = Vec::with_capacity(widths.len());
    let mut at = rect.left() + 2.0;
    for w in &widths {
        starts.push(at);
        at += w;
    }
    if let Some(i) = options.iter().position(|(v, _)| *v == *value) {
        let id = base.with("seg-thumb");
        let x = ui.ctx().animate_value_with_time(id, starts[i], 0.18);
        let w = ui
            .ctx()
            .animate_value_with_time(id.with("w"), widths[i], 0.18);
        let seg = Rect::from_min_size(pos2(x, rect.top() + 2.0), vec2(w, 28.0));
        ui.painter()
            .rect_filled(seg, Rounding::same(theme::radius::SMALL), p.accent);
    }
    let mut x = rect.left() + 2.0;
    for ((val, label), w) in options.iter().zip(widths) {
        let seg = Rect::from_min_size(pos2(x, rect.top() + 2.0), vec2(w, 28.0));
        let resp = ui.interact(seg, base.with(label), Sense::click());
        let selected = *val == *value;
        ui.painter().text(
            seg.center(),
            Align2::CENTER_CENTER,
            label,
            font.clone(),
            if selected {
                theme::on_accent(&p)
            } else {
                p.text_2
            },
        );
        if resp.clicked() && !selected {
            *value = *val;
            changed = true;
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        x += w;
    }
    changed
}

#[derive(Clone, Copy, PartialEq)]
pub enum Tone {
    Primary,
    Quiet,
}

pub fn button(ui: &mut Ui, tone: Tone, glyph: Option<&str>, label: &str) -> Response {
    let p = pal_ui(ui);
    let font = FontId::new(
        14.0,
        if tone == Tone::Primary {
            theme::semibold()
        } else {
            egui::FontFamily::Proportional
        },
    );
    let icon_font = FontId::new(15.0, theme::icons());
    let use_icon = glyph.is_some() && theme::has_icons(ui.ctx());
    let text_w = ui
        .painter()
        .layout_no_wrap(label.to_string(), font.clone(), p.text)
        .size()
        .x;
    let w = text_w + 28.0 + if use_icon { 24.0 } else { 0.0 };
    let (rect, resp) = ui.allocate_exact_size(vec2(w.max(40.0), 32.0), Sense::click());
    let (bg, fg) = match tone {
        Tone::Primary => (p.accent, theme::on_accent(&p)),
        Tone::Quiet => (p.card_hi, p.text),
    };
    let hover = ui
        .ctx()
        .animate_bool_with_time(resp.id.with("hover"), resp.hovered(), 0.12);
    let lift = if p.dark {
        Color32::WHITE
    } else {
        Color32::BLACK
    };
    let bg = mix(bg, lift, 0.08 * hover);
    let bg = if resp.is_pointer_button_down_on() {
        mix(bg, Color32::BLACK, 0.16)
    } else {
        bg
    };
    ui.painter()
        .rect_filled(rect, Rounding::same(theme::radius::CONTROL), bg);
    let mut x = rect.left() + 14.0;
    if use_icon {
        ui.painter().text(
            pos2(x + 8.0, rect.center().y),
            Align2::CENTER_CENTER,
            glyph.unwrap_or(""),
            icon_font,
            fg,
        );
        x += 24.0;
    }
    ui.painter().text(
        pos2(x, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font,
        fg,
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

pub fn primary_button(ui: &mut Ui, glyph: Option<&str>, label: &str) -> Response {
    button(ui, Tone::Primary, glyph, label)
}

pub fn quiet_button(ui: &mut Ui, glyph: Option<&str>, label: &str) -> Response {
    button(ui, Tone::Quiet, glyph, label)
}

pub fn notice(ui: &mut Ui, color: Color32, text: &str) {
    egui::Frame::none()
        .fill(color.linear_multiply(0.14))
        .rounding(Rounding::same(10.0))
        .inner_margin(egui::Margin::symmetric(14.0, 10.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(text).color(color).size(13.5));
        });
}

pub fn nav_item(
    ui: &mut Ui,
    glyph: &str,
    label: &str,
    selected: bool,
    badge: Option<&str>,
) -> Response {
    let p = pal_ui(ui);
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 38.0), Sense::click());
    let hover = ui
        .ctx()
        .animate_bool_with_time(resp.id.with("hover"), resp.hovered(), 0.12);
    let on = ui
        .ctx()
        .animate_bool_with_time(resp.id.with("on"), selected, 0.16);
    let round = Rounding::same(theme::radius::CONTROL - 1.0);
    if on < 1.0 {
        ui.painter().rect_filled(
            rect,
            round,
            p.text.linear_multiply(0.06 * hover * (1.0 - on)),
        );
    }
    if on > 0.0 {
        ui.painter()
            .rect_filled(rect, round, mix(p.sidebar, p.card, on));
        ui.painter().rect_stroke(
            rect,
            round,
            Stroke::new(1.0_f32, p.line.linear_multiply(on)),
        );
        let bar = Rect::from_center_size(
            pos2(rect.left() + 3.0, rect.center().y),
            vec2(3.0, 16.0 * on),
        );
        ui.painter().rect_filled(bar, Rounding::same(1.5), p.accent);
    }
    let fg = if selected { p.text } else { p.text_2 };
    let icon_col = if selected { p.accent } else { p.text_2 };
    let mut x = rect.left() + 14.0;
    if theme::has_icons(ui.ctx()) {
        ui.painter().text(
            pos2(x + 9.0, rect.center().y),
            Align2::CENTER_CENTER,
            glyph,
            FontId::new(16.0, theme::icons()),
            icon_col,
        );
        x += 29.0;
    }
    ui.painter().text(
        pos2(x, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::new(
            14.5,
            if selected {
                theme::semibold()
            } else {
                egui::FontFamily::Proportional
            },
        ),
        fg,
    );
    if let Some(b) = badge {
        ui.painter().text(
            pos2(rect.right() - 12.0, rect.center().y),
            Align2::RIGHT_CENTER,
            b,
            FontId::new(12.0, egui::FontFamily::Proportional),
            p.text_3,
        );
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

pub fn dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.5, color);
}

/// The grouped rows box from Settings.
pub fn section<R>(ui: &mut Ui, header: Option<&str>, add: impl FnOnce(&mut Section) -> R) -> R {
    if let Some(h) = header {
        caption(ui, h);
    }
    let p = pal_ui(ui);
    let out = egui::Frame::none()
        .fill(p.card)
        .rounding(Rounding::same(theme::radius::CARD))
        .stroke(Stroke::new(1.0_f32, p.line))
        .shadow(theme::card_shadow(&p))
        .inner_margin(egui::Margin::symmetric(16.0, 0.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            add(&mut Section { ui, first: true })
        })
        .inner;
    ui.add_space(14.0);
    out
}

pub struct Section<'a> {
    ui: &'a mut Ui,
    first: bool,
}

impl Section<'_> {
    fn divider(&mut self) {
        if !self.first {
            let p = pal_ui(self.ui);
            let w = self.ui.available_width();
            let (r, _) = self.ui.allocate_exact_size(vec2(w, 1.0), Sense::hover());
            self.ui.painter().rect_filled(r, 0.0, p.line);
        }
        self.first = false;
    }

    /// A row with free content.
    pub fn full(&mut self, add: impl FnOnce(&mut Ui)) {
        self.divider();
        self.ui.add_space(12.0);
        self.ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            add(ui);
        });
        self.ui.add_space(12.0);
    }

    /// A title and wrapping small print on the left, controls on the right.
    pub fn row(&mut self, label: &str, hint: &str, control: impl FnOnce(&mut Ui)) {
        self.full(|ui| {
            let p = pal_ui(ui);
            let width = ui.available_width();
            ui.horizontal(|ui| {
                let keep = if width < 520.0 { 0.45 } else { 0.6 };
                ui.allocate_ui_with_layout(
                    vec2(width * keep, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(width * keep);
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.add(
                            egui::Label::new(RichText::new(label).size(14.0).color(p.text)).wrap(),
                        );
                        if !hint.is_empty() {
                            ui.add(
                                egui::Label::new(RichText::new(hint).size(12.0).color(p.text_2))
                                    .wrap(),
                            );
                        }
                    },
                );
                ui.with_layout(Layout::right_to_left(Align::Center), control);
            });
        });
    }
}

/// A button that can be greyed out.
pub fn button_if(ui: &mut Ui, on: bool, tone: Tone, glyph: Option<&str>, label: &str) -> bool {
    ui.add_enabled_ui(on, |ui| button(ui, tone, glyph, label))
        .inner
        .clicked()
        && on
}

/// A warning that stays easy to read on every theme: normal text on a faint
/// tint, with a coloured edge.
pub fn warning(ui: &mut Ui, color: Color32, text: &str) {
    let p = pal_ui(ui);
    egui::Frame::none()
        .fill(mix(p.card, color, 0.10))
        .stroke(Stroke::new(1.0_f32, mix(p.card, color, 0.65)))
        .rounding(Rounding::same(theme::radius::CONTROL))
        .inner_margin(egui::Margin::symmetric(14.0, 10.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(RichText::new(text).size(13.0).color(p.text)).wrap());
        });
}

/// Placeholder text for a field, dimmer than what the user types.
pub fn hint(ui: &Ui, text: &str) -> RichText {
    RichText::new(text).color(pal_ui(ui).text_3)
}

pub fn icon_button(ui: &mut Ui, glyph: &str, fallback: &str, tip: &str, danger: bool) -> Response {
    let p = pal_ui(ui);
    let has = theme::has_icons(ui.ctx());
    let size = if has {
        vec2(32.0, 32.0)
    } else {
        vec2(54.0, 28.0)
    };
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hover = ui
        .ctx()
        .animate_bool_with_time(resp.id.with("hover"), resp.hovered(), 0.12);
    let bg = mix(
        p.card_hi,
        if p.dark {
            Color32::WHITE
        } else {
            Color32::BLACK
        },
        0.08 * hover,
    );
    ui.painter()
        .rect_filled(rect, Rounding::same(theme::radius::CONTROL - 1.0), bg);
    let fg = if danger { p.red } else { p.text };
    if has {
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            glyph,
            FontId::new(14.0, theme::icons()),
            fg,
        );
    } else {
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            fallback,
            FontId::new(12.0, egui::FontFamily::Proportional),
            fg,
        );
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.on_hover_text(tip)
}

/// Small grey print that wraps.
pub fn small(ui: &mut Ui, text: impl Into<String>) {
    let p = pal_ui(ui);
    ui.add(egui::Label::new(RichText::new(text.into()).size(12.5).color(p.text_2)).wrap());
}

/// Right-click menus: short rows that light up under the pointer, with every
/// label, submenus included, starting at the same edge. Each submenu needs it
/// again, since it starts from the window's own style.
pub fn menu_style(ui: &mut Ui) {
    let spacing = ui.spacing_mut();
    spacing.button_padding = vec2(10.0, 4.0);
    spacing.item_spacing = vec2(6.0, 1.0);
    spacing.interact_size.y = 26.0;
    let widgets = &mut ui.visuals_mut().widgets;
    widgets.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
    widgets.inactive.bg_stroke = egui::Stroke::NONE;
    for state in [&mut widgets.hovered, &mut widgets.active, &mut widgets.open] {
        state.bg_stroke = egui::Stroke::NONE;
        state.expansion = 0.0;
        state.rounding = egui::Rounding::same(6.0);
    }
}

/// One row of a right-click menu.
pub fn menu_item(ui: &mut Ui, label: &str) -> bool {
    ui.add(egui::Button::new(label)).clicked()
}

/// A glyph on a tinted rounded square, to give a card or a row a face.
pub fn badge(ui: &mut Ui, glyph: &str, size: f32, color: Color32) {
    let p = pal_ui(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let round = Rounding::same((size * 0.28).max(8.0));
    ui.painter().rect_filled(
        rect,
        round,
        mix(p.card, color, if p.dark { 0.16 } else { 0.12 }),
    );
    ui.painter()
        .rect_stroke(rect, round, Stroke::new(1.0_f32, mix(p.card, color, 0.32)));
    if theme::has_icons(ui.ctx()) {
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            glyph,
            FontId::new(size * 0.46, theme::icons()),
            color,
        );
    }
}

/// A round badge with a letter, for a person.
pub fn avatar(ui: &mut Ui, name: &str, size: f32) {
    let p = pal_ui(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    ui.painter()
        .circle_filled(rect.center(), size / 2.0, mix(p.card, p.accent, 0.22));
    ui.painter().circle_stroke(
        rect.center(),
        size / 2.0 - 0.5,
        Stroke::new(1.0_f32, mix(p.card, p.accent, 0.5)),
    );
    let letter = name
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".into());
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        letter,
        FontId::new(size * 0.44, theme::semibold()),
        p.text,
    );
}

/// A card with a faint wash of the accent and a short bar on its top edge,
/// for the things to do first on a page.
pub fn hero<R>(ui: &mut Ui, margin: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = pal_ui(ui);
    let out = egui::Frame::none()
        .fill(mix(p.card, p.accent, if p.dark { 0.06 } else { 0.05 }))
        .rounding(Rounding::same(theme::radius::CARD))
        .stroke(Stroke::new(1.0_f32, mix(p.line, p.accent, 0.30)))
        .shadow(theme::card_shadow(&p))
        .inner_margin(egui::Margin::same(margin))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        });
    let r = out.response.rect;
    ui.painter().rect_filled(
        Rect::from_min_size(pos2(r.left() + margin, r.top() + 0.5), vec2(36.0, 3.0)),
        Rounding::same(2.0),
        p.accent,
    );
    out.inner
}
