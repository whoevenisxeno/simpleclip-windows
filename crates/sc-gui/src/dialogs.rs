use std::path::{Path, PathBuf};

pub fn pick_folder(start: &Path) -> Option<PathBuf> {
    let mut dialog = rfd::FileDialog::new().set_title("Choose a folder");
    if start.is_dir() {
        dialog = dialog.set_directory(start);
    }
    dialog.pick_folder()
}

pub fn pick_program() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_title("Choose the game's program")
        .add_filter("Programs", &["exe"])
        .pick_file()
}
