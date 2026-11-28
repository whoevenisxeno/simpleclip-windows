//! SimpleClip's look, following whatever theme and accent the app is set to.

pub mod theme;
pub mod themes;
pub mod widgets;

use std::path::PathBuf;

/// The theme and accent from SimpleClip's settings. Read only.
pub fn app_choice() -> (String, Option<String>) {
    if let Ok(theme) = std::env::var("SC_SHARE_THEME") {
        return (theme, None);
    }
    let text = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .and_then(|d| {
            std::fs::read_to_string(d.join("SimpleClip").join("config").join("config.toml")).ok()
        })
        .unwrap_or_default();
    parse(&text)
}

fn parse(config: &str) -> (String, Option<String>) {
    let (mut theme, mut accent, mut general) = ("system".to_string(), None, false);
    for line in config.lines().map(str::trim) {
        if line.starts_with('[') {
            general = line == "[general]";
            continue;
        }
        let Some((key, value)) = line.split_once('=').filter(|_| general) else {
            continue;
        };
        let value = value
            .trim()
            .strip_prefix(['"', '\''])
            .and_then(|v| v.split(['"', '\'']).next());
        match (key.trim(), value) {
            ("theme", Some(v)) => theme = v.to_string(),
            ("accent", Some(v)) => accent = Some(v.to_string()),
            _ => {}
        }
    }
    (theme, accent)
}

pub fn apply(ctx: &egui::Context, choice: &(String, Option<String>)) {
    themes::set_theme(ctx, &choice.0, choice.1.as_deref());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_theme_comes_from_the_general_section_only() {
        let config = "[save]\ntheme = \"wrong\"\n[general]\ntheme = \"ember\"\naccent = \"#8b5cf6\" # mine\n[events]\ntheme = \"no\"\n";
        assert_eq!(parse(config), ("ember".into(), Some("#8b5cf6".into())));
        assert_eq!(parse(""), ("system".into(), None));
    }
}
