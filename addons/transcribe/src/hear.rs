use crate::work::Line;
use sherpa_onnx::{
    LinearResampler, OfflineRecognizer, OfflineRecognizerConfig, OfflineTransducerModelConfig,
    SileroVadModelConfig, VadModelConfig, VoiceActivityDetector,
};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

pub const RATE: usize = 16_000;
const THREADS: i32 = 2;
const WINDOW: usize = 512;
const BEFORE: usize = RATE / 5;
const AFTER: usize = RATE * 3 / 10;
const JOIN_GAP: usize = RATE / 2;
const JOIN_MAX: usize = RATE * 9;
const LONGEST: usize = RATE * 14;
const CUT_FROM: usize = RATE * 6;
const CUT_TO: usize = RATE * 12;
const QUIET: usize = RATE / 20;

pub fn sound(clip: &Path, tracks: usize) -> Result<Vec<f32>, String> {
    let mut mix: Vec<f32> = Vec::new();
    for track in 0..tracks {
        let resampler = LinearResampler::create(sc_ffmpeg::AUDIO_RATE as i32, RATE as i32)
            .ok_or("could not convert the sound")?;
        let chunks = sc_ffmpeg::spawn_audio(clip, 0.0, track, Arc::new(AtomicBool::new(false)));
        let mut at = 0;
        let mut add = |samples: Vec<f32>| {
            mix.resize(mix.len().max(at + samples.len()), 0.0);
            for (m, s) in mix[at..].iter_mut().zip(&samples) {
                *m += s;
            }
            at += samples.len();
        };
        for chunk in chunks.iter() {
            let mono: Vec<f32> = chunk
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| (c[0] + c[1]) / 2.0)
                .collect();
            add(resampler.resample(&mono, false));
        }
        add(resampler.resample(&[], true));
    }
    if tracks > 0 && mix.is_empty() {
        return Err("the sound could not be read".into());
    }
    Ok(mix)
}

fn quietest(samples: &[f32], from: usize, to: usize) -> usize {
    let loudness = |at: &usize| -> f32 { samples[*at..*at + QUIET].iter().map(|s| s * s).sum() };
    (from..to - QUIET)
        .step_by(QUIET / 2)
        .min_by(|a, b| loudness(a).total_cmp(&loudness(b)))
        .map_or(from, |at| at + QUIET / 2)
}

fn pieces(samples: &[f32], speech: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut joined: Vec<(usize, usize)> = Vec::new();
    for &(a, b) in speech {
        let (a, b) = (a.saturating_sub(BEFORE), (b + AFTER).min(samples.len()));
        match joined.last_mut() {
            Some(last) if a < last.1 + JOIN_GAP && b - last.0 < JOIN_MAX => last.1 = b,
            Some(last) => {
                let a = a.max(last.1);
                if a < b {
                    joined.push((a, b));
                }
            }
            None => joined.push((a, b)),
        }
    }
    let mut out = Vec::new();
    for (mut a, b) in joined {
        while b - a > LONGEST {
            let cut = quietest(samples, a + CUT_FROM, a + CUT_TO);
            out.push((a, cut));
            a = cut;
        }
        out.push((a, b));
    }
    out
}

fn round(t: f64) -> f64 {
    (t * 100.0).round() / 100.0
}

fn words(start: f64, tokens: &[String], times: &[f32]) -> Vec<(f64, String)> {
    let mut out: Vec<(f64, String)> = Vec::new();
    for (token, t) in tokens.iter().zip(times) {
        let piece = token.replace('▁', " ");
        match out.last_mut() {
            Some((_, word)) if !piece.starts_with(' ') => word.push_str(&piece),
            _ => out.push((round(start + f64::from(*t)), piece.trim_start().to_string())),
        }
    }
    out.retain(|(_, w)| !w.is_empty());
    out
}

pub struct Ears {
    model: OfflineRecognizer,
    voice: VoiceActivityDetector,
}

impl Ears {
    pub fn load(dir: &Path) -> Result<Self, String> {
        let file = |name: &str| {
            let path = dir.join(name);
            path.is_file()
                .then(|| Some(path.to_string_lossy().into_owned()))
                .ok_or(format!("{name} is missing"))
        };
        let mut config = OfflineRecognizerConfig::default();
        config.model_config.transducer = OfflineTransducerModelConfig {
            encoder: file("encoder.int8.onnx")?,
            decoder: file("decoder.int8.onnx")?,
            joiner: file("joiner.int8.onnx")?,
        };
        config.model_config.tokens = file("tokens.txt")?;
        config.model_config.model_type = Some("nemo_transducer".into());
        config.model_config.num_threads = THREADS;
        let voice = VadModelConfig {
            silero_vad: SileroVadModelConfig {
                model: file("silero_vad.onnx")?,
                threshold: 0.4,
                min_silence_duration: 0.25,
                min_speech_duration: 0.1,
                window_size: WINDOW as i32,
                max_speech_duration: 10.0,
            },
            sample_rate: RATE as i32,
            num_threads: 1,
            ..Default::default()
        };
        Ok(Ears {
            voice: VoiceActivityDetector::create(&voice, 60.0)
                .ok_or("the voice detector did not load")?,
            model: OfflineRecognizer::create(&config).ok_or("the speech model did not load")?,
        })
    }

    fn speech(&self, samples: &[f32]) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        self.voice.reset();
        let mut take = || {
            while let Some(s) = self.voice.front() {
                let from = s.start().max(0) as usize;
                out.push((from, from + s.n().max(0) as usize));
                self.voice.pop();
            }
        };
        for chunk in samples.chunks(WINDOW) {
            self.voice.accept_waveform(chunk);
            take();
        }
        self.voice.flush();
        take();
        out
    }

    pub fn listen(&self, samples: &[f32], stop: impl Fn() -> bool) -> Option<Vec<Line>> {
        let mut lines = Vec::new();
        for (a, b) in pieces(samples, &self.speech(samples)) {
            if stop() {
                return None;
            }
            let stream = self.model.create_stream();
            stream.accept_waveform(RATE as i32, &samples[a..b]);
            self.model.decode(&stream);
            let Some(heard) = stream.get_result() else {
                continue;
            };
            let start = a as f64 / RATE as f64;
            let words = words(start, &heard.tokens, &heard.timestamps.unwrap_or_default());
            let text = heard.text.trim().to_string();
            if text.is_empty() {
                continue;
            }
            lines.push(Line {
                from: words.first().map_or(round(start), |w| w.0),
                to: round(b as f64 / RATE as f64),
                text,
                words,
            });
        }
        Some(lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_speech_is_joined_and_pieces_never_overlap() {
        let s = |t: f64| (t * RATE as f64) as usize;
        let samples = vec![0.1; s(60.0)];
        let got = pieces(
            &samples,
            &[
                (s(1.0), s(2.0)),
                (s(2.3), s(4.0)),
                (s(4.4), s(12.0)),
                (s(20.0), s(21.0)),
            ],
        );
        assert_eq!(
            got,
            [(s(0.8), s(4.3)), (s(4.3), s(12.3)), (s(19.8), s(21.3)),]
        );
    }

    #[test]
    fn long_speech_is_cut_where_it_is_quietest() {
        let mut samples = vec![0.5; RATE * 20];
        samples[RATE * 8..RATE * 8 + RATE / 5].fill(0.0);
        let got = pieces(&samples, &[(0, RATE * 20)]);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].1, got[1].0);
        assert!((RATE * 8..RATE * 8 + RATE / 5).contains(&got[0].1));
    }

    #[test]
    fn word_pieces_become_words_with_their_times() {
        let tokens = [" in", " qu", "ale", ",", " sì"].map(String::from);
        let got = words(10.0, &tokens, &[0.4, 0.6, 0.72, 0.8, 1.004]);
        let want = [(10.4, "in"), (10.6, "quale,"), (11.0, "sì")];
        assert_eq!(got, want.map(|(t, w)| (t, w.to_string())));
    }
}
