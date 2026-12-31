//! Proper names for games whose program is called something else.

/// By program, without `.exe`.
const KNOWN: &[(&str, &str)] = &[
    ("valorant-win64-shipping", "VALORANT"),
    ("league of legends", "League of Legends"),
    ("fortniteclient-win64-shipping", "Fortnite"),
    ("minecraft.windows", "Minecraft"),
    ("robloxplayerbeta", "Roblox"),
    ("cs2", "Counter-Strike 2"),
    ("csgo", "Counter-Strike"),
    ("dota2", "Dota 2"),
    ("overwatch", "Overwatch 2"),
    ("r5apex", "Apex Legends"),
    ("r5apex_dx12", "Apex Legends"),
    ("rainbowsix", "Rainbow Six Siege"),
    ("rainbowsix_vulkan", "Rainbow Six Siege"),
    ("rainbowsix_be", "Rainbow Six Siege"),
    ("gta5", "Grand Theft Auto V"),
    ("rdr2", "Red Dead Redemption 2"),
    ("rocketleague", "Rocket League"),
    ("eldenring", "Elden Ring"),
    ("cyberpunk2077", "Cyberpunk 2077"),
    ("witcher3", "The Witcher 3"),
    ("wow", "World of Warcraft"),
    ("destiny2", "Destiny 2"),
    ("tslgame", "PUBG"),
    ("cod", "Call of Duty"),
    ("modernwarfare", "Call of Duty"),
    ("hogwartslegacy", "Hogwarts Legacy"),
    ("starfield", "Starfield"),
    ("terraria", "Terraria"),
    ("stardew valley", "Stardew Valley"),
    ("factorio", "Factorio"),
    ("among us", "Among Us"),
    ("helldivers2", "Helldivers 2"),
    ("palworld-win64-shipping", "Palworld"),
    ("bg3", "Baldur's Gate 3"),
    ("bg3_dx11", "Baldur's Gate 3"),
    ("deadlock", "Deadlock"),
    ("marvel-win64-shipping", "Marvel Rivals"),
    ("gta5_enhanced", "Grand Theft Auto V"),
    ("valorant", "VALORANT"),
    ("repo", "R.E.P.O."),
    ("beamng.drive.x64", "BeamNG.drive"),
    ("rustclient", "Rust"),
    ("escapefromtarkov", "Escape from Tarkov"),
    ("genshinimpact", "Genshin Impact"),
    ("sotgame", "Sea of Thieves"),
    ("forzahorizon5", "Forza Horizon 5"),
    ("deadbydaylight-win64-shipping", "Dead by Daylight"),
    ("geometrydash", "Geometry Dash"),
    ("left4dead2", "Left 4 Dead 2"),
];

const BUILDS: &[&str] = &[
    "-win64-shipping",
    "-win64",
    "_x64",
    "_dx12",
    "_dx11",
    "_vulkan",
    "-shipping",
];

/// The name of a well-known game. `program` may come from a file name, where
/// spaces and dots have become dashes.
pub fn known(program: &str) -> Option<&'static str> {
    let letters = |s: &str| -> Vec<char> {
        s.chars()
            .map(|c| if matches!(c, ' ' | '.' | '_') { '-' } else { c })
            .collect()
    };
    let wanted = letters(&program.to_ascii_lowercase());
    KNOWN
        .iter()
        .find(|(p, _)| letters(p) == wanted)
        .map(|(_, name)| *name)
}

/// A program's name without what only says how it was built.
pub fn without_build(program: &str) -> &str {
    BUILDS
        .iter()
        .fold(program, |s, end| s.strip_suffix(end).unwrap_or(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_game_is_known_by_its_program_and_by_a_clip_name() {
        for (program, name) in [
            ("RocketLeague", "Rocket League"),
            ("rainbowsix_vulkan", "Rainbow Six Siege"),
            ("league of legends", "League of Legends"),
            ("league-of-legends", "League of Legends"),
            ("minecraft-windows", "Minecraft"),
            ("Valorant win64 shipping", "VALORANT"),
        ] {
            assert_eq!(known(program), Some(name));
        }
        assert_eq!(known("notepad"), None);
        assert_eq!(known(""), None);
    }

    #[test]
    fn build_names_are_left_out() {
        assert_eq!(without_build("readyornot-win64-shipping"), "readyornot");
        assert_eq!(without_build("my_cool-game_x64"), "my_cool-game");
        assert_eq!(without_build("apex"), "apex");
    }
}
