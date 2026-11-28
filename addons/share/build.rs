//! FFmpeg's libraries are SimpleClip's, found on the PATH it gives us. They
//! are loaded only when something is played, so the add-on can still start,
//! and remove itself, without them.

fn main() {
    println!("cargo:rerun-if-env-changed=FFMPEG_DIR");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    let Some(root) = std::env::var_os("FFMPEG_DIR") else {
        return;
    };
    let Ok(files) = std::fs::read_dir(std::path::Path::new(&root).join("bin")) else {
        return;
    };
    println!("cargo:rustc-link-arg-bins=delayimp.lib");
    // The ones sc-ffmpeg uses. Their names carry FFmpeg's version numbers.
    let used = [
        "avcodec-",
        "avformat-",
        "avutil-",
        "swresample-",
        "swscale-",
    ];
    let names: Vec<String> = files
        .flatten()
        .filter_map(|f| f.file_name().into_string().ok())
        .filter(|n| n.ends_with(".dll") && used.iter().any(|p| n.starts_with(p)))
        .collect();
    for name in &names {
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:{name}");
    }
    println!("cargo:rustc-env=SC_FFMPEG_DLLS={}", names.join(";"));
}
