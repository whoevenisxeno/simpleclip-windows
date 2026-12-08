#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
mod addon;
mod app;
mod config_io;
mod daemon;
mod dialogs;
mod dupes;
#[cfg(windows)]
mod hostapi;
mod lengths;
mod library;
#[cfg(windows)]
#[cfg(windows)]
mod page;
#[cfg(windows)]
mod place;
#[cfg(windows)]
mod player;
mod presets;
#[cfg(windows)]
mod report;
mod screens;
mod screenshot;
#[cfg(windows)]
mod sound;
mod star;
mod stats;
#[cfg(windows)]
mod taskbar;
#[cfg(test)]
mod testkit;
mod theme;
mod themes;
mod thumbs;
#[cfg(windows)]
mod update;
mod widgets;

use app::ScApp;
use sc_core::logo;
use sc_core::look::look;

/// The window's title.
pub const TITLE: &str = "SimpleClip";

/// The icon of the running window, in the accent of the chosen theme.
pub fn window_colors(g: &sc_core::config::GeneralSettings) -> logo::Colors {
    logo::system(look(&g.theme, g.accent.as_deref(), true).accent)
}

pub const ICON_SIZE: u32 = 64;

pub fn window_icon(colors: logo::Colors) -> egui::IconData {
    egui::IconData {
        rgba: logo::render(ICON_SIZE, &colors),
        width: ICON_SIZE,
        height: ICON_SIZE,
    }
}

#[cfg(windows)]
fn claim_single_instance() -> (bool, Option<std::fs::File>) {
    use std::os::windows::fs::OpenOptionsExt;
    let Some(dirs) = sc_core::paths::dirs() else {
        return (true, None);
    };
    let dir = dirs.data_local_dir().to_path_buf();
    let _ = std::fs::create_dir_all(&dir);
    match std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(dir.join("gui.lock"))
    {
        Ok(f) => (true, Some(f)),
        Err(e) if e.raw_os_error() == Some(32) => (false, None),
        Err(_) => (true, None),
    }
}

fn main() -> eframe::Result<()> {
    #[cfg(windows)]
    let _instance = if std::env::var_os("SC_GUI_SHOTS").is_some() {
        None
    } else {
        let (first, lock) = claim_single_instance();
        if !first {
            return Ok(());
        }
        lock
    };
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1080.0, 720.0])
        .with_min_inner_size([820.0, 560.0])
        .with_title(TITLE);
    let general = sc_core::config::Config::default_path()
        .and_then(|p| sc_core::config::Config::load(&p))
        .map(|c| c.general)
        .unwrap_or_default();
    viewport = viewport.with_icon(window_icon(window_colors(&general)));
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(TITLE, options, Box::new(|cc| Ok(Box::new(ScApp::new(cc)))))
}
