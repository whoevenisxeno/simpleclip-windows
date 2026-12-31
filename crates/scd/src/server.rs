use crate::state::Daemon;
use anyhow::Result;
use interprocess::local_socket::traits::ListenerExt;
use interprocess::local_socket::{
    prelude::*, GenericNamespaced, Listener, ListenerOptions, Stream,
};
use sc_core::ipc::{self, Envelope, Request, Response, IPC_VERSION};
use sc_core::Error;
use std::io::BufReader;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

static LISTENING: AtomicBool = AtomicBool::new(false);

pub fn listening() -> bool {
    LISTENING.load(Ordering::Acquire)
}

fn listen(name: &str) -> Result<Listener> {
    let ns = name.to_ns_name::<GenericNamespaced>()?;
    Ok(ListenerOptions::new().name(ns).create_sync()?)
}

fn listen_first(usual: String, own: Option<String>) -> Result<(Listener, String)> {
    match (listen(&usual), own) {
        (Err(e), Some(own)) => {
            tracing::warn!(error = %e, "the usual pipe is taken; using one for this user");
            Ok((listen(&own)?, own))
        }
        (usual_one, _) => Ok((usual_one?, usual)),
    }
}

pub fn serve(daemon: Daemon) -> Result<()> {
    let (listener, name) = match std::env::var("SC_SOCKET") {
        Ok(name) => listen_first(name, None)?,
        Err(_) => listen_first(
            ipc::DEFAULT_SOCKET_NAME.to_string(),
            Some(ipc::own_socket_name()),
        )?,
    };
    if name != ipc::DEFAULT_SOCKET_NAME {
        // Add-ons started from here take the name from it.
        std::env::set_var("SC_SOCKET", &name);
    }
    LISTENING.store(true, Ordering::Release);
    tracing::info!(socket = %name, "IPC listening");

    for conn in listener.incoming() {
        match conn {
            Ok(stream) => {
                let daemon = daemon.clone();
                std::thread::spawn(move || {
                    if let Err(e) = handle(stream, daemon) {
                        tracing::warn!(error = %e, "connection handler ended");
                    }
                });
            }
            Err(e) => tracing::warn!(error = %e, "accept failed"),
        }
    }
    Ok(())
}

fn handle(stream: Stream, daemon: Daemon) -> Result<()> {
    let mut reader = BufReader::new(&stream);
    let mut writer = &stream;
    loop {
        let env: Envelope<Request> = match ipc::read_message(&mut reader, IPC_VERSION) {
            Ok(Some(e)) => e,
            Ok(None) => return Ok(()),
            Err(e @ (Error::Serde(_) | Error::IpcVersion { .. })) => {
                // Such as a newer `sc` asking an older service.
                let message = "SimpleClip doesn't understand that. Restart it and try again";
                let answer = Response::Error {
                    message: message.into(),
                };
                ipc::write_message(&mut writer, &Envelope::new(0, answer))?;
                return Err(e.into());
            }
            Err(e) => return Err(e.into()),
        };
        let resp = dispatch(env.payload, &daemon);
        ipc::write_message(&mut writer, &Envelope::new(env.id, resp))?;
    }
}

fn dispatch(req: Request, daemon: &Daemon) -> Response {
    match req {
        Request::Ping => Response::Pong,
        Request::Status => Response::Status(daemon.status_report()),
        Request::Save { last_secs } => match daemon.save_clip(last_secs) {
            Ok((path, duration_secs)) => Response::Saved {
                path,
                duration_secs,
            },
            Err(message) => Response::Error { message },
        },
        Request::Screenshot => match daemon.screenshot() {
            Ok(path) => Response::Saved {
                path,
                duration_secs: 0.0,
            },
            Err(message) => Response::Error { message },
        },
        Request::GrabRegion { x0, y0, x1, y1 } => match daemon.grab_region([x0, y0, x1, y1]) {
            Ok((width, height, gray, tint)) => Response::Region {
                width,
                height,
                gray: sc_core::b64::encode(&gray),
                tint: Some(sc_core::b64::encode(&tint)),
            },
            Err(message) => Response::Error { message },
        },
        Request::Record | Request::Stop => Response::Error {
            message: "SimpleClip records all the time. Use save to keep the last moments, \
                      or pause and resume"
                .into(),
        },
        Request::Popup { title, line } => {
            crate::popup::configure(&daemon.config.read().unwrap().general);
            crate::popup::show(crate::popup::Popup::simple(
                crate::popup::Kind::Info,
                &title,
                &line,
            ));
            Response::Ok
        }
        Request::TestNotification => {
            crate::notify::test(&daemon.config.read().unwrap());
            Response::Ok
        }
        Request::Shutdown => {
            tracing::info!("shutdown requested over IPC");
            let daemon = daemon.clone();
            std::thread::spawn(move || {
                // Time for the answer to arrive.
                std::thread::sleep(Duration::from_millis(200));
                crate::win::quit();
                // An open tray menu keeps the main thread from noticing.
                std::thread::sleep(Duration::from_secs(3));
                daemon.finish_saves();
                std::process::exit(0);
            });
            Response::Ok
        }
        Request::Thumbnail { path, width } => match crate::thumbs::cached_thumbnail(&path, width) {
            Ok(path) => Response::Thumbnail { path },
            Err(message) => Response::Error { message },
        },
        Request::Probe { path } => match media_duration(&path) {
            Ok(duration_secs) => Response::Probed { duration_secs },
            Err(message) => Response::Error { message },
        },
        Request::Frame { path, secs, width } => {
            match crate::thumbs::cached_frame(&path, secs, width) {
                Ok(path) => Response::Thumbnail { path },
                Err(message) => Response::Error { message },
            }
        }
        Request::Trim {
            path,
            start_secs,
            end_secs,
            dest,
        } => match trim(
            &path,
            start_secs,
            end_secs,
            dest,
            daemon.config.read().unwrap().save.trim_directory.clone(),
        ) {
            Ok((path, duration_secs)) => Response::Saved {
                path,
                duration_secs,
            },
            Err(message) => Response::Error { message },
        },
        Request::Compress {
            path,
            target_mb,
            max_height,
            max_fps,
            mute,
        } => match compress(
            &path,
            &sc_core::compress::CompressOptions {
                target_mb,
                max_height,
                max_fps,
                mute,
            },
        ) {
            Ok((path, duration_secs)) => Response::Saved {
                path,
                duration_secs,
            },
            Err(message) => Response::Error { message },
        },
        Request::Pause => {
            daemon.set_paused(true);
            Response::Ok
        }
        Request::Resume => {
            daemon.set_paused(false);
            Response::Ok
        }
        Request::ListMonitors => match sc_capture::list_monitors() {
            Ok(monitors) => Response::Monitors { monitors },
            Err(e) => Response::Error {
                message: e.to_string(),
            },
        },
        Request::ListAudioDevices => match sc_capture::list_audio_devices() {
            Ok(devices) => Response::AudioDevices { devices },
            Err(e) => Response::Error {
                message: e.to_string(),
            },
        },
    }
}

fn media_duration(path: &std::path::Path) -> Result<f64, String> {
    sc_ffmpeg::probe_duration(path).map_err(|e| e.to_string())
}

fn stem_of(path: &std::path::Path) -> Result<&str, String> {
    path.file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(|| "that file name can't be used".into())
}

/// The first of these names nobody has, or is writing to.
fn free_name(dir: &std::path::Path, name: impl Fn(u32) -> String) -> std::path::PathBuf {
    let mut n = 1;
    loop {
        let path = dir.join(name(n));
        if !path.exists() && !sc_ffmpeg::part_path(&path).exists() {
            return path;
        }
        n += 1;
    }
}

fn trim(
    path: &std::path::Path,
    start: f64,
    end: f64,
    dest: sc_core::ipc::TrimDest,
    trim_dir: Option<std::path::PathBuf>,
) -> Result<(std::path::PathBuf, f64), String> {
    use sc_core::ipc::TrimDest;
    let stem = stem_of(path)?;
    let beside = || path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let dir = match dest {
        TrimDest::Beside => beside(),
        TrimDest::Temp => preview_dir()?,
        TrimDest::Default => match trim_dir {
            Some(d) => {
                std::fs::create_dir_all(&d)
                    .map_err(|e| format!("{}: {}", d.display(), sc_ffmpeg::io_message(&e)))?;
                d
            }
            None => beside(),
        },
    };
    let out = free_name(&dir, |n| match n {
        1 => format!("{stem}-trim.mp4"),
        _ => format!("{stem}-trim{n}.mp4"),
    });
    let secs = sc_ffmpeg::trim_copy(path, &out, start, end).map_err(|e| e.to_string())?;
    Ok((out, secs))
}

fn preview_dir() -> Result<std::path::PathBuf, String> {
    let dir = std::env::temp_dir().join("SimpleClip-previews");
    std::fs::create_dir_all(&dir).map_err(|e| sc_ffmpeg::io_message(&e))?;
    if let Ok(entries) = std::fs::read_dir(&dir) {
        let day = Duration::from_secs(24 * 3600);
        for e in entries.flatten() {
            let old = e
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > day);
            if old {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    Ok(dir)
}

fn compress(
    path: &std::path::Path,
    opts: &sc_core::compress::CompressOptions,
) -> Result<(std::path::PathBuf, f64), String> {
    opts.validate()?;
    let target_mb = opts.target_mb;
    let stem = stem_of(path)?;
    let dir = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let out = free_name(&dir, |n| match n {
        1 => format!("{stem}-{target_mb}mb.mp4"),
        _ => format!("{stem}-{target_mb}mb-{n}.mp4"),
    });
    sc_ffmpeg::compress(path, &out, opts).map_err(|e| e.to_string())?;
    let secs = media_duration(&out).unwrap_or(0.0);
    Ok((out, secs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_taken_pipe_falls_back_to_this_users_own() {
        let name = |s: &str| format!("sc-test-{s}-{}", std::process::id());
        let (first, got) = listen_first(name("usual"), Some(name("own"))).unwrap();
        assert_eq!(got, name("usual"));
        let (_second, got) = listen_first(name("usual"), Some(name("own"))).unwrap();
        assert_eq!(got, name("own"));
        assert!(listen_first(name("usual"), None).is_err());
        drop(first);
    }

    #[test]
    fn a_request_it_does_not_know_gets_an_answer() {
        use std::io::Write;
        let name = format!("sc-test-odd-{}", std::process::id());
        let listener = listen(&name).unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = handle(stream, Daemon::new(Default::default()));
            }
        });
        for odd in [
            r#"{"version":1,"id":3,"payload":{"cmd":"dance"}}"#,
            r#"{"version":99,"id":3,"payload":{"cmd":"ping"}}"#,
            "half a mess",
        ] {
            let ns = name.clone().to_ns_name::<GenericNamespaced>().unwrap();
            let stream = Stream::connect(ns).unwrap();
            (&stream).write_all(format!("{odd}\n").as_bytes()).unwrap();
            let answer = ipc::read_message(&mut BufReader::new(&stream), IPC_VERSION);
            let answer: Envelope<Response> = answer.unwrap().expect(odd);
            assert!(matches!(answer.payload, Response::Error { .. }), "{odd}");
        }
    }

    #[test]
    fn a_name_still_being_written_counts_as_taken() {
        let dir = std::env::temp_dir().join(format!("sc-free-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let next = || free_name(&dir, |n| format!("a{n}.mp4"));
        assert_eq!(next(), dir.join("a1.mp4"));
        std::fs::write(dir.join("a1.mp4"), b"x").unwrap();
        std::fs::write(dir.join("a2.mp4.scpart"), b"x").unwrap();
        assert_eq!(next(), dir.join("a3.mp4"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
