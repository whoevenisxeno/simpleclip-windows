use crate::theme::{self, mix, pal_ui};
use egui::{
    pos2, vec2, Align, Align2, Color32, FontId, Id, Key, Layout, Rect, Response, RichText,
    Rounding, Sense, Stroke, Ui, WidgetInfo, WidgetType,
};
use sc_core::logo;

pub fn page_title(ui: &mut Ui, title: &str, subtitle: Option<&str>) {
    let p = pal_ui(ui);
    ui.add_space(4.0);
    ui.label(
        RichText::new(title)
            .font(FontId::new(28.0, theme::semibold()))
            .color(p.text),
    );
    if let Some(s) = subtitle {
        ui.add_space(-4.0);
        ui.label(RichText::new(s).size(13.0).color(p.text_2));
    }
    ui.add_space(14.0);
}

pub fn caption(ui: &mut Ui, text: &str) {
    let p = pal_ui(ui);
    ui.add_space(4.0);
    ui.label(
        RichText::new(text)
            .font(FontId::new(15.0, theme::semibold()))
            .color(p.text),
    );
    ui.add_space(-2.0);
}

const ROW_ID: &str = "row-name";

/// `label` for a screen reader, after the name of the setting it belongs to.
fn named(ui: &Ui, label: &str) -> String {
    let row = ui
        .data(|d| d.get_temp::<String>(Id::new(ROW_ID)))
        .unwrap_or_default();
    match (row.is_empty(), label.is_empty()) {
        (true, _) => label.to_string(),
        (_, true) => row,
        _ => format!("{row}, {label}"),
    }
}

fn in_row(ui: &mut Ui, row: &str, add: impl FnOnce(&mut Ui)) {
    let id = Id::new(ROW_ID);
    ui.data_mut(|d| d.insert_temp(id, row.to_string()));
    ui.spacing_mut().item_spacing.x = 12.0;
    add(ui);
    ui.data_mut(|d| d.remove::<String>(id));
}

/// Names a stock control for screen readers: the setting it belongs to, then `label`.
pub fn name(ui: &Ui, resp: &Response, label: &str) {
    let text = named(ui, label);
    ui.ctx()
        .accesskit_node_builder(resp.id, |node| node.set_name(text));
}

/// The one-line text field used everywhere. At most `max` characters.
pub fn text_box(
    ui: &mut Ui,
    text: &mut String,
    label: &str,
    hint: &str,
    width: f32,
    max: usize,
) -> Response {
    let p = pal_ui(ui);
    let back = ui.painter().add(egui::Shape::Noop);
    let resp = ui.add(
        egui::TextEdit::singleline(text)
            .hint_text(RichText::new(hint).color(p.text_3))
            .char_limit(max)
            .frame(false)
            .margin(egui::Margin::symmetric(10.0, 7.0))
            .desired_width(width - 20.0),
    );
    let fill = egui::Shape::rect_filled(
        resp.rect.expand2(vec2(10.0, 7.0)),
        Rounding::same(9.0),
        p.card_hi,
    );
    ui.painter().set(back, fill);
    name(ui, &resp, label);
    resp
}

/// Keeps the keyboard inside an open dialog. Call it after the dialog is drawn.
pub fn keep_focus(ctx: &egui::Context, dialog: egui::LayerId) {
    let back_id = Id::new("tab-goes-back");
    let back = ctx.input(|i| i.key_pressed(Key::Tab).then_some(i.modifiers.shift));
    if let Some(back) = back {
        ctx.data_mut(|d| d.insert_temp(back_id, back));
    }
    let Some(focused) = ctx.memory(|m| m.focused()) else {
        return;
    };
    let back = ctx.data(|d| d.get_temp(back_id)).unwrap_or(false);
    let target = ctx.viewport(|v| {
        let widgets = &v.this_pass.widgets;
        // Lists and menus opened from the dialog sit on the same level.
        let (layer, _) = widgets.order(focused)?;
        if layer.order >= dialog.order {
            return None;
        }
        let mut inside = widgets
            .get_layer(dialog)
            .filter(|w| w.enabled && w.sense.focusable)
            .map(|w| w.id);
        if back {
            inside.last()
        } else {
            inside.next()
        }
    });
    if let Some(id) = target {
        ctx.memory_mut(|m| m.request_focus(id));
    }
}

/// What every control drawn by hand needs: a name for screen readers, the hand
/// cursor, and the corner its focus ring follows.
pub fn control(ui: &Ui, resp: &Response, round: f32, info: impl FnOnce() -> WidgetInfo) {
    // Made first: egui holds its lock while it asks, and `named` needs it too.
    let info = info();
    resp.widget_info(|| info.clone());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if resp.has_focus() {
        ui.data_mut(|d| d.insert_temp(resp.id.with("ring"), round));
    }
    if resp.gained_focus() {
        resp.scroll_to_me(None);
    }
}

/// For parts only a pointer can use, so the Tab key skips them. An `Area` needs
/// it too: egui makes the whole of it a stop.
pub fn pointer_only(sense: Sense) -> Sense {
    Sense {
        focusable: false,
        ..sense
    }
}

/// Rings whatever has the keyboard, once a frame after everything is drawn.
/// Only a key brings it out: clicking around never shows it.
pub fn focus_ring(ctx: &egui::Context) {
    let state = Id::new("focus-ring");
    let (last, mut shown): (Option<Id>, bool) = ctx.data(|d| d.get_temp(state)).unwrap_or_default();
    let focused = ctx.memory(|m| m.focused());
    ctx.input(|i| {
        let arrow = [
            Key::ArrowUp,
            Key::ArrowDown,
            Key::ArrowLeft,
            Key::ArrowRight,
        ];
        if i.pointer.any_pressed() {
            shown = false;
        } else if i.key_pressed(Key::Tab)
            || (focused != last && arrow.iter().any(|k| i.key_pressed(*k)))
        {
            shown = true;
        }
    });
    ctx.data_mut(|d| d.insert_temp(state, (focused, shown)));
    let Some(resp) = focused
        .filter(|_| shown)
        .and_then(|id| ctx.read_response(id))
    else {
        return;
    };
    if !resp.interact_rect.is_positive() {
        return;
    }
    let round = ctx
        .data(|d| d.get_temp::<f32>(resp.id.with("ring")))
        .unwrap_or(theme::radius::CONTROL);
    ctx.layer_painter(resp.layer_id)
        .with_clip_rect(resp.interact_rect.expand(4.0))
        .rect_stroke(
            resp.rect.expand(3.0),
            round + 3.0,
            Stroke::new(2.0_f32, theme::focus(&theme::pal(ctx))),
        );
}

/// The colours of the logo in the current theme and accent.
pub fn logo_colors(p: &theme::Palette) -> logo::Colors {
    let rgb = |c: Color32| [c.r(), c.g(), c.b()];
    logo::themed(rgb(p.accent), p.dark)
}

/// Draws the mark into `rect`, with nothing behind it.
pub fn paint_mark(painter: &egui::Painter, rect: Rect, colors: logo::Colors) {
    paint_glyph(painter, rect, colors, logo::Glyph::Letters);
}

/// The mint tick or the red cross, on the logo's three frames.
pub fn paint_status(painter: &egui::Painter, rect: Rect, glyph: logo::Glyph) {
    let colors = logo::for_glyph(glyph, logo_colors(&theme::pal(painter.ctx())));
    paint_glyph(painter, rect, colors, glyph);
}

fn paint_glyph(painter: &egui::Painter, rect: Rect, colors: logo::Colors, glyph: logo::Glyph) {
    let ctx = painter.ctx();
    let px = (rect.width() * ctx.pixels_per_point()).round().max(1.0) as u32;
    let id = egui::Id::new(("sc-mark", px, colors, glyph));
    let tex = ctx
        .data(|d| d.get_temp::<egui::TextureHandle>(id))
        .unwrap_or_else(|| {
            let pixels = match glyph {
                logo::Glyph::Letters => logo::render(px, &colors),
                _ => logo::render_glyph(px, &colors, glyph),
            };
            let img = egui::ColorImage::from_rgba_unmultiplied([px as usize, px as usize], &pixels);
            let tex = ctx.load_texture("sc-mark", img, egui::TextureOptions::LINEAR);
            ctx.data_mut(|d| d.insert_temp(id, tex.clone()));
            tex
        });
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    painter.image(tex.id(), rect, uv, Color32::WHITE);
}

pub fn mark(ui: &mut Ui, size: f32) -> Response {
    let p = pal_ui(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    paint_mark(ui.painter(), rect, logo_colors(&p));
    resp
}

/// The two frames waiting behind `front`, stepped up and to the right like the
/// ones in the logo. `behind` is what they sit on. Draw the front afterwards.
pub fn stack(painter: &egui::Painter, front: Rect, step: f32, rounding: f32, behind: Color32) {
    let c = logo_colors(&theme::pal(painter.ctx()));
    let gap = (step * 0.22).clamp(1.0, 3.5);
    for (n, fill) in [(2.0, c.back), (1.0, c.mid)] {
        let r = front.translate(vec2(step * n, -step * n));
        painter.rect_filled(r, rounding, Color32::from_rgb(fill[0], fill[1], fill[2]));
        let next = front.translate(vec2(step * (n - 1.0), -step * (n - 1.0)));
        painter.rect_filled(next.expand(gap), rounding + gap, behind);
    }
}

pub fn secondary(ui: &mut Ui, text: impl Into<String>) {
    let p = pal_ui(ui);
    ui.label(RichText::new(text.into()).size(13.0).color(p.text_2));
}

pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = pal_ui(ui);
    egui::Frame::none()
        .fill(p.card)
        .rounding(Rounding::same(theme::radius::CARD))
        .stroke(Stroke::new(1.0_f32, p.line))
        .shadow(theme::card_shadow(&p))
        .inner_margin(egui::Margin::same(18.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

const SEARCH_ID: &str = "settings-search";
const ROWS_ID: &str = "settings-rows";

pub fn search_query(ctx: &egui::Context) -> String {
    ctx.data(|d| d.get_temp::<String>(egui::Id::new(SEARCH_ID)))
        .unwrap_or_default()
}

pub fn set_search_query(ctx: &egui::Context, query: &str) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(SEARCH_ID), query.trim().to_lowercase()));
}

pub fn reset_rows(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(ROWS_ID), 0usize));
}

pub fn rows_drawn(ctx: &egui::Context) -> usize {
    ctx.data(|d| d.get_temp::<usize>(egui::Id::new(ROWS_ID)))
        .unwrap_or(0)
}

fn bump_rows(ctx: &egui::Context) {
    let n = rows_drawn(ctx) + 1;
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(ROWS_ID), n));
}

pub fn matches_query(ctx: &egui::Context, texts: &[&str]) -> bool {
    let q = search_query(ctx);
    q.is_empty() || texts.iter().any(|t| t.to_lowercase().contains(&q))
}

pub struct Section<'a> {
    ui: &'a mut Ui,
    first: bool,
    flat: bool,
}

pub fn section<R>(ui: &mut Ui, header: Option<&str>, add: impl FnOnce(&mut Section) -> R) -> R {
    if !search_query(ui.ctx()).is_empty() {
        let mut s = Section {
            ui,
            first: true,
            flat: true,
        };
        return add(&mut s);
    }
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
            let mut s = Section {
                ui,
                first: true,
                flat: false,
            };
            add(&mut s)
        })
        .inner;
    ui.add_space(20.0);
    out
}

/// Below this a row gives its controls a line of their own rather than cut its text.
const NARROW: f32 = 560.0;

impl Section<'_> {
    fn divider(&mut self) {
        let draw = if self.flat {
            rows_drawn(self.ui.ctx()) > 0
        } else {
            !self.first
        };
        if draw {
            let p = pal_ui(self.ui);
            let w = self.ui.available_width();
            let (r, _) = self.ui.allocate_exact_size(vec2(w, 1.0), Sense::hover());
            self.ui.painter().rect_filled(r, 0.0, p.line);
        }
        self.first = false;
        if self.flat {
            bump_rows(self.ui.ctx());
        }
    }

    pub fn row(&mut self, label: &str, hint: Option<&str>, control: impl FnOnce(&mut Ui)) {
        if self.flat && !matches_query(self.ui.ctx(), &[label, hint.unwrap_or("")]) {
            return;
        }
        self.divider();
        let p = pal_ui(self.ui);
        let w = self.ui.available_width();
        let width_of = |ui: &Ui, text: &str, size: f32| {
            let font = FontId::proportional(size);
            let galley = ui.painter().layout_no_wrap(text.to_string(), font, p.text);
            galley.size().x
        };
        let label_w = width_of(self.ui, label, 14.0);
        let hint_in = |ui: &Ui, room: f32| {
            hint.map(|hint| {
                let mut job = egui::text::LayoutJob::simple(
                    hint.to_string(),
                    FontId::proportional(12.0),
                    p.text_2,
                    room,
                );
                job.wrap.max_rows = 2;
                ui.fonts(|f| f.layout_job(job))
            })
        };
        // How many lines the hint takes beside the controls, 0 when they need a line of their own.
        let lines_id = self.ui.id().with(("row-lines", label));
        let lines = self.ui.data(|d| d.get_temp(lines_id)).unwrap_or(1usize);
        let refit = |ui: &Ui, controls: f32| {
            let room = w - controls - 16.0;
            let galley = hint_in(ui, room.max(80.0));
            let cut = room < label_w || galley.as_ref().is_some_and(|g| g.elided);
            let now = match galley {
                _ if w < NARROW && cut => 0,
                Some(g) => g.rows.len(),
                None => 1,
            };
            if now != lines {
                ui.data_mut(|d| d.insert_temp(lines_id, now));
                ui.ctx().request_discard("a row changed shape");
            }
        };
        if lines == 0 {
            self.ui.add_space(12.0);
            self.ui.label(RichText::new(label).size(14.0).color(p.text));
            if let Some(h) = hint {
                self.ui.label(RichText::new(h).size(12.0).color(p.text_2));
            }
            self.ui.add_space(8.0);
            let used = self
                .ui
                .allocate_ui_with_layout(
                    vec2(w, 36.0),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        in_row(ui, label, control);
                        ui.min_rect().width()
                    },
                )
                .inner;
            self.ui.add_space(12.0);
            refit(self.ui, used);
            return;
        }
        let h = if hint.is_some() { 60.0 } else { 50.0 };
        let h = if lines > 1 { h + 14.0 } else { h };
        let (row, _) = self.ui.allocate_exact_size(vec2(w, h), Sense::hover());
        let hint_w = hint.map_or(0.0, |t| width_of(self.ui, t, 12.0));
        let keep = label_w.max(hint_w.min(w * 0.4)).min(w * 0.5) + 16.0;
        let mut controls = self.ui.new_child(
            egui::UiBuilder::new()
                .max_rect(egui::Rect::from_min_max(
                    egui::pos2(row.left() + keep, row.top()),
                    row.max,
                ))
                .layout(Layout::right_to_left(Align::Center)),
        );
        in_row(&mut controls, label, control);
        let used = controls.min_rect();
        let text_right = (used.left() - 16.0).max(row.left() + 80.0);
        let text_rect = egui::Rect::from_min_max(row.min, egui::pos2(text_right, row.max.y));
        let mut text = self.ui.new_child(
            egui::UiBuilder::new()
                .max_rect(text_rect)
                .layout(Layout::top_down(Align::Min)),
        );
        text.spacing_mut().item_spacing.y = 2.0;
        let hint_galley = hint_in(self.ui, text_rect.width());
        let text_h = 20.0 + hint_galley.as_ref().map_or(0.0, |g| 2.0 + g.size().y);
        text.add_space(((h - text_h) / 2.0).max(0.0));
        text.add(egui::Label::new(RichText::new(label).size(14.0).color(p.text)).truncate());
        if let (Some(hint), Some(galley)) = (hint, hint_galley) {
            let cut = galley.elided;
            let shown = text.label(galley);
            if cut {
                shown.on_hover_text(hint);
            }
        }
        refit(self.ui, used.width());
    }

    pub fn pair(
        &mut self,
        keywords: &str,
        hint: Option<&str>,
        left: impl FnOnce(&mut Ui),
        right: impl FnOnce(&mut Ui),
    ) {
        if self.flat && !matches_query(self.ui.ctx(), &[keywords, hint.unwrap_or("")]) {
            return;
        }
        self.divider();
        let p = pal_ui(self.ui);
        let w = self.ui.available_width();
        let hint_text = |ui: &mut Ui| {
            if let Some(h) = hint {
                ui.label(RichText::new(h).size(12.0).color(p.text_2));
            }
        };
        let need_id = self.ui.next_auto_id().with("pair-width");
        let need = self.ui.data(|d| d.get_temp(need_id)).unwrap_or(0.0);
        let stacked = need > w;
        self.ui.add_space(10.0);
        let mut left_w = 0.0;
        let mut right_w = 0.0;
        let line = Layout::left_to_right(Align::Center);
        let later = self
            .ui
            .allocate_ui_with_layout(vec2(w, 36.0), line, |ui| {
                let left = ui.horizontal(|ui| in_row(ui, keywords, left));
                left_w = left.response.rect.width();
                if stacked {
                    return Some(right);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    in_row(ui, keywords, right);
                    right_w = ui.min_rect().width();
                });
                None
            })
            .inner;
        hint_text(self.ui);
        if let Some(right) = later {
            self.ui.add_space(6.0);
            let line = Layout::right_to_left(Align::Center);
            self.ui.allocate_ui_with_layout(vec2(w, 36.0), line, |ui| {
                in_row(ui, keywords, right);
                right_w = ui.min_rect().width();
            });
        }
        self.ui.add_space(10.0);
        let now = left_w + right_w + 16.0;
        self.ui.data_mut(|d| d.insert_temp(need_id, now));
        if (now > w) != stacked {
            self.ui.ctx().request_discard("a row changed shape");
        }
    }

    pub fn full(&mut self, keywords: &str, add: impl FnOnce(&mut Ui)) {
        if self.flat && !matches_query(self.ui.ctx(), &[keywords]) {
            return;
        }
        self.divider();
        self.ui.add_space(10.0);
        add(self.ui);
        self.ui.add_space(10.0);
    }
}

pub fn toggle(ui: &mut Ui, on: &mut bool) -> Response {
    let p = pal_ui(ui);
    let (rect, mut resp) = ui.allocate_exact_size(vec2(40.0, 23.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui
        .ctx()
        .animate_bool_with_time(resp.id, *on, theme::motion(0.12));
    let off = mix(p.card_hi, p.text, 0.12);
    let radius = rect.height() / 2.0;
    ui.painter()
        .rect_filled(rect, Rounding::same(radius), mix(off, p.accent, t));
    ui.painter().rect_stroke(
        rect.shrink(0.5),
        radius,
        Stroke::new(1.0_f32, mix(p.text_3, p.accent, t)),
    );
    let knob = pos2(
        egui::lerp((rect.left() + radius)..=(rect.right() - radius), t),
        rect.center().y,
    );
    let idle = if p.dark { Color32::WHITE } else { p.text_2 };
    let knob_col = mix(idle, theme::on_accent(&p), t);
    ui.painter().circle_filled(knob, radius - 3.0, knob_col);
    control(ui, &resp, radius, || {
        WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), *on, named(ui, ""))
    });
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
        let x = ui
            .ctx()
            .animate_value_with_time(id, starts[i], theme::motion(0.18));
        let w = ui
            .ctx()
            .animate_value_with_time(id.with("w"), widths[i], theme::motion(0.18));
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
        control(ui, &resp, theme::radius::SMALL, || {
            let (on, name) = (*val == *value, named(ui, label));
            WidgetInfo::selected(WidgetType::RadioButton, ui.is_enabled(), on, name)
        });
        x += w;
    }
    changed
}

#[derive(Clone, Copy, PartialEq)]
pub enum Tone {
    /// The main thing on a screen, in the accent.
    Primary,
    /// The strong second action, also in the accent.
    Strong,
    Quiet,
}

pub fn button(ui: &mut Ui, tone: Tone, glyph: Option<&str>, label: &str) -> Response {
    sized_button(ui, tone, glyph, label, 32.0)
}

/// A button of a given height. An empty label leaves a square icon button.
pub fn sized_button(
    ui: &mut Ui,
    tone: Tone,
    glyph: Option<&str>,
    label: &str,
    height: f32,
) -> Response {
    let p = pal_ui(ui);
    let tall = height > 38.0;
    let font = FontId::new(
        if tall { 14.0 } else { 13.0 },
        if tone == Tone::Quiet {
            egui::FontFamily::Proportional
        } else {
            theme::semibold()
        },
    );
    let icon_font = FontId::new(if tall { 16.0 } else { 14.0 }, theme::icons());
    let use_icon = glyph.is_some() && theme::has_icons(ui.ctx());
    let text_w = ui
        .painter()
        .layout_no_wrap(label.to_string(), font.clone(), p.text)
        .size()
        .x;
    let pad = if tall { 22.0 } else { 14.0 };
    let icon_w = match (use_icon, label.is_empty()) {
        (true, false) => 24.0,
        (true, true) => 16.0,
        (false, _) => 0.0,
    };
    let w = (text_w + 2.0 * pad + icon_w).max(height);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, height), Sense::click());
    let (bg, fg) = match tone {
        Tone::Primary | Tone::Strong => (p.accent, theme::on_accent(&p)),
        Tone::Quiet => (p.card_hi, p.text),
    };
    let hover =
        ui.ctx()
            .animate_bool_with_time(resp.id.with("hover"), resp.hovered(), theme::motion(0.1));
    let bg = match tone {
        Tone::Primary | Tone::Strong => mix(bg, Color32::BLACK, 0.16 * hover),
        Tone::Quiet => mix(bg, p.text, 0.07 * hover),
    };
    let bg = if resp.is_pointer_button_down_on() {
        mix(bg, p.bg, 0.2)
    } else {
        bg
    };
    let round = Rounding::same(theme::radius::CONTROL);
    ui.painter().rect_filled(rect, round, bg);
    if tone == Tone::Quiet {
        ui.painter()
            .rect_stroke(rect, round, Stroke::new(1.0_f32, p.line));
    }
    let mut x = rect.center().x - (text_w + icon_w) / 2.0;
    if use_icon {
        ui.painter().text(
            pos2(x + 8.0, rect.center().y),
            Align2::CENTER_CENTER,
            glyph.unwrap_or(""),
            icon_font,
            fg,
        );
        x += icon_w;
    }
    ui.painter().text(
        pos2(x, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font,
        fg,
    );
    control(ui, &resp, theme::radius::CONTROL, || {
        WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), named(ui, label))
    });
    resp
}

pub fn primary_button(ui: &mut Ui, glyph: Option<&str>, label: &str) -> Response {
    button(ui, Tone::Primary, glyph, label)
}

pub fn quiet_button(ui: &mut Ui, glyph: Option<&str>, label: &str) -> Response {
    button(ui, Tone::Quiet, glyph, label)
}

pub fn progress_bar(ui: &mut Ui, f: f32) {
    let p = pal_ui(ui);
    ui.horizontal(|ui| {
        let w = (ui.available_width() - 70.0).max(80.0);
        let (bar, resp) = ui.allocate_exact_size(vec2(w, 8.0), Sense::hover());
        let percent = format!("{:.0}%", f * 100.0);
        resp.widget_info(|| WidgetInfo::labeled(WidgetType::ProgressIndicator, true, &percent));
        let round = Rounding::same(4.0);
        ui.painter().rect_filled(bar, round, p.card_hi);
        let done = Rect::from_min_size(bar.min, vec2(bar.width() * f.max(0.02), bar.height()));
        ui.painter().rect_filled(done, round, p.accent);
        ui.label(RichText::new(&percent).size(13.0).color(p.text_2));
    });
}

/// Errors from deeper down start in lower case and lack a full stop.
pub fn sentence(message: &str) -> String {
    let mut chars = message.trim().chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out: String = first.to_uppercase().chain(chars).collect();
    if !out.ends_with(['.', '!', '?', '\u{2026}']) {
        out.push('.');
    }
    out
}

/// A button that stays on: filled with the accent while it is.
pub fn choice_button(ui: &mut Ui, on: bool, label: &str) -> Response {
    let tone = if on { Tone::Primary } else { Tone::Quiet };
    let resp = button(ui, tone, None, label);
    let (enabled, name) = (ui.is_enabled(), named(ui, label));
    resp.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, enabled, on, &name));
    resp
}

fn funky_hue(u: f32) -> Color32 {
    let h = (0.78 + 0.32 * (0.5 + 0.5 * (u * std::f32::consts::TAU).sin())).fract();
    egui::ecolor::Hsva::new(h, 0.86, 0.84, 1.0).into()
}

pub fn funky_button(ui: &mut Ui, glyph: &str, label: &str, busy: bool) -> Response {
    let text = if busy { "Spinning\u{2026}" } else { label };
    let font = FontId::new(15.0, theme::semibold());
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_string(), font, Color32::WHITE);
    let (rect, resp) = ui.allocate_exact_size(vec2(galley.size().x + 76.0, 42.0), Sense::click());
    control(ui, &resp, rect.height() / 2.0, || {
        WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), text)
    });
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let still = theme::reduced_motion();
    let hot = resp.hovered() || busy;
    // Its own clock, stopped while nobody points at it: at rest it costs no redraws.
    let clock_id = resp.id.with("clock");
    let (mut t, mut shift) = ui
        .data(|d| d.get_temp::<(f32, f32)>(clock_id))
        .unwrap_or_default();
    if hot && !still {
        let dt = ui.input(|i| i.stable_dt).min(0.1);
        t += dt;
        shift += dt * if busy { 1.6 } else { 0.6 };
        ui.data_mut(|d| d.insert_temp(clock_id, (t, shift)));
        ui.ctx().request_repaint();
    }
    let lift =
        ui.ctx()
            .animate_bool_with_time(resp.id.with("funky-lift"), hot, theme::motion(0.15));
    let press = if resp.is_pointer_button_down_on() && !still {
        0.97
    } else {
        1.0
    };
    let grow = if still { 1.0 } else { 1.0 + 0.04 * lift };
    let r = Rect::from_center_size(rect.center(), rect.size() * grow * press);
    let painter = ui.painter();
    for k in 1..=5 {
        let g = r.expand(k as f32 * 2.2);
        painter.rect_filled(
            g,
            g.height() / 2.0,
            funky_hue(shift).gamma_multiply(0.05 * (0.4 + lift)),
        );
    }
    let rad = r.height() / 2.0;
    let half_at = |x: f32| {
        let d = (x - r.left()).min(r.right() - x).clamp(0.0, rad);
        (rad * rad - (rad - d) * (rad - d)).max(0.0).sqrt()
    };
    let cols = 64;
    let sweep = (t * 0.3).fract();
    let sx = r.left() - 30.0 + sweep * (r.width() + 60.0);
    let mut mesh = egui::Mesh::default();
    for i in 0..=cols {
        let f = i as f32 / cols as f32;
        let x = r.left() + f * r.width();
        let half = half_at(x);
        let c = funky_hue(f * 0.6 + shift);
        let sheen = (1.0 - ((x - sx).abs() / 26.0)).max(0.0) * (0.22 + 0.18 * lift);
        let c = mix(c, Color32::WHITE, sheen);
        let top = mix(c, Color32::WHITE, 0.12);
        mesh.colored_vertex(pos2(x, r.center().y - half), top);
        mesh.colored_vertex(pos2(x, r.center().y + half), c);
        if i > 0 {
            let b = (i * 2) as u32;
            mesh.add_triangle(b - 2, b - 1, b);
            mesh.add_triangle(b - 1, b, b + 1);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
    let gc = pos2(r.left() + 26.0, r.center().y);
    let angle = if busy {
        t * 9.0
    } else {
        (t * 7.0).sin() * 0.3 * lift
    };
    if theme::has_icons(ui.ctx()) {
        let dice = painter.layout_no_wrap(
            glyph.to_string(),
            FontId::new(19.0, theme::icons()),
            Color32::WHITE,
        );
        let half = dice.size() / 2.0;
        let rot = egui::emath::Rot2::from_angle(angle);
        let at = gc - rot * half;
        painter.add(egui::epaint::TextShape::new(at, dice, Color32::WHITE).with_angle(angle));
    }
    let at = pos2(r.left() + 46.0, r.center().y - galley.size().y / 2.0);
    painter.galley_with_override_text_color(
        at + vec2(0.0, 1.0),
        galley.clone(),
        Color32::from_black_alpha(70),
    );
    painter.galley(at, galley, Color32::WHITE);
    for (i, (dx, dy)) in [(0.86, 0.22), (0.95, 0.7), (0.72, 0.85)].iter().enumerate() {
        let glow = (t * 3.0 + i as f32 * 2.1).sin().max(0.0) * (0.35 + 0.65 * lift);
        if glow < 0.05 {
            continue;
        }
        let c = pos2(r.left() + dx * r.width(), r.top() + dy * r.height());
        let s = 2.0 + 3.0 * glow;
        let col = Color32::from_white_alpha((230.0 * glow) as u8);
        painter.line_segment(
            [c - vec2(s, 0.0), c + vec2(s, 0.0)],
            Stroke::new(1.4_f32, col),
        );
        painter.line_segment(
            [c - vec2(0.0, s), c + vec2(0.0, s)],
            Stroke::new(1.4_f32, col),
        );
    }
    resp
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
    let hover =
        ui.ctx()
            .animate_bool_with_time(resp.id.with("hover"), resp.hovered(), theme::motion(0.12));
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
    control(ui, &resp, theme::radius::CONTROL, || {
        WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), named(ui, tip))
    });
    resp.on_hover_text(tip)
}

pub fn mini_icon_button(
    ui: &mut Ui,
    glyph: &str,
    fallback: &str,
    tip: &str,
    busy: bool,
) -> Response {
    let p = pal_ui(ui);
    let has = theme::has_icons(ui.ctx());
    let size = if has {
        vec2(24.0, 24.0)
    } else {
        vec2(44.0, 24.0)
    };
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hover =
        ui.ctx()
            .animate_bool_with_time(resp.id.with("hover"), resp.hovered(), theme::motion(0.12));
    ui.painter().rect_filled(
        rect,
        Rounding::same(theme::radius::CONTROL - 2.0),
        mix(
            p.card_hi,
            if p.dark {
                Color32::WHITE
            } else {
                Color32::BLACK
            },
            0.08 * hover,
        )
        .gamma_multiply(hover),
    );
    let fg = if busy && theme::reduced_motion() {
        p.accent
    } else if busy {
        let t = ui.input(|i| i.time) as f32;
        ui.ctx().request_repaint();
        mix(p.text_3, p.accent, 0.5 + 0.5 * (t * 6.0).sin())
    } else {
        mix(p.text_3, p.text, hover)
    };
    if has {
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            glyph,
            FontId::new(13.0, theme::icons()),
            fg,
        );
    } else {
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            fallback,
            FontId::new(11.5, egui::FontFamily::Proportional),
            fg,
        );
    }
    control(ui, &resp, theme::radius::CONTROL, || {
        WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), named(ui, tip))
    });
    resp.on_hover_text(tip)
}

pub fn dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.5, color);
}

pub fn keycaps_rtl(ui: &mut Ui, combo: &str) {
    ui.spacing_mut().item_spacing.x = 5.0;
    for part in combo.split('+').filter(|s| !s.is_empty()).rev() {
        keycap(ui, part);
    }
}

/// A key drawn as a very small version of the stack.
fn keycap(ui: &mut Ui, part: &str) {
    let p = pal_ui(ui);
    let label = sc_core::keys::pretty_key(part);
    let font = FontId::new(11.5, theme::semibold());
    let galley = ui.painter().layout_no_wrap(label, font, p.bg);
    let size = vec2((galley.size().x + 16.0).max(28.0), 23.0);
    let step = 2.5;
    let (slot, _) = ui.allocate_exact_size(size + vec2(step * 2.0, step * 2.0), Sense::hover());
    let front = Rect::from_min_size(pos2(slot.left(), slot.top() + step * 2.0), size);
    stack(ui.painter(), front, step, 5.0, p.bg);
    ui.painter().rect_filled(front, 5.0, p.text);
    ui.painter()
        .galley(front.center() - galley.size() / 2.0, galley, p.bg);
}

pub fn hotkey_field(ui: &mut Ui, value: &mut String, id: &str) -> bool {
    let p = pal_ui(ui);
    let field = ui.make_persistent_id(id);
    // One at a time: two fields listening would both take the same keys.
    let rec_id = Id::new("recording-hotkey");
    let stop = |ui: &Ui| ui.data_mut(|d| d.remove::<(Id, bool)>(rec_id));
    let recording = ui
        .data(|d| d.get_temp::<(Id, bool)>(rec_id))
        .filter(|(at, _)| *at == field);
    let mut changed = false;
    if let Some((_, armed)) = recording {
        if quiet_button(ui, None, "Cancel").clicked() {
            stop(ui);
        }
        let color = theme::readable(p.orange, p.text, &[p.bg, p.card]);
        ui.label(RichText::new("Press the new shortcut\u{2026}").color(color));
        if ui.ctx().input(|i| i.focused) {
            match keypoll::poll(armed) {
                keypoll::Poll::Waiting => {}
                keypoll::Poll::Armed => ui.data_mut(|d| d.insert_temp(rec_id, (field, true))),
                keypoll::Poll::Cancelled => stop(ui),
                keypoll::Poll::Combo(text) => {
                    *value = text;
                    changed = true;
                    stop(ui);
                }
            }
            // Keys held before the window heard of them still have to be noticed.
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(30));
        }
    } else {
        let change = quiet_button(ui, None, "Change");
        if change.clicked() {
            // Or Space and Enter, pressed as the new shortcut, would press Cancel too.
            change.surrender_focus();
            ui.data_mut(|d| d.insert_temp(rec_id, (field, false)));
        }
        keycaps_rtl(ui, value);
    }
    changed
}

mod keypoll {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

    pub enum Poll {
        Waiting,
        Armed,
        Cancelled,
        Combo(String),
    }

    const VK_ESCAPE: i32 = 0x1B;

    fn modifier_names(down: &impl Fn(i32) -> bool) -> Vec<String> {
        let mut parts = Vec::new();
        if down(0x11) {
            parts.push("CTRL".to_string());
        }
        if down(0x12) {
            parts.push("ALT".to_string());
        }
        if down(0x10) {
            parts.push("SHIFT".to_string());
        }
        if down(0x5B) || down(0x5C) {
            parts.push("WIN".to_string());
        }
        parts
    }

    pub fn combo(down: impl Fn(i32) -> bool) -> Option<String> {
        let mut parts = modifier_names(&down);
        let key = (0x08..=0xFEu32).find_map(|vk| {
            let usable = down(vk as i32) && (vk != VK_ESCAPE as u32 || !parts.is_empty());
            usable.then(|| sc_core::keys::name_from_vk(vk)).flatten()
        })?;
        parts.push(key);
        Some(parts.join("+"))
    }

    pub fn poll(armed: bool) -> Poll {
        let down = |vk: i32| unsafe { GetAsyncKeyState(vk) as u16 & 0x8000 != 0 };
        let combo = combo(down);
        if !armed {
            return if combo.is_none() && !down(VK_ESCAPE) {
                Poll::Armed
            } else {
                Poll::Waiting
            };
        }
        if down(VK_ESCAPE) && modifier_names(&down).is_empty() {
            return Poll::Cancelled;
        }
        match combo {
            Some(text) => Poll::Combo(text),
            None => Poll::Waiting,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::combo;

        #[test]
        fn alt_f10_keeps_the_alt() {
            let held = [0x12, 0x79];
            assert_eq!(combo(|vk| held.contains(&vk)).unwrap(), "ALT+F10");
        }

        #[test]
        fn modifiers_come_in_a_fixed_order() {
            let held = [0x10, 0x12, 0x11, 0x47];
            assert_eq!(combo(|vk| held.contains(&vk)).unwrap(), "CTRL+ALT+SHIFT+G");
            let win = [0x5B, 0x31];
            assert_eq!(combo(|vk| win.contains(&vk)).unwrap(), "WIN+1");
        }

        #[test]
        fn any_key_can_be_recorded() {
            assert_eq!(combo(|vk| vk == 0xC0).unwrap(), "`");
            assert_eq!(combo(|vk| vk == 0x25).unwrap(), "LEFT");
            assert_eq!(
                combo(|vk| [0x11, 0x6B].contains(&vk)).unwrap(),
                "CTRL+NUMADD"
            );
            assert_eq!(combo(|vk| vk == 0xFA).unwrap(), "VK_FA");
        }

        #[test]
        fn escape_is_a_key_only_with_a_modifier() {
            assert!(combo(|vk| vk == 0x1B).is_none());
            assert_eq!(
                combo(|vk| [0x11, 0x1B].contains(&vk)).unwrap(),
                "CTRL+ESCAPE"
            );
        }

        #[test]
        fn modifiers_alone_record_nothing() {
            let held = [0x11, 0x12, 0x10];
            assert!(combo(|vk| held.contains(&vk)).is_none());
        }
    }
}

pub fn notice(ui: &mut Ui, color: Color32, text: &str) {
    let p = pal_ui(ui);
    egui::Frame::none()
        .fill(color.gamma_multiply(0.14))
        .rounding(Rounding::same(10.0))
        .inner_margin(egui::Margin::symmetric(14.0, 10.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (spot, _) = ui.allocate_exact_size(vec2(9.0, 17.0), Sense::hover());
                ui.painter().circle_filled(spot.center(), 4.5, color);
                ui.add(egui::Label::new(RichText::new(text).color(p.text).size(13.5)).wrap());
            });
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
    let hover =
        ui.ctx()
            .animate_bool_with_time(resp.id.with("hover"), resp.hovered(), theme::motion(0.1));
    let round = Rounding::same(theme::radius::CONTROL);
    let fill = if selected {
        p.accent
    } else {
        mix(p.sidebar, p.text, 0.08 * hover)
    };
    ui.painter().rect_filled(rect, round, fill);
    let on = theme::on_accent(&p);
    let fg = if selected { on } else { p.text_2 };
    let mut x = rect.left() + 12.0;
    if theme::has_icons(ui.ctx()) {
        ui.painter().text(
            pos2(x + 9.0, rect.center().y),
            Align2::CENTER_CENTER,
            glyph,
            FontId::new(15.0, theme::icons()),
            fg,
        );
        x += 29.0;
    }
    ui.painter().text(
        pos2(x, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::new(
            13.5,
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
            FontId::new(11.5, egui::FontFamily::Proportional),
            if selected { on } else { p.text_3 },
        );
    }
    control(ui, &resp, theme::radius::CONTROL, || {
        let name = match badge {
            Some(b) => format!("{label}, {b}"),
            None => label.to_string(),
        };
        WidgetInfo::selected(WidgetType::SelectableLabel, ui.is_enabled(), selected, name)
    });
    resp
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

pub fn bookmark_pill(ui: &mut Ui, name: &str, rgb: [u8; 3], filled: bool, small: bool) -> Response {
    let p = pal_ui(ui);
    let color = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
    let size = if small { 11.5 } else { 13.0 };
    let font = FontId::new(size, egui::FontFamily::Proportional);
    let galley = ui.painter().layout_no_wrap(name.to_string(), font, p.text);
    let pad = if small {
        vec2(2.0, 2.0)
    } else {
        vec2(12.0, 7.0)
    };
    let dot = if small { 6.0 } else { 8.0 };
    let w = galley.size().x + pad.x * 2.0 + dot + 6.0;
    let (rect, resp) =
        ui.allocate_exact_size(vec2(w, galley.size().y + pad.y * 2.0), Sense::click());
    let r = Rounding::same(rect.height() / 2.0);
    let (bg, fg, dot_col) = if small {
        (Color32::TRANSPARENT, p.text_2, color)
    } else if filled {
        (color.linear_multiply(0.10), p.text, color)
    } else if resp.hovered() {
        (mix(p.card_hi, p.text, 0.06), p.text_2, color)
    } else {
        (p.card_hi, p.text_2, color.linear_multiply(0.6))
    };
    ui.painter().rect_filled(rect, r, bg);
    if filled && !small {
        ui.painter()
            .rect_stroke(rect.shrink(0.75), r, Stroke::new(1.5_f32, p.accent));
    }
    ui.painter().circle_filled(
        pos2(rect.left() + pad.x + dot / 2.0, rect.center().y),
        dot / 2.0,
        dot_col,
    );
    ui.painter().galley_with_override_text_color(
        pos2(
            rect.left() + pad.x + dot + 6.0,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        fg,
    );
    control(ui, &resp, r.nw, || {
        WidgetInfo::selected(WidgetType::Checkbox, ui.is_enabled(), filled, name)
    });
    resp
}

pub fn swatches(ui: &mut Ui, colors: &[[u8; 3]], selected: Option<[u8; 3]>) -> Option<usize> {
    let p = pal_ui(ui);
    let mut picked = None;
    ui.spacing_mut().item_spacing.x = 7.0;
    for (i, c) in colors.iter().enumerate() {
        let col = Color32::from_rgb(c[0], c[1], c[2]);
        let (rect, resp) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::click());
        ui.painter().circle_filled(rect.center(), 8.5, col);
        if selected == Some(*c) {
            ui.painter()
                .circle_stroke(rect.center(), 11.0, Stroke::new(2.0_f32, p.accent));
        } else if resp.hovered() {
            ui.painter()
                .circle_stroke(rect.center(), 11.0, Stroke::new(1.5_f32, p.text_3));
        }
        if resp.clicked() {
            picked = Some(i);
        }
        control(ui, &resp, 10.0, || {
            let (on, name) = (selected == Some(*c), named(ui, colour_name(*c)));
            WidgetInfo::selected(WidgetType::RadioButton, ui.is_enabled(), on, name)
        });
        resp.on_hover_text(colour_name(*c));
    }
    picked
}

fn colour_name(rgb: [u8; 3]) -> &'static str {
    let c = egui::ecolor::Hsva::from_srgb(rgb);
    if c.v < 0.1 {
        return "Black";
    }
    if c.s < 0.1 {
        return "White";
    }
    match (c.h * 360.0) as u32 {
        0..=14 => "Red",
        15..=42 => "Orange",
        43..=70 => "Yellow",
        71..=165 => "Green",
        166..=200 => "Light blue",
        201..=250 => "Blue",
        251..=300 => "Purple",
        301..=352 => "Pink",
        _ => "Red",
    }
}

fn theme_preview(
    painter: &egui::Painter,
    rect: Rect,
    base: &theme::Palette,
    accent: Option<Color32>,
) {
    let mut pal = *base;
    if let Some(a) = accent {
        pal.accent = a;
    }
    let p = &pal;
    let r = Rounding::same(9.0);
    painter.rect_filled(rect, r, p.bg);
    let side = Rect::from_min_max(
        rect.min,
        pos2(rect.left() + rect.width() * 0.28, rect.bottom()),
    );
    painter.rect_filled(
        side,
        Rounding {
            ne: 0.0,
            se: 0.0,
            ..r
        },
        p.sidebar,
    );
    for i in 0..3 {
        let y = rect.top() + 12.0 + i as f32 * 9.0;
        let w = side.width() - 14.0;
        painter.rect_filled(
            Rect::from_min_size(pos2(side.left() + 7.0, y), vec2(w, 4.0)),
            2.0,
            if i == 0 { p.accent } else { p.card_hi },
        );
    }
    let card = Rect::from_min_max(
        pos2(side.right() + 8.0, rect.top() + 10.0),
        pos2(rect.right() - 8.0, rect.bottom() - 10.0),
    );
    painter.rect_filled(card, 5.0, p.card);
    painter.rect_stroke(card, 5.0, Stroke::new(1.0_f32, p.line));
    painter.rect_filled(
        Rect::from_min_size(card.min + vec2(6.0, 6.0), vec2(card.width() * 0.6, 4.0)),
        2.0,
        p.text_2,
    );
    painter.rect_filled(
        Rect::from_min_size(
            pos2(card.left() + 6.0, card.bottom() - 14.0),
            vec2(card.width() * 0.4, 8.0),
        ),
        4.0,
        p.accent,
    );
}

pub fn theme_picker(
    ui: &mut Ui,
    current: &mut String,
    compact: bool,
    accent: Option<&str>,
) -> bool {
    let accent = accent.and_then(crate::themes::parse_hex);
    let p = pal_ui(ui);
    let (tw, th) = if compact { (80.0, 52.0) } else { (132.0, 80.0) };
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(10.0, 8.0);
        for t in crate::themes::THEMES {
            let selected = current.as_str() == t.id;
            let (rect, resp) = ui.allocate_exact_size(vec2(tw, th + 22.0), Sense::click());
            let tile = Rect::from_min_size(rect.min, vec2(tw, th));
            match &t.pal {
                Some(pal) => theme_preview(ui.painter(), tile, pal, accent),
                None => {
                    theme_preview(ui.painter(), tile, &theme::DARK, accent);
                    let right = Rect::from_min_max(pos2(tile.center().x, tile.top()), tile.max);
                    theme_preview(
                        &ui.painter().with_clip_rect(right),
                        tile,
                        &theme::LIGHT,
                        accent,
                    );
                }
            }
            let (stroke, width) = if selected {
                (p.accent, 2.5)
            } else if resp.hovered() {
                (p.text_3, 1.5)
            } else {
                (p.line, 1.0_f32)
            };
            ui.painter()
                .rect_stroke(tile, 9.0, Stroke::new(width, stroke));
            ui.painter().text(
                pos2(tile.left() + 2.0, tile.bottom() + 5.0),
                Align2::LEFT_TOP,
                t.name,
                FontId::new(
                    12.5,
                    if selected {
                        theme::semibold()
                    } else {
                        egui::FontFamily::Proportional
                    },
                ),
                if selected { p.text } else { p.text_2 },
            );
            control(ui, &resp, 9.0, || {
                WidgetInfo::selected(WidgetType::RadioButton, ui.is_enabled(), selected, t.name)
            });
            if resp.clicked() && !selected {
                *current = t.id.to_string();
                changed = true;
            }
        }
    });
    changed
}

pub fn accent_picker(ui: &mut Ui, current: &mut Option<String>) -> bool {
    let p = pal_ui(ui);
    let mut changed = false;
    let size = vec2((crate::themes::ACCENTS.len() + 1) as f32 * 34.0 - 8.0, 26.0);
    // Always left to right, or a row of settings would show it backwards.
    let across = Layout::left_to_right(Align::Center);
    ui.allocate_ui_with_layout(size, across, |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let (rect, resp) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click());
        ui.painter()
            .circle_stroke(rect.center(), 10.0, Stroke::new(1.5_f32, p.text_3));
        ui.painter().line_segment(
            [
                rect.center() + vec2(-6.0, 6.0),
                rect.center() + vec2(6.0, -6.0),
            ],
            Stroke::new(1.5_f32, p.text_3),
        );
        if current.is_none() {
            ui.painter()
                .circle_stroke(rect.center(), 13.0, Stroke::new(2.0_f32, p.accent));
        }
        let own = current.is_none();
        control(ui, &resp, 13.0, || {
            let name = named(ui, "Theme default");
            WidgetInfo::selected(WidgetType::RadioButton, ui.is_enabled(), own, name)
        });
        if resp.on_hover_text("Theme default").clicked() && !own {
            *current = None;
            changed = true;
        }
        for (hex, name) in crate::themes::ACCENTS {
            let color = crate::themes::parse_hex(hex).unwrap_or(p.accent);
            let (rect, resp) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click());
            ui.painter().circle_filled(rect.center(), 10.0, color);
            let chosen = current.as_deref() == Some(*hex);
            if chosen {
                ui.painter()
                    .circle_stroke(rect.center(), 13.0, Stroke::new(2.0_f32, color));
            }
            control(ui, &resp, 13.0, || {
                WidgetInfo::selected(
                    WidgetType::RadioButton,
                    ui.is_enabled(),
                    chosen,
                    named(ui, name),
                )
            });
            if resp.on_hover_text(*name).clicked() && !chosen {
                *current = Some((*hex).to_string());
                changed = true;
            }
        }
    });
    changed
}

pub fn percent_slider(ui: &mut Ui, value: &mut u32, max: u32) -> Response {
    step_slider(ui, value, max, 100)
}

pub fn step_slider(ui: &mut Ui, value: &mut u32, max: u32, home: u32) -> Response {
    let p = pal_ui(ui);
    let track_w = 180.0;
    let (rect, mut resp) = ui.allocate_exact_size(vec2(track_w, 32.0), Sense::click_and_drag());
    let knob_r = 11.0;
    let left = rect.left() + knob_r;
    let right = rect.right() - knob_r;
    let x_of = |v: u32| left + (right - left) * (v as f32 / max.max(1) as f32);
    if resp.dragged() || resp.clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let t = ((pos.x - left) / (right - left)).clamp(0.0, 1.0);
            let new = (t * max as f32).round() as u32;
            if new != *value {
                *value = new;
                resp.mark_changed();
            }
        }
    }
    if resp.has_focus() {
        let keys = egui::EventFilter {
            horizontal_arrows: true,
            ..Default::default()
        };
        ui.memory_mut(|m| m.set_focus_lock_filter(resp.id, keys));
        let steps = ui.input(|i| {
            i.num_presses(Key::ArrowRight) as i64 - i.num_presses(Key::ArrowLeft) as i64
        });
        let by = i64::from((max / 100).max(1));
        let new = (i64::from(*value) + steps * by).clamp(0, i64::from(max)) as u32;
        if steps != 0 && new != *value {
            *value = new;
            resp.mark_changed();
        }
    }
    if resp.double_clicked() && *value != home {
        *value = home;
        resp.mark_changed();
    }
    let cy = rect.center().y;
    let track = Rect::from_min_max(pos2(left, cy - 2.0), pos2(right, cy + 2.0));
    // A step lighter than the panel, or the rail cannot be seen on black.
    ui.painter().rect_filled(
        track,
        Rounding::same(2.0),
        theme::mix(p.card_hi, p.text, 0.16),
    );
    if *value != home && home > 0 && max > home {
        ui.painter()
            .circle_filled(pos2(x_of(home), cy), 1.5, p.text_3);
    }
    let kx = x_of((*value).min(max));
    ui.painter().rect_filled(
        Rect::from_min_max(track.min, pos2(kx, track.max.y)),
        Rounding::same(2.0),
        p.accent,
    );
    let knob = pos2(kx, cy);
    let lift = if resp.dragged() { 0.5 } else { 0.0 };
    ui.painter().circle_filled(
        knob + vec2(0.0, 1.5),
        knob_r + 1.0 + lift,
        Color32::from_black_alpha(if p.dark { 70 } else { 36 }),
    );
    ui.painter().circle_filled(knob, knob_r, Color32::WHITE);
    if !p.dark {
        ui.painter()
            .circle_stroke(knob, knob_r - 0.5, Stroke::new(1.0_f32, p.text_3));
    }
    control(ui, &resp, theme::radius::CONTROL, || {
        WidgetInfo::slider(ui.is_enabled(), f64::from(*value), named(ui, ""))
    });
    if resp.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

pub fn pretty_combo(combo: &str) -> String {
    sc_core::keys::pretty(combo)
}

pub fn monitor_picker(
    ui: &mut Ui,
    devices: &mut crate::app::Devices,
    selected: &mut String,
) -> bool {
    let p = pal_ui(ui);
    // Nobody is choosing a screen while another window is in front.
    if ui.input(|i| i.focused) {
        devices.refresh_previews(ui.ctx());
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs(4));
    }
    let monitors = devices.monitors.clone();
    let primary_id = monitors
        .iter()
        .find(|m| m.primary)
        .map(|m| m.id.clone())
        .unwrap_or_default();
    let active = if selected.is_empty() || !monitors.iter().any(|m| m.id == *selected) {
        primary_id
    } else {
        selected.clone()
    };
    let gap = 12.0;
    let avail = ui.available_width();
    let cols = (((avail + gap) / (190.0 + gap)).floor() as usize).clamp(1, monitors.len().max(1));
    let tw = ((avail - gap * (cols as f32 - 1.0)) / cols as f32)
        .floor()
        .min(270.0);
    let th = (tw * 9.0 / 16.0).round();
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(gap, 14.0);
        for m in &monitors {
            let (rect, resp) = ui.allocate_exact_size(vec2(tw, th + 44.0), Sense::click());
            let frame = Rect::from_min_size(rect.min, vec2(tw, th));
            let on = m.id == active;
            let hover = ui.ctx().animate_bool_with_time(
                resp.id.with("hover"),
                resp.hovered(),
                theme::motion(0.12),
            );
            ui.painter()
                .rect_filled(frame, Rounding::same(10.0), Color32::from_gray(14));
            let (mw, mh) = (m.width.max(1) as f32, m.height.max(1) as f32);
            let fit = (tw / mw).min(th / mh);
            let image = Rect::from_center_size(frame.center(), vec2(mw * fit, mh * fit));
            match devices.preview(&m.id) {
                Some(tex) => {
                    egui::Image::new(egui::load::SizedTexture::new(tex.id(), image.size()))
                        .rounding(Rounding::same(8.0))
                        .paint_at(ui, image);
                }
                None => {
                    ui.painter().text(
                        frame.center(),
                        Align2::CENTER_CENTER,
                        "Preview unavailable",
                        FontId::new(12.0, egui::FontFamily::Proportional),
                        p.text_3,
                    );
                }
            }
            if !on && hover < 1.0 {
                ui.painter().rect_filled(
                    frame,
                    Rounding::same(10.0),
                    Color32::from_black_alpha((70.0 * (1.0 - hover)) as u8),
                );
            }
            let (stroke, width) = if on {
                (p.accent, 2.5)
            } else if resp.hovered() {
                (p.text_3, 1.5)
            } else {
                (p.line, 1.0_f32)
            };
            ui.painter()
                .rect_stroke(frame, Rounding::same(10.0), Stroke::new(width, stroke));
            let badge = Rect::from_min_size(frame.left_top() + vec2(8.0, 8.0), vec2(22.0, 22.0));
            ui.painter()
                .rect_filled(badge, Rounding::same(7.0), Color32::from_black_alpha(170));
            ui.painter().text(
                badge.center(),
                Align2::CENTER_CENTER,
                &m.id,
                FontId::new(12.0, theme::semibold()),
                Color32::WHITE,
            );
            if on {
                let tag = "Recording this screen";
                let galley = ui.painter().layout_no_wrap(
                    tag.to_string(),
                    FontId::new(11.0, theme::semibold()),
                    theme::on_accent(&p),
                );
                let pill = Rect::from_min_size(
                    pos2(frame.left() + 8.0, frame.bottom() - 28.0),
                    galley.size() + vec2(16.0, 8.0),
                );
                ui.painter()
                    .rect_filled(pill, Rounding::same(pill.height() / 2.0), p.accent);
                ui.painter().galley(
                    pill.center() - galley.size() / 2.0,
                    galley,
                    theme::on_accent(&p),
                );
            }
            let title = match m.name.trim() {
                "" => format!("Screen {}", m.id),
                name => name.to_string(),
            };
            let hz = (m.refresh_mhz as f32 / 1000.0).round();
            let mut line = format!("{}\u{00D7}{}", m.width, m.height);
            if hz > 0.0 {
                line.push_str(&format!(" \u{00B7} {hz:.0} Hz"));
            }
            if m.primary {
                line.push_str(" \u{00B7} Main");
            }
            ui.painter().text(
                pos2(rect.left() + 2.0, frame.bottom() + 8.0),
                Align2::LEFT_TOP,
                title,
                FontId::new(13.0, theme::semibold()),
                p.text,
            );
            ui.painter().text(
                pos2(rect.left() + 2.0, frame.bottom() + 26.0),
                Align2::LEFT_TOP,
                line,
                FontId::new(12.0, egui::FontFamily::Proportional),
                p.text_2,
            );
            control(ui, &resp, 10.0, || {
                let name = format!("Screen {}, {}", m.id, m.name);
                WidgetInfo::selected(WidgetType::RadioButton, ui.is_enabled(), on, name)
            });
            if resp.clicked() && !on {
                *selected = if m.primary {
                    String::new()
                } else {
                    m.id.clone()
                };
                changed = true;
            }
        }
    });
    changed
}

#[cfg(test)]
mod search_tests {
    use super::*;

    #[test]
    fn an_empty_query_matches_everything() {
        let ctx = egui::Context::default();
        set_search_query(&ctx, "   ");
        assert!(search_query(&ctx).is_empty());
        assert!(matches_query(&ctx, &["Display"]));
    }

    #[test]
    fn a_query_matches_label_or_hint_ignoring_case() {
        let ctx = egui::Context::default();
        set_search_query(&ctx, " Sound ");
        assert_eq!(search_query(&ctx), "sound");
        assert!(matches_query(&ctx, &["System sound", ""]));
        assert!(matches_query(
            &ctx,
            &["Save as a preset", "Keeps the current sound"]
        ));
        assert!(!matches_query(&ctx, &["Display", "Which screen to record"]));
    }

    #[test]
    fn the_row_counter_starts_over_each_frame() {
        let ctx = egui::Context::default();
        reset_rows(&ctx);
        assert_eq!(rows_drawn(&ctx), 0);
        bump_rows(&ctx);
        bump_rows(&ctx);
        assert_eq!(rows_drawn(&ctx), 2);
        reset_rows(&ctx);
        assert_eq!(rows_drawn(&ctx), 0);
    }
}

pub fn value_label(ui: &mut Ui, text: &str) {
    let p = pal_ui(ui);
    let galley = ui.painter().layout_no_wrap(
        text.to_string(),
        egui::FontId::new(13.0, egui::FontFamily::Proportional),
        p.text_2,
    );
    let (rect, _) = ui.allocate_exact_size(vec2(56.0, 24.0), Sense::hover());
    ui.painter().galley(
        pos2(
            rect.right() - galley.size().x,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        p.text_2,
    );
}

#[cfg(test)]
mod segmented_tests {
    use super::*;
    use crate::testkit::Harness;
    use egui::Modifiers;

    #[test]
    fn two_controls_with_the_same_labels_work_independently() {
        let mut h = Harness::new();
        let (mut a, mut b) = (Some(60u32), false);
        let draw = |h: &mut Harness, a: &mut Option<u32>, b: &mut bool| {
            h.frame(Vec::new(), Modifiers::NONE, &mut |ui| {
                ui.horizontal(|ui| {
                    segmented(ui, a, &[(None, "Keep"), (Some(30), "30"), (Some(60), "60")]);
                });
                ui.horizontal(|ui| {
                    segmented(ui, b, &[(false, "Keep"), (true, "Off")]);
                });
            });
        };
        draw(&mut h, &mut a, &mut b);
        draw(&mut h, &mut a, &mut b);
        let first = h.at("Keep", 0).unwrap().center();
        h.click(first, &mut |ui| {
            ui.horizontal(|ui| {
                segmented(
                    ui,
                    &mut a,
                    &[(None, "Keep"), (Some(30), "30"), (Some(60), "60")],
                );
            });
            ui.horizontal(|ui| {
                segmented(ui, &mut b, &[(false, "Keep"), (true, "Off")]);
            });
        });
        assert_eq!((a, b), (None, false));
        let off = h.at("Off", 0).unwrap().center();
        h.click(off, &mut |ui| {
            ui.horizontal(|ui| {
                segmented(
                    ui,
                    &mut a,
                    &[(None, "Keep"), (Some(30), "30"), (Some(60), "60")],
                );
            });
            ui.horizontal(|ui| {
                segmented(ui, &mut b, &[(false, "Keep"), (true, "Off")]);
            });
        });
        assert_eq!((a, b), (None, true));
        let second = h.at("Keep", 1).unwrap().center();
        h.click(second, &mut |ui| {
            ui.horizontal(|ui| {
                segmented(
                    ui,
                    &mut a,
                    &[(None, "Keep"), (Some(30), "30"), (Some(60), "60")],
                );
            });
            ui.horizontal(|ui| {
                segmented(ui, &mut b, &[(false, "Keep"), (true, "Off")]);
            });
        });
        assert_eq!((a, b), (None, false));
    }
}

#[cfg(test)]
mod row_tests {
    use super::*;
    use crate::testkit::Harness;

    const LONG: &str = "A very long explanation that goes on and on about what this setting does, much too long to fit beside the controls on the right of the row";

    fn draw(h: &mut Harness, on: &mut bool, width: f32) {
        h.size.x = width;
        for _ in 0..3 {
            h.frame(Vec::new(), egui::Modifiers::NONE, &mut |ui| {
                section(ui, None, |s| {
                    s.row("Label", Some(LONG), |ui| {
                        toggle(ui, on);
                        quiet_button(ui, None, "Remove");
                    });
                });
            });
        }
    }

    fn hint_right(h: &Harness) -> f32 {
        h.texts
            .iter()
            .filter(|(t, _)| t.starts_with("A very long"))
            .map(|(_, r)| r.right())
            .fold(0.0, f32::max)
    }

    #[test]
    fn a_long_hint_stops_before_the_controls() {
        let mut h = Harness::new();
        let mut on = false;
        for width in [620.0, 700.0, 900.0] {
            draw(&mut h, &mut on, width);
            let remove = h.at("Remove", 0).expect("the button is drawn");
            let hint = hint_right(&h);
            assert!(hint > 0.0, "the hint is drawn at {width}");
            assert!(
                hint <= remove.left(),
                "hint ends at {hint} but the button starts at {}",
                remove.left()
            );
        }
    }

    #[test]
    fn a_hint_gets_two_lines_and_its_row_grows_to_fit() {
        let mut h = Harness::new();
        let hint = "Clips are sorted into a folder for each game, named after the game, and the rest go in the main one";
        for (width, lines) in [(900.0, 1), (620.0, 2)] {
            h.size.x = width;
            for _ in 0..3 {
                h.frame(Vec::new(), egui::Modifiers::NONE, &mut |ui| {
                    section(ui, None, |s| {
                        s.row("Label", Some(hint), |ui| {
                            quiet_button(ui, None, "Remove");
                        });
                        s.row("Next", None, |_| {});
                    });
                });
            }
            let hint = h.at(hint, 0).unwrap();
            assert_eq!((hint.height() / 14.0).round() as i32, lines, "{hint:?}");
            assert!(hint.bottom() + 6.0 < h.at("Next", 0).unwrap().top());
        }
    }

    #[test]
    fn a_control_sits_beside_its_label_as_long_as_it_fits() {
        let lengths = [
            (15u32, "15 s"),
            (30, "30 s"),
            (45, "45 s"),
            (60, "1 min"),
            (120, "2 min"),
        ];
        let mut secs = 30;
        for (width, beside) in [(560.0, true), (330.0, false)] {
            let mut h = Harness::new().sized(width + 16.0, 400.0);
            for _ in 0..3 {
                h.frame(Vec::new(), egui::Modifiers::NONE, &mut |ui| {
                    section(ui, None, |s| {
                        s.row("Keep the last", Some("Length of each saved clip"), |ui| {
                            segmented(ui, &mut secs, &lengths);
                        });
                    });
                });
            }
            let label = h.at("Keep the last", 0).unwrap();
            let first = h.at("15 s", 0).unwrap();
            let hint = h.at("Length of each saved clip", 0).unwrap();
            assert_eq!(first.top() < hint.bottom(), beside, "at {width}");
            assert!(first.left() > label.right() || !beside);
            assert!(first.left() > 0.0 && h.at("2 min", 0).unwrap().right() < width);
        }
    }

    #[test]
    fn a_pair_shares_one_line_as_long_as_it_fits() {
        for (width, beside) in [(500.0, true), (300.0, false)] {
            let mut h = Harness::new().sized(width, 400.0);
            for _ in 0..3 {
                h.frame(Vec::new(), egui::Modifiers::NONE, &mut |ui| {
                    section(ui, None, |s| {
                        s.pair(
                            "both",
                            None,
                            |ui| {
                                ui.allocate_space(vec2(180.0, 30.0));
                                ui.label("Left");
                            },
                            |ui| {
                                ui.allocate_space(vec2(100.0, 30.0));
                                ui.label("Right");
                            },
                        );
                    });
                });
            }
            let (left, right) = (h.at("Left", 0).unwrap(), h.at("Right", 0).unwrap());
            assert_eq!(right.top() < left.bottom(), beside, "at {width}");
            assert!(right.left() > 0.0);
        }
    }

    #[test]
    fn a_short_hint_is_shown_in_full() {
        let mut h = Harness::new();
        let mut on = false;
        for _ in 0..3 {
            h.frame(Vec::new(), egui::Modifiers::NONE, &mut |ui| {
                section(ui, None, |s| {
                    s.row("Label", Some("Short hint"), |ui| {
                        toggle(ui, &mut on);
                    });
                });
            });
        }
        assert!(h.has("Label"));
        assert!(h.has("Short hint"));
    }

    #[test]
    fn rows_without_a_hint_keep_their_label_and_controls() {
        let mut h = Harness::new();
        let mut on = false;
        for _ in 0..3 {
            h.frame(Vec::new(), egui::Modifiers::NONE, &mut |ui| {
                section(ui, None, |s| {
                    s.row("Only a label", None, |ui| {
                        quiet_button(ui, None, "Go");
                    });
                });
            });
        }
        let label = h.at("Only a label", 0).unwrap();
        let go = h.at("Go", 0).unwrap();
        assert!(label.right() < go.left());
        assert!((label.center().y - go.center().y).abs() < 6.0);
        let _ = &mut on;
    }

    #[test]
    fn a_long_value_in_the_controls_leaves_the_label_and_hint_alone() {
        let path = "C:\\Users\\someone\\AppData\\Local\\Temp\\a\\very\\long\\folder\\name\\that\\never\\ends\\clips";
        for width in [640.0, 760.0, 900.0] {
            let mut h = Harness::new().sized(width, 400.0);
            for _ in 0..3 {
                h.frame(Vec::new(), egui::Modifiers::NONE, &mut |ui| {
                    section(ui, None, |s| {
                        s.row("Clips folder", Some("Where saved clips go"), |ui| {
                            quiet_button(ui, None, "Open");
                            ui.add(egui::Label::new(path).truncate());
                        });
                    });
                });
            }
            let label = h.at("Clips folder", 0).expect("the label is drawn");
            let hint = h
                .at("Where saved clips go", 0)
                .expect("the hint is shown in full");
            let value = h
                .texts
                .iter()
                .find(|(t, _)| t.starts_with("C:\\Users"))
                .map(|(_, r)| *r)
                .expect("the value is drawn");
            assert!(
                label.right().max(hint.right()) < value.left(),
                "text ends at {} but the value starts at {} at {width}",
                label.right().max(hint.right()),
                value.left()
            );
        }
    }
}

#[cfg(test)]
mod funky_tests {
    use super::*;
    use crate::testkit::Harness;

    #[test]
    fn the_funky_button_shows_its_label_clicks_and_spins() {
        let mut h = Harness::new();
        let mut clicked = 0;
        let mut draw = |ui: &mut Ui| {
            if funky_button(ui, "x", "Clip roulette", false).clicked() {
                clicked += 1;
            }
        };
        h.frame(Vec::new(), egui::Modifiers::NONE, &mut draw);
        assert!(h.has("Clip roulette"));
        h.click_text("Clip roulette", &mut draw);
        assert_eq!(clicked, 1);
        let mut h = Harness::new();
        h.frame(Vec::new(), egui::Modifiers::NONE, &mut |ui| {
            funky_button(ui, "x", "Clip roulette", true);
        });
        assert!(h.has("Spinning\u{2026}"));
        assert!(!h.has("Clip roulette"));
    }
}

#[cfg(test)]
mod keyboard_tests {
    use super::*;
    use crate::testkit::Harness;
    use egui::{epaint::Shape, Modifiers, RawInput};

    fn ringed(h: &Harness, add: &mut dyn FnMut(&mut Ui)) -> Option<Rect> {
        fn find(shape: &Shape) -> Option<Rect> {
            match shape {
                Shape::Rect(r) if r.stroke.color == Color32::from_rgb(0x6e, 0x9f, 0xff) => {
                    Some(r.rect)
                }
                Shape::Vec(list) => list.iter().find_map(find),
                _ => None,
            }
        }
        let out = h.ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, h.size)),
                time: Some(h.time + 0.05),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| add(ui));
                focus_ring(ctx);
            },
        );
        out.shapes.iter().find_map(|s| find(&s.shape))
    }

    #[test]
    fn the_ring_is_for_the_keyboard_and_keys_work_what_it_is_on() {
        let mut h = Harness::new();
        let (mut on, mut pressed) = (false, 0);
        let mut draw = |ui: &mut Ui| {
            if quiet_button(ui, None, "Go").clicked() {
                pressed += 1;
            }
            toggle(ui, &mut on);
        };
        h.frame(Vec::new(), Modifiers::NONE, &mut draw);
        assert_eq!(ringed(&h, &mut draw), None);
        h.key(Key::Tab, Modifiers::NONE, &mut draw);
        let ring = ringed(&h, &mut draw).expect("Tab shows the ring");
        assert!(ring.contains_rect(h.at("Go", 0).unwrap()));
        h.key(Key::Enter, Modifiers::NONE, &mut draw);
        h.key(Key::Tab, Modifiers::NONE, &mut draw);
        assert_ne!(ringed(&h, &mut draw), Some(ring), "Tab moves the ring on");
        h.key(Key::Space, Modifiers::NONE, &mut draw);
        h.click_text("Go", &mut draw);
        assert_eq!(ringed(&h, &mut draw), None, "a click hides it");
        assert!(on);
        assert_eq!(pressed, 2);
    }

    #[test]
    fn tab_stays_inside_an_open_dialog() {
        let mut h = Harness::new();
        let mut on = [false; 4];
        let mut draw = |ui: &mut Ui| {
            for t in &mut on[..2] {
                toggle(ui, t);
            }
            let shown = egui::Area::new(Id::new("dialog"))
                .sense(pointer_only(Sense::click()))
                .order(egui::Order::Foreground)
                .show(ui.ctx(), |ui| {
                    for t in &mut on[2..] {
                        toggle(ui, t);
                    }
                });
            keep_focus(ui.ctx(), shown.response.layer_id);
        };
        for _ in 0..3 {
            h.frame(Vec::new(), Modifiers::NONE, &mut draw);
        }
        let mut seen = Vec::new();
        for back in [false, false, false, false, true, true, true] {
            let keys = Modifiers {
                shift: back,
                ..Default::default()
            };
            h.key(Key::Tab, keys, &mut draw);
            h.frame(Vec::new(), Modifiers::NONE, &mut draw);
            let at = h.ctx.memory(|m| m.focused()).expect("something has it");
            let layer = h.ctx.read_response(at).unwrap().layer_id;
            assert_eq!(layer.order, egui::Order::Foreground);
            seen.push(at);
        }
        let (a, b) = (seen[0], seen[1]);
        assert_ne!(a, b);
        assert_eq!(seen, [a, b, a, b, a, b, a]);
    }

    #[test]
    fn only_one_shortcut_listens_at_a_time() {
        let mut h = Harness::new();
        let (mut a, mut b) = ("F9".to_string(), "F10".to_string());
        let mut draw = |ui: &mut Ui| {
            ui.input_mut(|i| i.focused = false);
            hotkey_field(ui, &mut a, "a");
            hotkey_field(ui, &mut b, "b");
        };
        h.frame(Vec::new(), Modifiers::NONE, &mut draw);
        h.click_nth("Change", 0, &mut draw);
        h.click_nth("Change", 0, &mut draw);
        assert!(h.at("Cancel", 0).is_some() && h.at("Cancel", 1).is_none());
        assert!(h.has("F9") && !h.has("F10"));
    }

    #[test]
    fn arrow_keys_move_a_slider() {
        let mut h = Harness::new();
        let mut value = 40;
        let mut draw = |ui: &mut Ui| {
            step_slider(ui, &mut value, 200, 100);
        };
        h.frame(Vec::new(), Modifiers::NONE, &mut draw);
        h.key(Key::Tab, Modifiers::NONE, &mut draw);
        h.frame(Vec::new(), Modifiers::NONE, &mut draw);
        for key in [Key::ArrowRight, Key::ArrowRight, Key::ArrowLeft] {
            h.key(key, Modifiers::NONE, &mut draw);
        }
        assert_eq!(value, 42);
    }

    #[test]
    fn screen_readers_hear_which_setting_a_control_belongs_to() {
        let h = Harness::new();
        h.ctx.enable_accesskit();
        let mut on = true;
        let mut mode = 1;
        let out = h.ctx.run(RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                section(ui, None, |s| {
                    s.row("Start with Windows", None, |ui| {
                        toggle(ui, &mut on);
                    });
                    s.row("Quality", None, |ui| {
                        segmented(ui, &mut mode, &[(1, "High"), (2, "Low")]);
                    });
                    s.row("File name", None, |ui| {
                        text_box(ui, &mut String::new(), "", "e.g. clip", 200.0, 40);
                    });
                });
                swatches(ui, &[[0xff, 0, 0]], Some([0xff, 0, 0]));
            });
        });
        let said: Vec<String> = out
            .platform_output
            .accesskit_update
            .expect("a tree for the screen reader")
            .nodes
            .iter()
            .filter_map(|(_, n)| n.name().map(str::to_string))
            .collect();
        for name in [
            "Start with Windows",
            "Quality, High",
            "Quality, Low",
            "File name",
            "Red",
        ] {
            assert!(said.iter().any(|s| s == name), "{name} is not in {said:?}");
        }
    }

    #[test]
    fn the_rainbow_only_turns_under_the_pointer() {
        let mut h = Harness::new();
        let mut on = false;
        let mut draw = |ui: &mut Ui| {
            funky_button(ui, "x", "Clip roulette", false);
            toggle(ui, &mut on);
        };
        let mut settle = |h: &mut Harness| {
            for _ in 0..10 {
                h.frame(Vec::new(), Modifiers::NONE, &mut draw);
            }
            h.ctx.has_requested_repaint()
        };
        assert!(!settle(&mut h), "it costs nothing at rest");
        let on_it = h.at("Clip roulette", 0).unwrap().center();
        let move_to = |h: &mut Harness, at| {
            let moved = vec![egui::Event::PointerMoved(at)];
            h.frame(moved, Modifiers::NONE, &mut |_| {});
        };
        move_to(&mut h, on_it);
        assert!(settle(&mut h));
        move_to(&mut h, pos2(900.0, 900.0));
        assert!(!settle(&mut h));
        theme::REDUCED.set(true);
        move_to(&mut h, on_it);
        assert!(!settle(&mut h));
        theme::REDUCED.set(false);
    }
}
