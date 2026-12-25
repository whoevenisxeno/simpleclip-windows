//! The clip library view: SimpleClip's Clips screen, used for the vault, for
//! picking your own clips and for a friend's shared clips, with the habits of
//! a file manager (select, drag onto folders, keyboard, grid or list).

use super::thumbs::{Source, Thumbs};
use crate::look::theme::{self, icon, mix, pal_ui};
use crate::look::widgets;
use crate::look::widgets::{menu_item, menu_style};
use crate::media::{self, Tag};
use eframe::egui::{
    self, pos2, text::LayoutJob, text::TextWrapping, vec2, Align2, Color32, FontFamily, FontId,
    Rect, Response, RichText, Rounding, Sense, Stroke, Ui,
};
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::time::SystemTime;

const CARD_MIN: f32 = 220.0;
const GAP: f32 = 14.0;
const ROW: f32 = 48.0;
/// Room under a card for its title, details, bookmarks and description.
const CAPTION: f32 = 80.0;

/// One thing in a library: a clip or, in a file listing, a folder.
#[derive(Clone)]
pub struct Item {
    /// Unique in its library: a path.
    pub id: String,
    pub name: String,
    pub game: String,
    pub taken: SystemTime,
    pub bytes: u64,
    /// The folder it is in, "" for the top.
    pub folder: String,
    pub tags: Vec<Tag>,
    pub note: String,
    pub owner: String,
    pub dir: bool,
    /// For a folder, how much is inside.
    pub count: usize,
    pub preview: Source,
    pub can_change: bool,
    /// A small label on the picture, such as "On this PC".
    pub badge: Option<&'static str>,
    /// Not seen yet: 1 for a file, or how many such files a folder holds.
    pub new: usize,
}

impl Item {
    pub fn is_image(&self) -> bool {
        self.name.to_ascii_lowercase().ends_with(".png")
            || self.name.to_ascii_lowercase().ends_with(".jpg")
    }

    /// The name shown big: yours if you gave one, otherwise the game.
    pub fn title(&self) -> String {
        if self.dir {
            return self.name.clone();
        }
        let stem = self
            .name
            .rsplit_once('.')
            .map_or(self.name.as_str(), |(s, _)| s);
        if media::is_default_name(&self.name) {
            self.game.clone()
        } else {
            stem.to_string()
        }
    }

    fn detail(&self) -> String {
        if self.dir {
            return match self.count {
                0 => "Empty".into(),
                1 => "1 item".into(),
                n => format!("{n} items"),
            };
        }
        let mut parts = Vec::new();
        // A friend's list says nothing about when.
        if media::unix_secs(self.taken) > 0 {
            parts.push(format!(
                "{} {}",
                media::day_label(self.taken),
                media::time_label(self.taken)
            ));
        }
        if self.bytes > 0 {
            parts.push(crate::safe::size_text(self.bytes));
        }
        if !self.owner.is_empty() {
            parts.push(self.owner.clone());
        }
        parts.join("  \u{2022}  ")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Group {
    /// Folders and files, like a file manager.
    #[default]
    Folder,
    Game,
    Date,
    Bookmark,
}

/// The order inside a folder. The words say what comes first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    #[default]
    Newest,
    Name,
    Biggest,
    Game,
    Person,
}

impl Sort {
    fn order(self, a: &Item, b: &Item) -> Ordering {
        let text = |a: &str, b: &str| a.to_lowercase().cmp(&b.to_lowercase());
        match self {
            Sort::Newest => b.taken.cmp(&a.taken),
            Sort::Biggest => b.bytes.cmp(&a.bytes),
            Sort::Game if !a.dir => text(&a.game, &b.game).then(b.taken.cmp(&a.taken)),
            Sort::Person if !a.dir => text(&a.owner, &b.owner).then(b.taken.cmp(&a.taken)),
            _ => Ordering::Equal,
        }
        .then_with(|| text(&a.title(), &b.title()))
        .then_with(|| a.id.cmp(&b.id))
    }
}

#[derive(Default)]
pub struct View {
    pub search: String,
    pub group: Group,
    pub sort: Sort,
    /// The other way round.
    pub back: bool,
    /// The one heading to show, or in folders the one bookmark.
    pub only: Option<String>,
    pub list: bool,
    pub selected: BTreeSet<String>,
    anchor: Option<String>,
    dragging: Vec<String>,
    /// The new files that were on screen in the last frame.
    pub looked: Vec<String>,
}

impl View {
    pub fn new(group: Group) -> Self {
        Self {
            group,
            ..Default::default()
        }
    }

    pub fn clear(&mut self) {
        self.selected.clear();
        self.anchor = None;
        self.dragging.clear();
    }
}

/// An entry of a right-click menu.
pub enum Entry<C> {
    Item(String, C),
    Sub(String, Vec<(String, C)>),
    Line,
}

/// What the person did.
pub enum Out<C> {
    /// Clicked a clip or a folder.
    Open(String),
    /// Chose something from a menu, for these items.
    Menu(C, Vec<String>),
    /// Dragged items onto a folder.
    Drop(Vec<String>, String),
    Delete(Vec<String>),
    Rename(String),
    Up,
}

pub struct Setup<'a, C> {
    /// Clicking selects instead of opening, for choosing clips to send.
    pub picking: bool,
    /// What a right click offers for the items it applies to.
    pub menu: &'a dyn Fn(&[&Item]) -> Vec<Entry<C>>,
    pub empty: &'a str,
}

/// The search box and the grouping switch from the Clips toolbar.
pub fn toolbar(
    ui: &mut Ui,
    view: &mut View,
    groups: &[(Group, &str)],
    extra: impl FnOnce(&mut Ui),
) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        search_box(ui, &mut view.search);
        if widgets::segmented(ui, &mut view.group, groups) {
            view.only = None;
        }
        extra(ui);
    });
}

/// The search box and how to sort, for a listing with folders.
pub fn sort_bar(ui: &mut Ui, view: &mut View, people: bool, extra: impl FnOnce(&mut Ui)) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        search_box(ui, &mut view.search);
        let mut by = vec![
            (Sort::Newest, "Date"),
            (Sort::Name, "Name"),
            (Sort::Biggest, "Size"),
            (Sort::Game, "Game"),
        ];
        if people {
            by.push((Sort::Person, "Person"));
        }
        if widgets::segmented(ui, &mut view.sort, &by) {
            view.back = false;
        }
        let (glyph, word) = if view.back {
            ("\u{E74A}", "Up")
        } else {
            ("\u{E74B}", "Down")
        };
        if widgets::icon_button(ui, glyph, word, "Reverse the order", false).clicked() {
            view.back = !view.back;
        }
        extra(ui);
    });
}

/// The search field used by every listing.
pub fn search_box(ui: &mut Ui, text: &mut String) {
    let p = pal_ui(ui);
    egui::Frame::none()
        .fill(p.card_hi)
        .rounding(Rounding::same(9.0))
        .inner_margin(egui::Margin::symmetric(10.0, 0.0))
        .show(ui, |ui| {
            ui.set_height(30.0);
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if theme::has_icons(ui.ctx()) {
                    ui.label(
                        RichText::new(icon::SEARCH)
                            .family(theme::icons())
                            .size(13.0)
                            .color(p.text_2),
                    );
                }
                let hint = widgets::hint(ui, "Search");
                ui.add(
                    egui::TextEdit::singleline(text)
                        .hint_text(hint)
                        .frame(false)
                        .desired_width(120.0),
                );
            });
        });
}

/// A pill that filters the library, as in Clips.
fn chip(ui: &mut Ui, label: &str, on: bool, dot: Option<[u8; 3]>) -> bool {
    let p = pal_ui(ui);
    let font = FontId::new(13.0, FontFamily::Proportional);
    let galley = ui.painter().layout_no_wrap(label.to_string(), font, p.text);
    let lead = if dot.is_some() { 16.0 } else { 0.0 };
    let size = galley.size() + vec2(24.0 + lead, 12.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let (bg, fg) = if on {
        (p.accent, theme::on_accent(&p))
    } else if resp.hovered() {
        (mix(p.card_hi, p.text, 0.06), p.text)
    } else {
        (p.card_hi, p.text)
    };
    ui.painter()
        .rect_filled(rect, Rounding::same(size.y / 2.0), bg);
    if let Some(c) = dot {
        ui.painter().circle_filled(
            pos2(rect.left() + 14.0, rect.center().y),
            4.5,
            Color32::from_rgb(c[0], c[1], c[2]),
        );
    }
    let at = pos2(
        rect.left() + 12.0 + lead,
        rect.center().y - galley.size().y / 2.0,
    );
    ui.painter().galley_with_override_text_color(at, galley, fg);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.clicked()
}

/// The headings an item belongs under.
fn keys(item: &Item, group: Group) -> Vec<(String, Option<[u8; 3]>)> {
    match group {
        Group::Game => vec![(item.game.clone(), None)],
        Group::Date => vec![(media::day_label(item.taken), None)],
        Group::Bookmark if item.tags.is_empty() => vec![("No bookmark".into(), None)],
        Group::Bookmark => item
            .tags
            .iter()
            .map(|t| (t.name.clone(), Some(t.color)))
            .collect(),
        Group::Folder => vec![(String::new(), None)],
    }
}

pub struct Section<'a> {
    pub label: String,
    pub color: Option<[u8; 3]>,
    pub items: Vec<&'a Item>,
}

/// Groups clips as SimpleClip does: newest first, bookmarks in their order.
pub fn sections<'a>(items: &[&'a Item], group: Group) -> Vec<Section<'a>> {
    let mut out: Vec<Section> = Vec::new();
    for item in items {
        for (label, color) in keys(item, group) {
            match out.iter_mut().find(|s| s.label == label) {
                Some(s) => s.items.push(item),
                None => out.push(Section {
                    label,
                    color,
                    items: vec![item],
                }),
            }
        }
    }
    out
}

/// What the file listing of `folder` shows, or every match when searching or
/// grouping. `items` is the whole library.
pub fn visible<'a>(items: &'a [Item], view: &View, folder: &str) -> Vec<&'a Item> {
    let needle = view.search.trim().to_lowercase();
    let matches = |i: &Item| {
        needle.is_empty()
            || [
                i.name.as_str(),
                i.game.as_str(),
                i.note.as_str(),
                i.owner.as_str(),
            ]
            .iter()
            .any(|t| t.to_lowercase().contains(&needle))
            || i.tags
                .iter()
                .any(|t| t.name.to_lowercase().contains(&needle))
    };
    let below = |i: &Item| {
        folder.is_empty() || i.folder == folder || i.folder.starts_with(&format!("{folder}/"))
    };
    let folders = view.group == Group::Folder;
    let mut out: Vec<&Item> = if folders {
        let tag = view.only.as_deref();
        items
            .iter()
            // Searching looks inside every folder below, as a file manager does.
            .filter(|i| {
                if needle.is_empty() && tag.is_none() {
                    i.folder == folder
                } else {
                    below(i)
                }
            })
            .filter(|i| tag.is_none_or(|tag| i.tags.iter().any(|t| t.name == tag)))
            .filter(|i| matches(i))
            .collect()
    } else {
        items.iter().filter(|i| !i.dir && matches(i)).collect()
    };
    let (sort, back) = if folders {
        (view.sort, view.back)
    } else {
        (Sort::Newest, false)
    };
    out.sort_by(|a, b| {
        let order = sort.order(a, b);
        b.dir
            .cmp(&a.dir)
            .then(if back { order.reverse() } else { order })
    });
    out
}

/// The bookmarks on the clips in `folder` and below, and on how many.
fn tags_below(items: &[Item], folder: &str) -> Vec<(Tag, usize)> {
    let start = format!("{folder}/");
    let mut out: Vec<(Tag, usize)> = Vec::new();
    for tag in items
        .iter()
        .filter(|i| folder.is_empty() || i.folder == folder || i.folder.starts_with(&start))
        .flat_map(|i| &i.tags)
    {
        match out.iter_mut().find(|(t, _)| t.name == tag.name) {
            Some((_, n)) => *n += 1,
            None => out.push((tag.clone(), 1)),
        }
    }
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.name.cmp(&b.0.name)));
    out
}

/// The selection after a click with Ctrl or Shift, over `order`.
fn select(view: &mut View, order: &[&Item], id: &str, shift: bool) {
    let at = |wanted: &str| order.iter().position(|i| i.id == wanted);
    let range = view.anchor.as_deref().and_then(at).zip(at(id));
    match range.filter(|_| shift) {
        Some((a, b)) => {
            for item in &order[a.min(b)..=a.max(b)] {
                view.selected.insert(item.id.clone());
            }
        }
        None => {
            if !view.selected.remove(id) {
                view.selected.insert(id.to_string());
            }
            view.anchor = Some(id.to_string());
        }
    }
}

fn line(ui: &Ui, text: &str, font: FontId, color: Color32, at: egui::Pos2, width: f32) {
    let mut job = LayoutJob::simple_singleline(text.to_string(), font, color);
    job.wrap = TextWrapping::truncate_at_width(width.max(10.0));
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(at, galley, color);
}

fn pill(ui: &Ui, text: &str, at: egui::Pos2) {
    let galley = ui.painter().layout_no_wrap(
        text.to_string(),
        FontId::new(11.0, theme::semibold()),
        Color32::WHITE,
    );
    let tag = Rect::from_min_size(at, galley.size() + vec2(14.0, 6.0));
    ui.painter().rect_filled(
        tag,
        Rounding::same(tag.height() / 2.0),
        Color32::from_black_alpha(150),
    );
    ui.painter()
        .galley(tag.center() - galley.size() / 2.0, galley, Color32::WHITE);
}

/// Whether most of something is inside what can be seen.
pub fn in_sight(ui: &Ui, rect: Rect) -> bool {
    ui.clip_rect().intersect(rect).height() >= rect.height() * 0.6
}

/// The label on something not seen yet. Returns how wide it came out.
fn new_pill(ui: &Ui, item: &Item, at: egui::Pos2) -> f32 {
    let p = pal_ui(ui);
    let text = if item.dir {
        format!("{} new", item.new)
    } else {
        "New".to_string()
    };
    let ink = theme::on_accent(&p);
    let galley = ui
        .painter()
        .layout_no_wrap(text, FontId::new(11.0, theme::semibold()), ink);
    let tag = Rect::from_min_size(at, galley.size() + vec2(14.0, 6.0));
    ui.painter()
        .rect_filled(tag, Rounding::same(tag.height() / 2.0), p.accent);
    ui.painter()
        .galley(tag.center() - galley.size() / 2.0, galley, ink);
    tag.width()
}

fn picture(ui: &Ui, thumbs: &mut Thumbs, item: &Item, rect: Rect, rounding: f32) {
    let p = pal_ui(ui);
    let round = Rounding::same(rounding);
    if item.dir {
        // Two sheets behind a picture of what is inside, as on the web page.
        let step = (rect.height() * 0.045).max(2.0);
        let sheet = |n: f32| {
            Rect::from_min_size(
                rect.min + vec2(step * n, step * (2.0 - n)),
                rect.size() - vec2(step * 2.0, step * 2.0),
            )
        };
        for (n, light) in [(2.0, 0.10), (1.0, 0.22)] {
            ui.painter()
                .rect_filled(sheet(n), round, mix(p.card, p.text, light));
            ui.painter()
                .rect_stroke(sheet(n), round, Stroke::new(1.0_f32, p.card));
        }
        let front = sheet(0.0);
        let shown = thumbs.get(&item.preview).map(|t| t.id());
        ui.painter().rect_filled(front, round, p.card_hi);
        if let Some(id) = shown {
            egui::Image::new(egui::load::SizedTexture::new(id, front.size()))
                .rounding(round)
                .paint_at(ui, front);
        }
        let glyph = |at, size, color| {
            let font = FontId::new(size, theme::icons());
            ui.painter()
                .text(at, Align2::CENTER_CENTER, icon::FOLDER, font, color);
        };
        if shown.is_none() {
            let size = (rect.height() * 0.38).min(46.0);
            glyph(front.center(), size, p.accent);
        } else if rect.width() > 100.0 {
            let at = front.right_bottom() - vec2(20.0, 19.0);
            ui.painter()
                .circle_filled(at, 14.0, Color32::from_black_alpha(170));
            glyph(at, 14.0, Color32::WHITE);
        }
        return;
    }
    match thumbs.get(&item.preview) {
        Some(texture) => egui::Image::new(egui::load::SizedTexture::new(texture.id(), rect.size()))
            .rounding(round)
            .paint_at(ui, rect),
        None => {
            ui.painter().rect_filled(rect, round, p.card_hi);
            let (glyph, word) = match &item.preview {
                Source::None => (
                    if item.is_image() {
                        icon::CAMERA
                    } else {
                        icon::CLIPS
                    },
                    "",
                ),
                other if thumbs.gave_up(other) => (icon::CLIPS, "No preview"),
                _ => ("", "Loading"),
            };
            if !glyph.is_empty() && theme::has_icons(ui.ctx()) {
                ui.painter().text(
                    rect.center() - vec2(0.0, if word.is_empty() { 0.0 } else { 10.0 }),
                    Align2::CENTER_CENTER,
                    glyph,
                    FontId::new((rect.height() * 0.24).min(26.0), theme::icons()),
                    p.text_3,
                );
            }
            if rect.width() > 100.0 {
                ui.painter().text(
                    rect.center() + vec2(0.0, if glyph.is_empty() { 0.0 } else { 14.0 }),
                    Align2::CENTER_CENTER,
                    word,
                    FontId::new(12.0, FontFamily::Proportional),
                    p.text_3,
                );
            }
        }
    }
}

/// The round tick in a card's corner.
fn tick(ui: &Ui, centre: egui::Pos2, on: bool) {
    let p = pal_ui(ui);
    if on {
        ui.painter().circle_filled(centre, 11.0, p.accent);
        ui.painter().text(
            centre,
            Align2::CENTER_CENTER,
            "\u{E73E}",
            FontId::new(12.0, theme::icons()),
            theme::on_accent(&p),
        );
    } else {
        ui.painter()
            .circle_filled(centre, 11.0, Color32::from_black_alpha(120));
        ui.painter().circle_stroke(
            centre,
            10.0,
            Stroke::new(1.5_f32, Color32::from_white_alpha(220)),
        );
    }
}

struct Frame<'a, 'b, C> {
    view: &'a mut View,
    thumbs: &'a mut Thumbs,
    setup: &'a Setup<'b, C>,
    all: &'a [Item],
    order: Vec<&'a Item>,
    out: Vec<Out<C>>,
    /// The folder under the pointer while dragging.
    over: Option<String>,
}

impl<'a, C: Clone> Frame<'a, '_, C> {
    /// The items an action on `item` applies to: the selection if it is part
    /// of it, otherwise just itself.
    fn targets(&self, item: &Item) -> Vec<String> {
        if self.view.selected.contains(&item.id) {
            self.view.selected.iter().cloned().collect()
        } else {
            vec![item.id.clone()]
        }
    }

    fn react(&mut self, ui: &mut Ui, item: &'a Item, resp: &Response, tick_at: Option<Rect>) {
        let (ctrl, shift) = ui.input(|i| (i.modifiers.command, i.modifiers.shift));
        if resp.clicked() {
            let on_tick = tick_at
                .zip(resp.interact_pointer_pos())
                .is_some_and(|(r, at)| r.contains(at));
            let selecting = on_tick || ctrl || shift || !self.view.selected.is_empty();
            if self.setup.picking {
                if item.dir {
                    self.out.push(Out::Open(item.id.clone()));
                } else {
                    select(self.view, &self.order, &item.id, shift);
                }
            } else if selecting {
                select(self.view, &self.order, &item.id, shift);
            } else {
                self.out.push(Out::Open(item.id.clone()));
            }
        }
        if resp.drag_started() && !self.setup.picking {
            self.view.dragging = self.targets(item);
        }
        if item.dir
            && !self.view.dragging.is_empty()
            && !self.view.dragging.contains(&item.id)
            && ui.rect_contains_pointer(resp.rect)
        {
            self.over = Some(item.id.clone());
            let accent = pal_ui(ui).accent;
            ui.painter().rect_stroke(
                resp.rect.expand(3.0),
                Rounding::same(12.0),
                Stroke::new(2.0_f32, accent),
            );
        }
        if !self.setup.picking {
            let ids = self.targets(item);
            let all = self.all;
            let chosen: Vec<&Item> = all.iter().filter(|i| ids.contains(&i.id)).collect();
            let menu = self.setup.menu;
            let mut picked = None;
            resp.context_menu(|ui| {
                ui.set_min_width(200.0);
                menu_style(ui);
                let button = menu_item;
                for entry in menu(&chosen) {
                    match entry {
                        Entry::Line => {
                            ui.separator();
                        }
                        Entry::Item(label, command) => {
                            if button(ui, &label) {
                                picked = Some(command);
                                ui.close_menu();
                            }
                        }
                        Entry::Sub(label, list) => {
                            ui.menu_button(label, |ui| {
                                menu_style(ui);
                                for (label, command) in list {
                                    if button(ui, &label) {
                                        picked = Some(command);
                                        ui.close_menu();
                                    }
                                }
                            });
                        }
                    }
                }
            });
            if let Some(command) = picked {
                self.out.push(Out::Menu(command, ids));
            }
        }
    }

    fn card(&mut self, ui: &mut Ui, item: &'a Item, width: f32) {
        let height = (width * 9.0 / 16.0).round();
        let (whole, resp) =
            ui.allocate_exact_size(vec2(width, height + CAPTION), Sense::click_and_drag());
        let image = Rect::from_min_size(whole.min, vec2(width, height));
        let tick_at = Rect::from_center_size(image.left_top() + vec2(19.0, 19.0), vec2(30.0, 30.0));
        if ui.is_rect_visible(whole) {
            let p = pal_ui(ui);
            let hovered = resp.hovered() && self.view.dragging.is_empty();
            let chosen = self.view.selected.contains(&item.id);
            picture(ui, self.thumbs, item, image, 10.0);
            if let Some(badge) = item.badge {
                let galley_at = pos2(image.right() - 8.0, image.top() + 8.0);
                let width = ui
                    .painter()
                    .layout_no_wrap(
                        badge.to_string(),
                        FontId::new(11.0, theme::semibold()),
                        Color32::WHITE,
                    )
                    .size()
                    .x
                    + 14.0;
                pill(ui, badge, galley_at - vec2(width, 0.0));
            }
            if item.new > 0 {
                new_pill(ui, item, image.left_bottom() + vec2(8.0, -27.0));
                if !item.dir && in_sight(ui, whole) {
                    self.view.looked.push(item.id.clone());
                }
            }
            if hovered && !item.dir {
                ui.painter().rect_filled(
                    image,
                    Rounding::same(10.0),
                    Color32::from_black_alpha(60),
                );
                if !self.setup.picking && self.view.selected.is_empty() {
                    ui.painter().circle_filled(
                        image.center(),
                        22.0,
                        Color32::from_white_alpha(235),
                    );
                    ui.painter().text(
                        image.center() + vec2(1.0, 0.0),
                        Align2::CENTER_CENTER,
                        icon::PLAY,
                        FontId::new(18.0, theme::icons()),
                        Color32::from_rgb(0x1d, 0x1d, 0x1f),
                    );
                }
            }
            let selectable = !(self.setup.picking && item.dir);
            if selectable && (chosen || hovered || !self.view.selected.is_empty()) {
                tick(ui, tick_at.center(), chosen);
            }
            if chosen {
                ui.painter().rect_stroke(
                    image.expand(2.0),
                    Rounding::same(12.0),
                    Stroke::new(2.0_f32, p.accent),
                );
            }
            line(
                ui,
                &item.title(),
                FontId::new(13.5, theme::semibold()),
                p.text,
                image.left_bottom() + vec2(0.0, 7.0),
                width,
            );
            line(
                ui,
                &item.detail(),
                FontId::new(12.0, FontFamily::Proportional),
                p.text_2,
                image.left_bottom() + vec2(0.0, 27.0),
                width,
            );
            let mut x = image.left();
            let y = image.bottom() + 52.0;
            for tag in item.tags.iter().take(3) {
                ui.painter().circle_filled(
                    pos2(x + 4.0, y),
                    4.0,
                    Color32::from_rgb(tag.color[0], tag.color[1], tag.color[2]),
                );
                let galley = ui.painter().layout_no_wrap(
                    tag.name.clone(),
                    FontId::new(11.5, FontFamily::Proportional),
                    p.text_2,
                );
                let w = galley.size().x;
                ui.painter()
                    .galley(pos2(x + 12.0, y - galley.size().y / 2.0), galley, p.text_2);
                x += w + 24.0;
                if x > image.right() - 40.0 {
                    break;
                }
            }
            if !item.note.is_empty() {
                let one = item.note.replace('\n', " ");
                // Under the bookmarks, or in their place.
                let top = if item.tags.is_empty() {
                    y - 8.0
                } else {
                    y + 9.0
                };
                line(
                    ui,
                    &one,
                    FontId::new(11.5, FontFamily::Proportional),
                    p.text_3,
                    pos2(image.left(), top),
                    width,
                );
            }
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let resp = if item.note.is_empty() {
            resp
        } else {
            resp.on_hover_text(&item.note)
        };
        self.react(ui, item, &resp, Some(tick_at));
    }

    fn row(&mut self, ui: &mut Ui, item: &'a Item) {
        let width = ui.available_width();
        let (rect, resp) = ui.allocate_exact_size(vec2(width, ROW), Sense::click_and_drag());
        let tick_at =
            Rect::from_center_size(pos2(rect.left() + 18.0, rect.center().y), vec2(30.0, ROW));
        if ui.is_rect_visible(rect) {
            let p = pal_ui(ui);
            let chosen = self.view.selected.contains(&item.id);
            if chosen || resp.hovered() {
                let fill = if chosen {
                    mix(p.card, p.accent, 0.22)
                } else {
                    p.card_hi
                };
                ui.painter().rect_filled(rect, Rounding::same(8.0), fill);
            }
            if chosen || resp.hovered() || !self.view.selected.is_empty() {
                tick(ui, tick_at.center(), chosen);
            }
            let image = Rect::from_min_size(
                pos2(rect.left() + 38.0, rect.top() + 6.0),
                vec2(64.0, ROW - 12.0),
            );
            picture(ui, self.thumbs, item, image, 5.0);
            let mut left = image.right() + 12.0;
            let top = rect.center().y - 9.0;
            if item.new > 0 {
                left += new_pill(ui, item, pos2(left, top - 1.0)) + 8.0;
                if !item.dir && in_sight(ui, rect) {
                    self.view.looked.push(item.id.clone());
                }
            }
            let wide = rect.width() > 620.0;
            let name_end = if wide {
                rect.right() - 380.0
            } else {
                rect.right() - 100.0
            };
            line(
                ui,
                &item.name,
                FontId::new(13.5, FontFamily::Proportional),
                p.text,
                pos2(left, top),
                name_end - left - 10.0,
            );
            let small = FontId::new(12.0, FontFamily::Proportional);
            if wide {
                let when = if item.dir {
                    item.detail()
                } else {
                    format!(
                        "{} {}",
                        media::day_label(item.taken),
                        media::time_label(item.taken)
                    )
                };
                line(
                    ui,
                    &when,
                    small.clone(),
                    p.text_2,
                    pos2(name_end, top + 1.0),
                    140.0,
                );
                line(
                    ui,
                    if item.dir { "Folder" } else { &item.game },
                    small.clone(),
                    p.text_2,
                    pos2(name_end + 150.0, top + 1.0),
                    110.0,
                );
                line(
                    ui,
                    &item.owner,
                    small.clone(),
                    p.text_2,
                    pos2(name_end + 268.0, top + 1.0),
                    56.0,
                );
            }
            if item.bytes > 0 {
                ui.painter().text(
                    pos2(rect.right() - 10.0, rect.center().y),
                    Align2::RIGHT_CENTER,
                    crate::safe::size_text(item.bytes),
                    small,
                    p.text_2,
                );
            }
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        self.react(ui, item, &resp, Some(tick_at));
    }

    fn block(&mut self, ui: &mut Ui, items: &[&'a Item]) {
        if self.view.list {
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for item in items {
                    self.row(ui, item);
                }
            });
            return;
        }
        let width = ui.available_width();
        let columns = (((width + GAP) / (CARD_MIN + GAP)).floor() as usize).max(1);
        let each = ((width - GAP * (columns as f32 - 1.0)) / columns as f32).floor();
        for row in items.chunks(columns) {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                for item in row {
                    self.card(ui, item, each);
                }
            });
            ui.add_space(8.0);
        }
    }
}

/// Draws the library and reports what was done with it.
pub fn show<C: Clone>(
    ui: &mut Ui,
    view: &mut View,
    thumbs: &mut Thumbs,
    items: &[Item],
    folder: &str,
    setup: &Setup<C>,
) -> Vec<Out<C>> {
    let p = pal_ui(ui);
    view.looked.clear();
    let mut shown = visible(items, view, folder);
    // Selected things that are gone must not be acted on.
    view.selected.retain(|id| items.iter().any(|i| &i.id == id));

    if view.group == Group::Folder {
        let tags = tags_below(items, folder);
        if let Some(only) = &view.only {
            // Its last clip lost the bookmark.
            if !tags.iter().any(|(t, _)| &t.name == only) {
                view.only = None;
                shown = visible(items, view, folder);
            }
        }
        if !tags.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                if chip(ui, "All", view.only.is_none(), None) {
                    view.only = None;
                }
                for (tag, n) in &tags {
                    let on = view.only.as_ref() == Some(&tag.name);
                    if chip(ui, &format!("{}  {n}", tag.name), on, Some(tag.color)) {
                        view.only = (!on).then(|| tag.name.clone());
                    }
                }
            });
        }
    } else {
        let all = sections(&shown, view.group);
        if view.group != Group::Date && all.len() > 1 {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                if chip(
                    ui,
                    &format!("All  {}", shown.len()),
                    view.only.is_none(),
                    None,
                ) {
                    view.only = None;
                }
                for s in &all {
                    let on = view.only.as_deref() == Some(s.label.as_str());
                    if chip(ui, &format!("{}  {}", s.label, s.items.len()), on, s.color) {
                        view.only = if on { None } else { Some(s.label.clone()) };
                    }
                }
            });
        }
        if let Some(only) = &view.only {
            let group = view.group;
            shown.retain(|i| keys(i, group).iter().any(|(k, _)| k == only));
        }
    }

    if shown.is_empty() {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            let text = if view.search.trim().is_empty() {
                setup.empty
            } else {
                "Nothing matches your search."
            };
            widgets::small(ui, text);
        });
        ui.add_space(24.0);
    }

    let grouped = (view.group != Group::Folder).then(|| {
        let mut s = sections(&shown, view.group);
        if let Some(only) = &view.only {
            s.retain(|s| &s.label == only);
        }
        s
    });
    let order: Vec<&Item> = match &grouped {
        Some(s) => s.iter().flat_map(|s| s.items.iter().copied()).collect(),
        None => shown.clone(),
    };
    let mut frame = Frame {
        view,
        thumbs,
        setup,
        all: items,
        order,
        out: Vec::new(),
        over: None,
    };
    match grouped {
        Some(list) => {
            for s in list {
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if let Some(c) = s.color {
                        let (dot, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                        ui.painter().circle_filled(
                            dot.center(),
                            6.0,
                            Color32::from_rgb(c[0], c[1], c[2]),
                        );
                    }
                    ui.label(
                        RichText::new(&s.label)
                            .font(FontId::new(20.0, theme::semibold()))
                            .color(p.text),
                    );
                    let total: u64 = s.items.iter().map(|i| i.bytes).sum();
                    let count = if s.items.len() == 1 {
                        "1 item".into()
                    } else {
                        format!("{} items", s.items.len())
                    };
                    ui.label(
                        RichText::new(format!(
                            "{count} \u{2022} {}",
                            crate::safe::size_text(total)
                        ))
                        .size(13.0)
                        .color(p.text_2),
                    );
                });
                ui.add_space(4.0);
                frame.block(ui, &s.items);
            }
        }
        None => {
            ui.add_space(6.0);
            frame.block(ui, &shown);
        }
    }

    // Dragging onto a folder.
    if !frame.view.dragging.is_empty() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        if let Some(at) = ui.ctx().pointer_interact_pos() {
            let n = frame.view.dragging.len();
            egui::Area::new(egui::Id::new("drag-note"))
                .order(egui::Order::Tooltip)
                .fixed_pos(at + vec2(14.0, 10.0))
                .interactable(false)
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.label(if n == 1 {
                            "Move 1 item".to_string()
                        } else {
                            format!("Move {n} items")
                        });
                    });
                });
        }
        if ui.input(|i| i.pointer.any_released()) {
            let moving = std::mem::take(&mut frame.view.dragging);
            if let Some(folder) = frame.over.take() {
                frame.out.push(Out::Drop(moving, folder));
            }
        }
        ui.ctx().request_repaint();
    }

    if ui.is_enabled() && !ui.ctx().wants_keyboard_input() {
        let (all, escape, delete, rename, up) = ui.input(|i| {
            (
                i.modifiers.command && i.key_pressed(egui::Key::A),
                i.key_pressed(egui::Key::Escape),
                i.key_pressed(egui::Key::Delete),
                i.key_pressed(egui::Key::F2),
                i.key_pressed(egui::Key::Backspace),
            )
        });
        if all {
            let ids: Vec<String> = frame.order.iter().map(|i| i.id.clone()).collect();
            frame.view.selected.extend(ids);
        }
        if escape {
            frame.view.clear();
        }
        let picked: Vec<String> = frame.view.selected.iter().cloned().collect();
        if delete && !picked.is_empty() && !setup.picking {
            frame.out.push(Out::Delete(picked.clone()));
        }
        if rename && picked.len() == 1 && !setup.picking {
            frame.out.push(Out::Rename(picked[0].clone()));
        }
        if up {
            frame.out.push(Out::Up);
        }
    }
    frame.out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    fn item(id: &str, folder: &str, dir: bool, game: &str, at: u64) -> Item {
        Item {
            id: id.into(),
            name: id.rsplit('/').next().unwrap().into(),
            game: game.into(),
            taken: UNIX_EPOCH + Duration::from_secs(at),
            bytes: 10,
            folder: folder.into(),
            tags: vec![],
            note: String::new(),
            owner: String::new(),
            dir,
            count: 0,
            preview: Source::None,
            can_change: true,
            badge: None,
            new: 0,
        }
    }

    fn library() -> Vec<Item> {
        vec![
            item("old.mp4", "", false, "Apex", 100),
            item("best", "", true, "", 0),
            item("best/ace.mp4", "best", false, "Valorant", 200),
            item("new.mp4", "", false, "Valorant", 300),
        ]
    }

    fn ids(list: &[&Item]) -> Vec<String> {
        list.iter().map(|i| i.id.clone()).collect()
    }

    #[test]
    fn a_folder_lists_folders_first_then_newest_clips() {
        let all = library();
        let view = View::default();
        assert_eq!(
            ids(&visible(&all, &view, "")),
            ["best", "new.mp4", "old.mp4"]
        );
        assert_eq!(ids(&visible(&all, &view, "best")), ["best/ace.mp4"]);
    }

    #[test]
    fn a_folder_is_sorted_either_way_with_folders_still_first() {
        let mut all = library();
        all[0].bytes = 99;
        let mut view = View::default();
        let mut order = |sort, back| {
            (view.sort, view.back) = (sort, back);
            ids(&visible(&all, &view, ""))
        };
        assert_eq!(order(Sort::Newest, true), ["best", "old.mp4", "new.mp4"]);
        assert_eq!(order(Sort::Name, false), ["best", "new.mp4", "old.mp4"]);
        assert_eq!(order(Sort::Biggest, false), ["best", "old.mp4", "new.mp4"]);
        assert_eq!(order(Sort::Game, false), ["best", "old.mp4", "new.mp4"]);
    }

    #[test]
    fn a_bookmark_gathers_its_clips_from_the_folders_below() {
        let mut all = library();
        let funny = Tag {
            name: "Funny".into(),
            color: [1, 2, 3],
        };
        all[0].tags.push(funny.clone());
        all[2].tags.push(funny.clone());
        assert_eq!(tags_below(&all, ""), [(funny.clone(), 2)]);
        assert_eq!(tags_below(&all, "best"), [(funny, 1)]);
        let view = View {
            only: Some("Funny".into()),
            ..View::default()
        };
        assert_eq!(ids(&visible(&all, &view, "")), ["best/ace.mp4", "old.mp4"]);
    }

    #[test]
    fn searching_looks_in_folders_below_and_grouping_shows_every_clip() {
        let all = library();
        let mut view = View {
            search: "ace".into(),
            ..View::default()
        };
        assert_eq!(ids(&visible(&all, &view, "")), ["best/ace.mp4"]);
        view.search.clear();
        view.group = Group::Game;
        let shown = visible(&all, &view, "");
        let groups = sections(&shown, view.group);
        assert_eq!(
            groups
                .iter()
                .map(|s| (s.label.as_str(), s.items.len()))
                .collect::<Vec<_>>(),
            [("Valorant", 2), ("Apex", 1)]
        );
    }

    #[test]
    fn ctrl_click_toggles_and_shift_click_takes_the_range() {
        let all = library();
        let mut view = View::default();
        let order = visible(&all, &view, "");
        select(&mut view, &order, "best", false);
        select(&mut view, &order, "old.mp4", true);
        assert_eq!(view.selected.len(), 3);
        select(&mut view, &order, "new.mp4", false);
        assert_eq!(
            view.selected.iter().collect::<Vec<_>>(),
            ["best", "old.mp4"]
        );
    }
}
