use crate::encoder::CodecParams;
use crate::{Error, Result, OPEN_TO_WRITE};
use ffmpeg_next::ffi;
use sc_core::encode::EncodedPacket;
use std::ffi::CString;
use std::path::{Path, PathBuf};
use std::ptr;

const IN_TB: ffi::AVRational = ffi::AVRational {
    num: 1,
    den: 1_000_000,
};

pub(crate) const NO_MEMORY: i32 = -12;

/// Where `write_whole` keeps the file until it is complete.
pub fn part_path(dst: &Path) -> PathBuf {
    let mut name = dst.file_name().unwrap_or_default().to_os_string();
    name.push(".scpart");
    dst.with_file_name(name)
}

/// `name.mp4`, or with `sep` and a number when that is taken or being written.
pub fn unique_output(dir: &Path, name: &str, sep: &str) -> PathBuf {
    let mut out = dir.join(format!("{name}.mp4"));
    let mut n = 2;
    while out.exists() || part_path(&out).exists() {
        out = dir.join(format!("{name}{sep}{n}.mp4"));
        n += 1;
    }
    out
}

/// Where a copy of `clip` made to fit `target_mb` goes: beside it.
pub fn compressed_path(clip: &Path, target_mb: u32) -> PathBuf {
    let stem = clip.file_stem().unwrap_or("clip".as_ref());
    let name = format!("{}-{target_mb}mb", stem.to_string_lossy());
    unique_output(clip.parent().unwrap_or(Path::new("")), &name, "-")
}

/// Gives `write` a temporary path beside `dst`, and the file its real name only
/// if that worked. After any error nothing is left behind.
pub fn write_whole<T, E: From<Error>>(
    dst: &Path,
    write: impl FnOnce(&Path) -> std::result::Result<T, E>,
) -> std::result::Result<T, E> {
    let part = part_path(dst);
    if let Err(e) = std::fs::remove_file(&part) {
        // Another save is still writing it.
        if e.kind() != std::io::ErrorKind::NotFound {
            return Err(Error::Io(e).into());
        }
    }
    let done = write(&part).and_then(|out| {
        move_over(&part, dst).map_err(Error::Io)?;
        Ok(out)
    });
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done
}

fn move_over(part: &Path, dst: &Path) -> std::io::Result<()> {
    let mut tries = 0;
    while let Err(e) = std::fs::rename(part, dst) {
        // A virus scanner can hold a new file for a moment.
        tries += 1;
        if tries == 10 || e.kind() == std::io::ErrorKind::NotFound {
            return Err(e);
        }
        std::thread::sleep(std::time::Duration::from_millis(20 * tries));
    }
    Ok(())
}

/// Opens the file and writes its header. Every stream must be added already.
pub(crate) unsafe fn start_file(oc: *mut ffi::AVFormatContext, path: &CString) -> Result<()> {
    let rc = ffi::avio_open(&mut (*oc).pb, path.as_ptr(), ffi::AVIO_FLAG_WRITE);
    if rc < 0 {
        return Err(Error::Av {
            code: rc,
            ctx: OPEN_TO_WRITE,
        });
    }
    let mut opts: *mut ffi::AVDictionary = ptr::null_mut();
    ffi::av_dict_set(&mut opts, c"movflags".as_ptr(), c"+faststart".as_ptr(), 0);
    let rc = ffi::avformat_write_header(oc, &mut opts);
    ffi::av_dict_free(&mut opts);
    if rc < 0 {
        return Err(Error::Av {
            code: rc,
            ctx: "avformat_write_header",
        });
    }
    Ok(())
}

/// Writes the end of the file and closes it. A full disk may only show here.
pub(crate) unsafe fn finish_file(oc: *mut ffi::AVFormatContext) -> Result<()> {
    let trailer = ffi::av_write_trailer(oc);
    let pending = (*(*oc).pb).error;
    let closed = ffi::avio_closep(&mut (*oc).pb);
    match [pending, trailer, closed].into_iter().find(|rc| *rc < 0) {
        Some(code) => Err(Error::Av {
            code,
            ctx: "av_write_trailer",
        }),
        None => Ok(()),
    }
}

pub struct Mp4Muxer {
    oc: *mut ffi::AVFormatContext,
    video_tb: ffi::AVRational,
    audio: Vec<(i32, ffi::AVRational)>,
    base_ns: Option<i64>,
    finished: bool,
}

impl Mp4Muxer {
    pub fn from_params(path: &Path, video: &CodecParams) -> Result<Self> {
        Self::open_all(path, video, &[])
    }

    pub fn with_audio(
        path: &Path,
        video: &CodecParams,
        audio: &CodecParams,
        audio_rate: i32,
    ) -> Result<Self> {
        Self::open_all(path, video, &[(audio, audio_rate)])
    }

    pub fn with_audio_tracks(
        path: &Path,
        video: &CodecParams,
        tracks: &[(&CodecParams, i32)],
    ) -> Result<Self> {
        Self::open_all(path, video, tracks)
    }
}

impl Mp4Muxer {
    fn open_all(path: &Path, video: &CodecParams, audio: &[(&CodecParams, i32)]) -> Result<Self> {
        let path_c = CString::new(path.to_string_lossy().as_bytes())
            .map_err(|_| Error::Ffmpeg("path has interior NUL".into()))?;
        unsafe {
            let mut m = Self {
                oc: ptr::null_mut(),
                video_tb: IN_TB,
                audio: Vec::new(),
                base_ns: None,
                finished: false,
            };
            if let Err(e) = m.open(&path_c, video, audio) {
                m.cleanup();
                return Err(e);
            }
            Ok(m)
        }
    }

    unsafe fn add_stream(
        &mut self,
        params: *const ffi::AVCodecParameters,
        tb: ffi::AVRational,
    ) -> Result<i32> {
        let st = ffi::avformat_new_stream(self.oc, ptr::null());
        if st.is_null() {
            return Err(Error::Av {
                code: NO_MEMORY,
                ctx: "avformat_new_stream",
            });
        }
        let rc = ffi::avcodec_parameters_copy((*st).codecpar, params);
        if rc < 0 {
            return Err(Error::Av {
                code: rc,
                ctx: "avcodec_parameters_copy",
            });
        }
        (*st).time_base = tb;
        Ok((*st).index)
    }
}

impl Mp4Muxer {
    unsafe fn open(
        &mut self,
        path_c: &CString,
        video: &CodecParams,
        audio: &[(&CodecParams, i32)],
    ) -> Result<()> {
        let mp4 = CString::new("mp4").unwrap();
        let rc = ffi::avformat_alloc_output_context2(
            &mut self.oc,
            ptr::null_mut(),
            mp4.as_ptr(),
            path_c.as_ptr(),
        );
        if rc < 0 || self.oc.is_null() {
            return Err(Error::Av {
                code: rc,
                ctx: "avformat_alloc_output_context2",
            });
        }
        let vidx = self.add_stream(video.as_ptr(), IN_TB)?;
        let mut aidx = Vec::new();
        for &(p, rate) in audio {
            aidx.push(self.add_stream(p.as_ptr(), ffi::AVRational { num: 1, den: rate })?);
        }
        start_file(self.oc, path_c)?;
        self.video_tb = stream_tb(self.oc, vidx);
        for ai in aidx {
            self.audio.push((ai, stream_tb(self.oc, ai)));
        }
        Ok(())
    }
}

unsafe fn stream_tb(oc: *mut ffi::AVFormatContext, idx: i32) -> ffi::AVRational {
    (*(*(*oc).streams.add(idx as usize))).time_base
}

impl Mp4Muxer {
    pub fn write(&mut self, ep: &EncodedPacket) -> Result<()> {
        let tb = self.video_tb;
        self.write_pkt(ep, 0, tb, 0)
    }

    /// Writes the last video frame, shown until `end_ns`. After a still screen
    /// the sound runs on past it.
    pub fn write_final(&mut self, ep: &EncodedPacket, end_ns: i64) -> Result<()> {
        let tb = self.video_tb;
        let hold_us = (end_ns - ep.timestamp.as_nanos()).max(0) / 1000;
        self.write_pkt(ep, 0, tb, hold_us)
    }

    pub fn write_audio(&mut self, ep: &EncodedPacket) -> Result<()> {
        self.write_audio_track(0, ep)
    }

    pub fn write_audio_track(&mut self, track: usize, ep: &EncodedPacket) -> Result<()> {
        if let Some(&(idx, tb)) = self.audio.get(track) {
            return self.write_pkt(ep, idx, tb, 0);
        }
        Ok(())
    }

    fn write_pkt(
        &mut self,
        ep: &EncodedPacket,
        idx: i32,
        tb: ffi::AVRational,
        hold_us: i64,
    ) -> Result<()> {
        let base = *self.base_ns.get_or_insert(ep.timestamp.as_nanos());
        let pts_us = (ep.timestamp.as_nanos() - base) / 1000;
        unsafe {
            let mut pkt = ffi::av_packet_alloc();
            let rc = ffi::av_new_packet(pkt, ep.data.len() as i32);
            if rc < 0 {
                ffi::av_packet_free(&mut pkt);
                return Err(Error::Av {
                    code: rc,
                    ctx: "av_new_packet",
                });
            }
            ptr::copy_nonoverlapping(ep.data.as_ptr(), (*pkt).data, ep.data.len());
            let ts = ffi::av_rescale_q(pts_us.max(0), IN_TB, tb);
            (*pkt).pts = ts;
            (*pkt).dts = ts;
            (*pkt).duration = ffi::av_rescale_q(hold_us, IN_TB, tb);
            (*pkt).stream_index = idx;
            if ep.keyframe {
                (*pkt).flags |= ffi::AV_PKT_FLAG_KEY;
            }
            let rc = ffi::av_interleaved_write_frame(self.oc, pkt);
            ffi::av_packet_free(&mut pkt);
            if rc < 0 {
                return Err(Error::Av {
                    code: rc,
                    ctx: "av_interleaved_write_frame",
                });
            }
        }
        Ok(())
    }

    pub fn finish(mut self) -> Result<()> {
        self.finished = true;
        unsafe { finish_file(self.oc) }
    }

    fn cleanup(&mut self) {
        unsafe {
            if !self.oc.is_null() {
                if !(*self.oc).pb.is_null() {
                    ffi::avio_closep(&mut (*self.oc).pb);
                }
                ffi::avformat_free_context(self.oc);
                self.oc = ptr::null_mut();
            }
        }
    }
}

impl Drop for Mp4Muxer {
    fn drop(&mut self) {
        if !self.finished && !self.oc.is_null() {
            tracing::warn!("Mp4Muxer dropped without finish(); file incomplete");
        }
        self.cleanup();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample::make_clip;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sc-mux-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn names(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn a_new_name_is_never_one_in_use_or_being_written() {
        let dir = temp("names");
        let clip = dir.join("sc-apex-1.mp4");
        let next = || compressed_path(&clip, 10);
        assert_eq!(next(), dir.join("sc-apex-1-10mb.mp4"));
        std::fs::write(next(), b"x").unwrap();
        assert_eq!(next(), dir.join("sc-apex-1-10mb-2.mp4"));
        std::fs::write(part_path(&next()), b"x").unwrap();
        assert_eq!(next(), dir.join("sc-apex-1-10mb-3.mp4"));
        std::fs::write(dir.join("a.mp4"), b"x").unwrap();
        assert_eq!(unique_output(&dir, "a", ""), dir.join("a2.mp4"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_gets_its_name_only_once_it_is_complete() {
        let dir = temp("whole");
        let dst = dir.join("clip.mp4");
        let bad: Result<()> = write_whole(&dst, |p| {
            std::fs::write(p, b"half").unwrap();
            assert_eq!(names(&dir), ["clip.mp4.scpart"]);
            Err(Error::Ffmpeg("stopped".into()))
        });
        assert!(bad.is_err());
        assert!(names(&dir).is_empty());

        std::fs::write(part_path(&dst), b"left by a crash").unwrap();
        write_whole(&dst, |p| {
            assert!(!p.exists());
            std::fs::write(p, b"all").map_err(Error::Io)
        })
        .unwrap();
        assert_eq!(names(&dir), ["clip.mp4"]);

        let bad: Result<()> = write_whole(&dst, |_| Err(Error::Ffmpeg("stopped".into())));
        assert!(bad.is_err());
        assert_eq!(std::fs::read(&dst).unwrap(), b"all");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_that_cannot_be_written_is_explained() {
        let dir = temp("why");
        let src = dir.join("source.mp4");
        if !make_clip(&src, 1, 320, 180, false) {
            return;
        }
        let why = |dst: &Path| {
            crate::trim_copy(&src, dst, 0.0, 0.5)
                .unwrap_err()
                .to_string()
        };
        assert_eq!(
            why(&dir.join("gone").join("a.mp4")),
            "the folder is missing"
        );
        std::fs::create_dir(dir.join("b.mp4.scpart")).unwrap();
        assert_eq!(
            why(&dir.join("b.mp4")),
            "Windows doesn't allow writing there"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
