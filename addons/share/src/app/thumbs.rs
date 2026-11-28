//! Preview pictures: for your clips from SimpleClip's service, for vault
//! clips from the vault, kept on disk so each is fetched once.

use crate::vault::Client;
use crate::{data, media};
use eframe::egui;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

const AT_ONCE: usize = 4;
const RETRY: Duration = Duration::from_secs(20);
const KEEP: usize = 500;
const WIDTH: usize = 480;

#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    None,
    Local(PathBuf),
    /// A vault clip that has a preview, named by its checksum.
    Vault {
        sha: String,
        path: String,
    },
}

impl Source {
    fn key(&self) -> Option<String> {
        match self {
            Source::None => None,
            Source::Local(p) => Some(format!("l:{}", p.display())),
            Source::Vault { sha, .. } => Some(format!("v:{sha}")),
        }
    }
}

enum Slot {
    Waiting,
    Ready(egui::TextureHandle),
    Failed(Instant),
}

pub struct Thumbs {
    ctx: egui::Context,
    slots: HashMap<String, Slot>,
    queue: VecDeque<(String, Source)>,
    active: usize,
    tx: Sender<(String, Option<egui::ColorImage>)>,
    rx: Receiver<(String, Option<egui::ColorImage>)>,
    pub client: Option<Client>,
}

fn cache_file(sha: &str) -> PathBuf {
    data::dir().join("previews").join(format!("{sha}.png"))
}

/// Reads a PNG, shrinking big ones such as full screenshots.
pub fn decode(bytes: &[u8]) -> Option<egui::ColorImage> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let (w, h) = (reader.info().width as usize, reader.info().height as usize);
    // A picture from someone else must not be able to ask for all the memory.
    if w == 0 || h == 0 || w > 8192 || h > 8192 {
        return None;
    }
    let mut buf = vec![0u8; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let channels = info.color_type.samples();
    let step = (w / WIDTH).max(1);
    let (tw, th) = (w / step, h / step);
    let mut pixels = Vec::with_capacity(tw * th);
    for y in 0..th {
        for x in 0..tw {
            let at = (y * step * w + x * step) * channels;
            let px = &buf[at..at + channels];
            pixels.push(match channels {
                1 => egui::Color32::from_gray(px[0]),
                2 => egui::Color32::from_gray(px[0]),
                3 => egui::Color32::from_rgb(px[0], px[1], px[2]),
                _ => egui::Color32::from_rgba_unmultiplied(px[0], px[1], px[2], px[3]),
            });
        }
    }
    Some(egui::ColorImage {
        size: [tw, th],
        pixels,
    })
}

fn local(path: &Path) -> Option<egui::ColorImage> {
    let picture = if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("png"))
    {
        path.to_path_buf()
    } else {
        media::preview_file(path)?
    };
    decode(&std::fs::read(picture).ok()?)
}

fn remote(client: &Client, sha: &str, path: &str) -> Option<egui::ColorImage> {
    let cached = cache_file(sha);
    if let Some(image) = std::fs::read(&cached).ok().and_then(|b| decode(&b)) {
        return Some(image);
    }
    let bytes = client.thumb(path).ok()?;
    let image = decode(&bytes)?;
    if let Some(folder) = cached.parent() {
        let _ = std::fs::create_dir_all(folder);
        let _ = std::fs::write(cached, bytes);
    }
    Some(image)
}

impl Thumbs {
    pub fn new(ctx: egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            ctx,
            slots: HashMap::new(),
            queue: VecDeque::new(),
            active: 0,
            tx,
            rx,
            client: None,
        }
    }

    pub fn poll(&mut self) {
        while let Ok((key, image)) = self.rx.try_recv() {
            self.active = self.active.saturating_sub(1);
            let slot = match image {
                Some(i) => {
                    Slot::Ready(self.ctx.load_texture(&key, i, egui::TextureOptions::LINEAR))
                }
                None => Slot::Failed(Instant::now()),
            };
            self.slots.insert(key, slot);
        }
        while self.active < AT_ONCE {
            // Newest request first: that is what is on screen now.
            let Some((key, source)) = self.queue.pop_back() else {
                break;
            };
            self.active += 1;
            let (tx, ctx, client) = (self.tx.clone(), self.ctx.clone(), self.client.clone());
            std::thread::spawn(move || {
                let image = match source {
                    Source::None => None,
                    Source::Local(p) => local(&p),
                    Source::Vault { sha, path } => client.and_then(|c| remote(&c, &sha, &path)),
                };
                let _ = tx.send((key, image));
                ctx.request_repaint();
            });
        }
    }

    /// Sets a preview directly, for the screenshot mode.
    pub fn put(&mut self, source: &Source, image: egui::ColorImage) {
        if let Some(key) = source.key() {
            let texture = self
                .ctx
                .load_texture(&key, image, egui::TextureOptions::LINEAR);
            self.slots.insert(key, Slot::Ready(texture));
        }
    }

    pub fn get(&mut self, source: &Source) -> Option<&egui::TextureHandle> {
        let key = source.key()?;
        let wanted = match self.slots.get(&key) {
            None => true,
            Some(Slot::Failed(at)) => at.elapsed() > RETRY,
            _ => false,
        };
        if wanted {
            if self.slots.len() >= KEEP {
                self.slots.retain(|_, s| matches!(s, Slot::Waiting));
            }
            self.slots.insert(key.clone(), Slot::Waiting);
            self.queue.push_back((key.clone(), source.clone()));
        }
        match self.slots.get(&key) {
            Some(Slot::Ready(t)) => Some(t),
            _ => None,
        }
    }

    pub fn gave_up(&self, source: &Source) -> bool {
        source
            .key()
            .is_some_and(|k| matches!(self.slots.get(&k), Some(Slot::Failed(_))))
    }
}
