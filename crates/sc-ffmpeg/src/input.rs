//! The one way a video or picture is opened.
//!
//! Left to itself FFmpeg decides what a file is from what is in it, whatever it
//! is called, and understands hundreds of formats. Some of them are scripts
//! that open other files. Clips come from other people too, so only the kinds
//! SimpleClip makes and shares are allowed, and only from this PC.

use ffmpeg_next as ff;
use std::path::Path;

/// MP4 and MOV, MKV and WebM, and still pictures.
pub(crate) const FORMATS: &str = "mov,mp4,matroska,webm,image2,png_pipe,jpeg_pipe";

/// The options every open uses.
pub(crate) fn rules(path: &Path) -> [(&'static str, &'static str); 3] {
    // The one address allowed is a relay on this PC, which is how a vault clip
    // is watched without downloading it.
    let relay = path
        .to_str()
        .is_some_and(|p| p.starts_with("http://127.0.0.1:"));
    [
        ("format_whitelist", FORMATS),
        (
            "protocol_whitelist",
            if relay { "http,tcp" } else { "file" },
        ),
        // A picture called "a%d.png" is that file, not a numbered series.
        ("pattern_type", "none"),
    ]
}

pub(crate) fn open_input(path: &Path) -> Result<ff::format::context::Input, ff::Error> {
    let mut options = ff::Dictionary::new();
    for (key, value) in rules(path) {
        options.set(key, value);
    }
    ff::format::input_with_dictionary(path, options)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample::make_clip;

    #[test]
    fn real_clips_open_and_files_only_dressed_as_clips_do_not() {
        crate::init().unwrap();
        let dir = std::env::temp_dir().join(format!("sc-input-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let real = dir.join("real.mp4");
        if !make_clip(&real, 2, 640, 360, true) {
            eprintln!("no video encoder here, skipped");
            return;
        }
        open_input(&real).expect("an ordinary clip");
        crate::media_info(&real).expect("its details");
        crate::thumbnail(&real, 160).expect("its picture");
        std::fs::copy(&real, dir.join("private.ts")).unwrap();
        // A script that opens the file beside it, and a playlist that fetches
        // from the network. Both are only named like clips.
        let fakes = [
            "ffconcat version 1.0\nfile 'real.mp4'\n",
            "#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXTINF:2,\nprivate.ts\n#EXT-X-ENDLIST\n",
            "#EXTM3U\n#EXTINF:2,\nhttp://127.0.0.1:9/x.ts\n#EXT-X-ENDLIST\n",
        ];
        for (i, text) in fakes.iter().enumerate() {
            for ext in ["mp4", "mkv", "png"] {
                let fake = dir.join(format!("fake{i}.{ext}"));
                std::fs::write(&fake, text).unwrap();
                assert!(
                    crate::thumbnail(&fake, 160).is_err(),
                    "fake {i} as .{ext} was shown"
                );
                // As a .png it is taken for one picture that won't decode.
                // Nothing in it is followed.
                if let Ok(info) = crate::media_info(&fake) {
                    assert!(ext == "png" && info.width == 0, "fake {i} as .{ext}")
                }
                let out = dir.join("out.mp4");
                assert!(
                    crate::trim_copy(&fake, &out, 0.0, 1.0).is_err(),
                    "fake {i} as .{ext} was trimmed"
                );
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn only_a_relay_on_this_pc_may_be_an_address() {
        let protocols = |p: &str| rules(Path::new(p))[1].1;
        assert_eq!(protocols("http://127.0.0.1:5000/s/clip.mp4"), "http,tcp");
        for other in [
            r"C:\Videos\a.mp4",
            "http://example.com/a.mp4",
            "http://192.168.1.2/a.mp4",
            "https://127.0.0.1:1/a.mp4",
        ] {
            assert_eq!(protocols(other), "file", "{other}");
        }
    }
}
