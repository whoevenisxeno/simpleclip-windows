//! Discord's own list of games, to find the picture for the game being clipped.

use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

/// `assets/games.tsv`: program, game id, picture and name, tab separated.
const LIST: &str = include_str!("../../../assets/games.tsv");

struct Entry {
    /// The folders in front of the program that Discord asks for, or nothing.
    folders: &'static str,
    id: &'static str,
    picture: &'static str,
    name: &'static str,
}

fn by_program() -> &'static HashMap<&'static str, Vec<Entry>> {
    static MAP: OnceLock<HashMap<&'static str, Vec<Entry>>> = OnceLock::new();
    MAP.get_or_init(|| {
        let mut map: HashMap<&str, Vec<Entry>> = HashMap::new();
        for line in LIST.lines() {
            let mut cols = line.split('\t');
            let (Some(path), Some(id), Some(picture), Some(name)) =
                (cols.next(), cols.next(), cols.next(), cols.next())
            else {
                continue;
            };
            let (folders, program) = match path.rfind('/') {
                Some(at) => (&path[..at + 1], &path[at + 1..]),
                None => ("", path),
            };
            map.entry(program).or_default().push(Entry {
                folders,
                id,
                picture,
                name,
            });
        }
        map
    })
}

pub struct Game {
    pub name: String,
    /// Where Discord serves the game's picture.
    pub picture: String,
}

/// The game a program is, if Discord knows it. A name shared by many games
/// (`game.exe`) only counts when the folders it sits in say which one.
pub fn find(exe: &Path) -> Option<Game> {
    let program = exe.file_name()?.to_str()?.to_lowercase();
    let full = exe.to_str()?.to_lowercase().replace('\\', "/");
    let entries = by_program().get(program.as_str())?;
    let by_folders = entries
        .iter()
        .filter(|e| !e.folders.is_empty() && full.ends_with(&format!("/{}{program}", e.folders)))
        .max_by_key(|e| e.folders.len());
    let chosen = by_folders.or_else(|| {
        let mut plain = entries.iter().filter(|e| e.folders.is_empty());
        let first = plain.next()?;
        plain.all(|e| e.id == first.id).then_some(first)
    })?;
    Some(Game {
        name: chosen.name.to_string(),
        picture: format!(
            "https://cdn.discordapp.com/app-icons/{}/{}.png",
            chosen.id, chosen.picture
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn exe(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn a_known_game_is_found_by_its_folders_and_program() {
        let g = find(&exe(
            r"C:\Program Files (x86)\Steam\steamapps\common\Counter-Strike Global Offensive\game\bin\win64\cs2.exe",
        ))
        .unwrap();
        assert_eq!(g.name, "Counter-Strike 2");
        assert!(g
            .picture
            .starts_with("https://cdn.discordapp.com/app-icons/"));
        assert!(g.picture.ends_with(".png"));
    }

    #[test]
    fn the_wrong_folders_do_not_match() {
        assert!(find(&exe(r"C:\Tools\cs2.exe")).is_none());
    }

    #[test]
    fn a_program_name_many_games_share_is_not_guessed() {
        assert!(find(&exe(r"C:\Games\Some Game\game.exe")).is_none());
    }

    #[test]
    fn programs_discord_does_not_know_are_not_found() {
        assert!(find(&exe(r"C:\Windows\notepad.exe")).is_none());
        assert!(find(&exe("")).is_none());
    }

    #[test]
    fn the_list_has_what_the_code_expects() {
        for line in LIST.lines() {
            assert_eq!(line.split('\t').count(), 4, "{line}");
        }
        assert!(by_program().len() > 5_000);
    }
}
