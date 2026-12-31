use egui::{Color32, FontFamily, FontId, Rounding, Stroke, TextStyle};

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub bg: Color32,
    pub sidebar: Color32,
    pub card: Color32,
    pub card_hi: Color32,
    pub line: Color32,
    pub text: Color32,
    pub text_2: Color32,
    pub text_3: Color32,
    pub accent: Color32,
    pub green: Color32,
    pub red: Color32,
    pub orange: Color32,
}

pub mod radius {
    pub const SMALL: f32 = 6.0;
    pub const CONTROL: f32 = 8.0;
    pub const TILE: f32 = 12.0;
    pub const CARD: f32 = 14.0;
    pub const SHEET: f32 = 18.0;
}

pub const DARK: Palette = Palette {
    dark: true,
    bg: Color32::from_rgb(0x08, 0x08, 0x0a),
    sidebar: Color32::from_rgb(0x00, 0x00, 0x00),
    card: Color32::from_rgb(0x10, 0x10, 0x13),
    card_hi: Color32::from_rgb(0x18, 0x18, 0x1c),
    line: Color32::from_rgb(0x23, 0x23, 0x28),
    text: Color32::from_rgb(0xff, 0xff, 0xff),
    text_2: Color32::from_rgb(0xa6, 0xa6, 0xae),
    text_3: Color32::from_rgb(0x85, 0x85, 0x8f),
    accent: Color32::from_rgb(0x1f, 0x6b, 0xff),
    green: Color32::from_rgb(0x5e, 0xe6, 0xa8),
    red: Color32::from_rgb(0xff, 0x4d, 0x55),
    orange: Color32::from_rgb(0xff, 0xb0, 0x20),
};

pub const LIGHT: Palette = Palette {
    dark: false,
    bg: Color32::from_rgb(0xf5, 0xf5, 0xf7),
    sidebar: Color32::from_rgb(0xe9, 0xe9, 0xed),
    card: Color32::from_rgb(0xff, 0xff, 0xff),
    card_hi: Color32::from_rgb(0xf0, 0xf0, 0xf3),
    line: Color32::from_rgb(0xdc, 0xdc, 0xe1),
    text: Color32::from_rgb(0x16, 0x16, 0x1a),
    text_2: Color32::from_rgb(0x55, 0x55, 0x5d),
    text_3: Color32::from_rgb(0x66, 0x66, 0x6e),
    accent: Color32::from_rgb(0x1f, 0x6b, 0xff),
    green: Color32::from_rgb(0x14, 0x91, 0x5f),
    red: Color32::from_rgb(0xd9, 0x2d, 0x36),
    orange: Color32::from_rgb(0xb8, 0x6e, 0x00),
};

pub fn pal(ctx: &egui::Context) -> Palette {
    if let Some(p) = crate::themes::fixed_palette(ctx) {
        return p;
    }
    let mut p = if ctx.style().visuals.dark_mode {
        DARK
    } else {
        LIGHT
    };
    if let Some(a) = crate::themes::system_accent(ctx) {
        p.accent = a;
    }
    p
}

pub fn pal_ui(ui: &egui::Ui) -> Palette {
    pal(ui.ctx())
}

pub fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}

pub fn icons() -> FontFamily {
    FontFamily::Name("icons".into())
}

pub mod icon {
    pub const HOME: &str = "\u{E80F}";
    pub const CLIPS: &str = "\u{E714}";
    pub const SETTINGS: &str = "\u{E713}";
    pub const PLAY: &str = "\u{E768}";
    pub const PAUSE: &str = "\u{E769}";
    pub const CAMERA: &str = "\u{E722}";
    pub const DELETE: &str = "\u{E74D}";
    pub const FOLDER: &str = "\u{E8B7}";
    pub const CUT: &str = "\u{E8C6}";
    pub const SAVE: &str = "\u{E74E}";
    pub const SEARCH: &str = "\u{E721}";
    pub const REFRESH: &str = "\u{E72C}";
    pub const BACK: &str = "\u{E72B}";
    pub const TAG: &str = "\u{E8EC}";
    pub const ADD: &str = "\u{E710}";
    pub const MORE: &str = "\u{E712}";
    pub const COPY: &str = "\u{E8C8}";
    pub const SHARE: &str = "\u{E72D}";
    pub const SHUFFLE: &str = "\u{E8B1}";
    pub const TEXT: &str = "\u{E8D2}";
}

pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let dir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    let load = |file: &str| std::fs::read(format!("{dir}\\Fonts\\{file}")).ok();

    // Geist leads; Segoe UI fills in whatever it has no glyph for.
    let regular: &[u8] = include_bytes!("../../../assets/fonts/Geist-400.ttf");
    let strong: &[u8] = include_bytes!("../../../assets/fonts/Geist-600.ttf");
    for (name, bytes) in [("geist", regular), ("geist-semibold", strong)] {
        fonts
            .font_data
            .insert(name.into(), egui::FontData::from_static(bytes));
    }
    let proportional = fonts.families.entry(FontFamily::Proportional).or_default();
    proportional.insert(0, "geist".into());
    if let Some(bytes) = load("segoeui.ttf") {
        fonts
            .font_data
            .insert("ui".into(), egui::FontData::from_owned(bytes));
        proportional.insert(1, "ui".into());
    }
    let mut family = vec!["geist-semibold".to_string()];
    if let Some(bytes) = load("seguisb.ttf") {
        fonts
            .font_data
            .insert("ui-semibold".into(), egui::FontData::from_owned(bytes));
        family.push("ui-semibold".into());
    }
    family.extend(fonts.families[&FontFamily::Proportional].clone());
    fonts.families.insert(semibold(), family);
    let icon_bytes = load("SegoeIcons.ttf").or_else(|| load("segmdl2.ttf"));
    let has_icons = icon_bytes.is_some();
    if let Some(bytes) = icon_bytes {
        fonts
            .font_data
            .insert("icons".into(), egui::FontData::from_owned(bytes));
        fonts.families.insert(icons(), vec!["icons".into()]);
    } else {
        fonts.families.insert(icons(), vec![]);
    }
    ctx.set_fonts(fonts);
    ctx.data_mut(|d| d.insert_persisted(egui::Id::new("has_icons"), has_icons));
}

pub fn has_icons(ctx: &egui::Context) -> bool {
    ctx.data_mut(|d| d.get_persisted::<bool>(egui::Id::new("has_icons")))
        .unwrap_or(false)
}

pub fn apply(ctx: &egui::Context) {
    install_fonts(ctx);
    ctx.style_mut_of(egui::Theme::Dark, |s| style(s, DARK));
    ctx.style_mut_of(egui::Theme::Light, |s| style(s, LIGHT));
}

pub(crate) fn style(s: &mut egui::Style, p: Palette) {
    s.text_styles = [
        (TextStyle::Heading, FontId::new(26.0, semibold())),
        (TextStyle::Body, FontId::new(13.5, FontFamily::Proportional)),
        (
            TextStyle::Button,
            FontId::new(14.0, FontFamily::Proportional),
        ),
        (
            TextStyle::Small,
            FontId::new(12.0, FontFamily::Proportional),
        ),
        (
            TextStyle::Monospace,
            FontId::new(13.0, FontFamily::Monospace),
        ),
    ]
    .into();

    s.animation_time = motion(s.animation_time);
    s.spacing.item_spacing = egui::vec2(10.0, 10.0);
    s.spacing.button_padding = egui::vec2(14.0, 7.0);
    s.spacing.interact_size.y = 30.0;
    s.spacing.slider_width = 180.0;
    s.spacing.scroll.bar_width = 8.0;
    s.spacing.scroll.floating = true;

    let v = &mut s.visuals;
    v.dark_mode = p.dark;
    v.override_text_color = Some(p.text);
    v.panel_fill = p.bg;
    v.window_fill = p.card;
    v.extreme_bg_color = p.card_hi;
    v.faint_bg_color = p.card;
    v.window_stroke = Stroke::new(1.0_f32, p.line);
    v.window_rounding = Rounding::same(radius::CARD);
    v.menu_rounding = Rounding::same(12.0);
    v.window_shadow = float_shadow(&p);
    v.popup_shadow = float_shadow(&p);
    v.selection.bg_fill = p.accent.linear_multiply(0.35);
    v.selection.stroke = Stroke::new(1.0_f32, p.accent);
    v.hyperlink_color = p.accent;

    let r = Rounding::same(8.0);
    for (w, fill) in [
        (&mut v.widgets.inactive, p.card_hi),
        (&mut v.widgets.hovered, p.card_hi),
        (&mut v.widgets.active, p.card_hi),
    ] {
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.rounding = r;
        w.bg_stroke = Stroke::NONE;
        w.fg_stroke = Stroke::new(1.0_f32, p.text);
    }
    v.widgets.hovered.weak_bg_fill = mix(p.card_hi, p.text, 0.06);
    v.widgets.hovered.bg_fill = v.widgets.hovered.weak_bg_fill;
    v.widgets.active.weak_bg_fill = mix(p.card_hi, p.text, 0.12);
    v.widgets.active.bg_fill = v.widgets.active.weak_bg_fill;
    v.widgets.noninteractive.bg_fill = p.card;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.line);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text_2);
    v.widgets.noninteractive.rounding = r;
    v.widgets.open.rounding = r;
}

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

pub fn float_shadow(p: &Palette) -> egui::Shadow {
    egui::Shadow {
        offset: egui::vec2(0.0, 8.0),
        blur: 30.0,
        spread: 0.0,
        color: Color32::from_black_alpha(if p.dark { 96 } else { 32 }),
    }
}

pub fn card_shadow(p: &Palette) -> egui::Shadow {
    if p.dark {
        egui::Shadow::NONE
    } else {
        egui::Shadow {
            offset: egui::vec2(0.0, 1.0),
            blur: 3.0,
            spread: 0.0,
            color: Color32::from_black_alpha(15),
        }
    }
}

/// `color`, moved towards `text` until small words in it read on all of `on`.
pub fn readable(color: Color32, text: Color32, on: &[Color32]) -> Color32 {
    let rgb = |c: Color32| [c.r(), c.g(), c.b()];
    (0..=20)
        .map(|n| mix(color, text, n as f32 * 0.05))
        .find(|c| {
            on.iter()
                .all(|bg| sc_core::logo::contrast(rgb(*c), rgb(*bg)) >= 4.5)
        })
        .unwrap_or(text)
}

/// The ring around whatever the keyboard is on. The pale blue is too faint on
/// light themes.
pub fn focus(p: &Palette) -> Color32 {
    if p.dark {
        Color32::from_rgb(0x6e, 0x9f, 0xff)
    } else {
        Color32::from_rgb(0x1f, 0x6b, 0xff)
    }
}

/// Whether Windows was told to leave animations out, as it was at startup.
#[cfg(not(test))]
pub fn reduced_motion() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION,
    };
    static REDUCED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *REDUCED.get_or_init(|| {
        let mut on = windows::core::BOOL(1);
        let read = unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some(std::ptr::from_mut(&mut on).cast()),
                Default::default(),
            )
        };
        read.is_ok() && !on.as_bool()
    })
}

#[cfg(test)]
thread_local!(pub static REDUCED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

#[cfg(test)]
pub fn reduced_motion() -> bool {
    REDUCED.get()
}

/// How long an animation of `secs` takes: none at all with reduced motion.
pub fn motion(secs: f32) -> f32 {
    if reduced_motion() {
        0.0
    } else {
        secs
    }
}

/// White where it reaches 4.5:1 on the accent, black otherwise.
pub fn on_accent(p: &Palette) -> Color32 {
    let a = [p.accent.r(), p.accent.g(), p.accent.b()];
    if sc_core::logo::contrast(a, [255, 255, 255]) >= 4.5 {
        Color32::WHITE
    } else {
        Color32::BLACK
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_on_accent_is_dark_for_light_accents_and_white_for_dark_ones() {
        let mut p = DARK;
        p.accent = Color32::from_rgb(0xff, 0xd6, 0x0a);
        assert_eq!(on_accent(&p), Color32::BLACK);
        p.accent = Color32::from_rgb(0x1f, 0x6b, 0xff);
        assert_eq!(on_accent(&p), Color32::WHITE);
        p.accent = Color32::from_rgb(0x4c, 0x1d, 0x95);
        assert_eq!(on_accent(&p), Color32::WHITE);
    }

    #[test]
    fn every_offered_accent_reads_with_the_text_chosen_for_it() {
        for (hex, _) in crate::themes::ACCENTS {
            let mut p = DARK;
            p.accent = crate::themes::parse_hex(hex).unwrap();
            let text = on_accent(&p);
            assert!(text == Color32::WHITE || text == Color32::BLACK);
        }
    }
}
