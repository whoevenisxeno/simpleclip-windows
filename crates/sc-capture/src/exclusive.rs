//! A game that takes the screen for itself can leave Graphics Capture handing
//! out the same old picture over and over. Desktop Duplication still sees the
//! game, so it fills in for as long as that lasts. Nothing touches the game.
//!
//! Most fullscreen games are not like that, so the two are compared first, and
//! Graphics Capture stays in charge unless its picture stands still while the
//! screen does not.

use crate::gpu::{self, Scaler};
use crate::win::{Keep, Slot};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{Interface, Result};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_BOX, D3D11_CPU_ACCESS_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, IDXGIOutput1, IDXGIOutputDuplication, DXGI_ERROR_NOT_FOUND,
    DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
};
use windows::Win32::UI::Shell::{SHQueryUserNotificationState, QUNS_RUNNING_D3D_FULL_SCREEN};

/// How often the two pictures are compared while there is doubt.
const COMPARE: Duration = Duration::from_millis(200);
/// How long Graphics Capture is trusted after it has shown it can see the game.
const TRUSTED: Duration = Duration::from_secs(3);
/// Comparisons in a row that must find only the screen changing.
const STRIKES: u32 = 3;
/// Points sampled along each side of a picture.
const GRID: u32 = 16;

#[derive(Debug, PartialEq)]
enum Verdict {
    /// Graphics Capture follows the screen.
    Live,
    /// The screen moves and Graphics Capture does not.
    Frozen,
    /// Not enough seen yet, such as when nothing at all is moving.
    Unsure,
}

/// Compares what each source showed from one look to the next.
#[derive(Default)]
struct Doubt {
    before: Option<(u64, u64)>,
    strikes: u32,
}

impl Doubt {
    fn judge(&mut self, capture: u64, screen: u64) -> Verdict {
        let Some((had_capture, had_screen)) = self.before.replace((capture, screen)) else {
            return Verdict::Unsure;
        };
        if capture != had_capture {
            self.strikes = 0;
            return Verdict::Live;
        }
        if screen != had_screen {
            self.strikes += 1;
        }
        if self.strikes >= STRIKES {
            Verdict::Frozen
        } else {
            Verdict::Unsure
        }
    }
}

fn mix(hash: u64, pixel: &[u8]) -> u64 {
    pixel.iter().take(3).fold(hash, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3)
    })
}

fn spots(width: u32, height: u32) -> impl Iterator<Item = (u32, u32)> {
    (0..GRID * GRID).map(move |i| {
        let (col, row) = (i % GRID, i / GRID);
        (
            (width * (2 * col + 1)) / (2 * GRID),
            (height * (2 * row + 1)) / (2 * GRID),
        )
    })
}

/// A fingerprint of a few pixels of a BGRA picture in memory.
fn sample_memory(data: &[u8], width: u32, height: u32, stride: u32) -> u64 {
    spots(width, height).fold(0xcbf2_9ce4_8422_2325, |h, (x, y)| {
        let at = (y * stride + x * 4) as usize;
        data.get(at..at + 4).map_or(h, |p| mix(h, p))
    })
}

/// The same for one on the graphics card, fetching only the sampled pixels.
fn sample_card(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    texture: &ID3D11Texture2D,
) -> Result<u64> {
    let (mut desc, (width, height)) = size_of(texture);
    (desc.Width, desc.Height) = (GRID * GRID, 1);
    desc.MipLevels = 1;
    desc.ArraySize = 1;
    desc.Usage = D3D11_USAGE_STAGING;
    desc.BindFlags = 0;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
    desc.MiscFlags = 0;
    let mut strip = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut strip))? };
    let strip = strip.ok_or(DXGI_ERROR_NOT_FOUND)?;
    for (i, (x, y)) in spots(width, height).enumerate() {
        let one = D3D11_BOX {
            left: x,
            top: y,
            front: 0,
            right: x + 1,
            bottom: y + 1,
            back: 1,
        };
        unsafe {
            context.CopySubresourceRegion(&strip, 0, i as u32, 0, 0, texture, 0, Some(&one));
        }
    }
    unsafe {
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(&strip, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
        let row = std::slice::from_raw_parts(map.pData.cast::<u8>(), (GRID * GRID * 4) as usize);
        let hash = row.chunks(4).fold(0xcbf2_9ce4_8422_2325, mix);
        context.Unmap(&strip, 0);
        Ok(hash)
    }
}

/// A fingerprint of what Graphics Capture last delivered.
fn sample_capture(slot: &Mutex<Slot>) -> Option<u64> {
    let s = slot.lock().unwrap();
    if s.keep == Keep::Card {
        sample_card(s.device.as_ref()?, s.context.as_ref()?, s.texture.as_ref()?).ok()
    } else {
        Some(sample_memory(&s.data, s.width, s.height, s.stride))
    }
}

/// True when the card doing the capture is an NVIDIA one.
pub fn on_nvidia(slot: &Mutex<Slot>) -> bool {
    const NVIDIA: u32 = 0x10DE;
    let Some(device) = slot.lock().unwrap().device.clone() else {
        return false;
    };
    let vendor = device
        .cast::<IDXGIDevice>()
        .and_then(|d| unsafe { d.GetAdapter() })
        .and_then(|a| unsafe { a.GetDesc() })
        .map(|d| d.VendorId);
    vendor.is_ok_and(|v| v == NVIDIA)
}

fn screen_taken_over() -> bool {
    unsafe { SHQueryUserNotificationState() }.is_ok_and(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN)
}

fn duplicate(device: &ID3D11Device, monitor: isize) -> Result<IDXGIOutputDuplication> {
    let adapter = unsafe { device.cast::<IDXGIDevice>()?.GetAdapter()? };
    for i in 0.. {
        let output = unsafe { adapter.EnumOutputs(i)? };
        if unsafe { output.GetDesc()? }.Monitor.0 as isize == monitor {
            return unsafe { output.cast::<IDXGIOutput1>()?.DuplicateOutput(device) };
        }
    }
    Err(DXGI_ERROR_NOT_FOUND.into())
}

fn size_of(texture: &ID3D11Texture2D) -> (D3D11_TEXTURE2D_DESC, (u32, u32)) {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { texture.GetDesc(&mut desc) };
    (desc, (desc.Width, desc.Height))
}

/// Puts a duplicated picture where Graphics Capture would have, at the size
/// being recorded even when the game runs the screen at another one.
#[derive(Default)]
struct Hand {
    scaler: Option<((u32, u32), Scaler)>,
}

impl Hand {
    fn over(
        &mut self,
        slot: &Mutex<Slot>,
        picture: &ID3D11Texture2D,
        size: (u32, u32),
    ) -> Result<()> {
        let mut s = slot.lock().unwrap();
        let (Some(device), Some(context)) = (s.device.clone(), s.context.clone()) else {
            return Ok(());
        };
        let (mut desc, from) = size_of(picture);
        (desc.Width, desc.Height) = size;
        if s.texture.as_ref().is_none_or(|t| size_of(t).1 != size) {
            s.texture = Some(gpu::spare_texture(&device, &desc)?);
        }
        let Some(target) = s.texture.clone() else {
            return Ok(());
        };
        if from == size {
            unsafe { context.CopyResource(&target, picture) };
        } else {
            if self.scaler.as_ref().is_none_or(|(had, _)| *had != from) {
                self.scaler = Some((from, Scaler::picture(&device, &context, from, size)?));
            }
            // The duplicate's own texture cannot be read by the video
            // processor, so it goes through one of ours.
            let copy = gpu::spare_texture(&device, &size_of(picture).0)?;
            unsafe { context.CopyResource(&copy, picture) };
            if let Some((_, scaler)) = &mut self.scaler {
                scaler.draw(&copy, &target, 0)?;
            }
        }
        if s.keep != Keep::Card {
            let (pixels, _) = gpu::read_back(&device, &context, &target)?;
            s.data = pixels;
        }
        (s.width, s.height) = size;
        s.stride = size.0 * 4;
        s.has_frame = true;
        s.serial += 1;
        Ok(())
    }
}

/// Watches until told to stop. `size` is the size being recorded. With
/// `may_duplicate` off it only notes in the log when a program takes the screen
/// and what the cursor is doing, and never touches the screen itself.
pub fn watch(
    slot: Arc<Mutex<Slot>>,
    stop: Arc<AtomicBool>,
    monitor: isize,
    size: (u32, u32),
    fps: u32,
    may_duplicate: bool,
) {
    // Half a frame: nothing is gained by copying pictures faster than that.
    let rest = Duration::from_micros(500_000 / u64::from(fps.max(1)));
    let mut open: Option<IDXGIOutputDuplication> = None;
    let mut hand = Hand::default();
    let mut doubt = Doubt::default();
    let mut frozen = false;
    let mut look_again = Instant::now();
    let mut losses = 0u32;
    let mut complained = false;
    let mut was_taken = false;
    let mut last_note = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        let taken = screen_taken_over();
        if taken != was_taken {
            was_taken = taken;
            if taken {
                tracing::info!(
                    front = %crate::diag::foreground(),
                    cursor = %crate::diag::cursor(),
                    "a program is using the screen in full screen"
                );
            } else {
                tracing::info!(cursor = %crate::diag::cursor(), "the full screen program is gone");
            }
            last_note = Instant::now();
        } else if taken && last_note.elapsed() >= Duration::from_secs(2) {
            last_note = Instant::now();
            tracing::debug!(
                frozen,
                duplicate_open = open.is_some(),
                cursor = %crate::diag::cursor(),
                "full screen program still running"
            );
        }
        if !taken {
            if frozen {
                tracing::info!(cursor = %crate::diag::cursor(), "graphics capture is back in charge");
                slot.lock().unwrap().frozen = false;
                frozen = false;
            }
            (open, doubt, complained, losses) = (None, Doubt::default(), false, 0);
            look_again = Instant::now();
        }
        if !may_duplicate {
            std::thread::sleep(Duration::from_millis(250));
            continue;
        }
        let device = slot.lock().unwrap().device.clone();
        let (true, Some(device)) = (taken && (frozen || Instant::now() >= look_again), device)
        else {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        let Some(dup) = &open else {
            match duplicate(&device, monitor) {
                Ok(d) => {
                    tracing::debug!(cursor = %crate::diag::cursor(), "desktop duplication opened");
                    open = Some(d);
                }
                Err(e) => {
                    if !complained {
                        tracing::warn!(
                            error = %e,
                            front = %crate::diag::foreground(),
                            "can't duplicate the screen for a fullscreen game"
                        );
                        complained = true;
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
            }
            continue;
        };
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        match unsafe { dup.AcquireNextFrame(100, &mut info, &mut resource) } {
            Ok(()) => {
                losses = 0;
                // A report with no present time is only the pointer moving.
                let picture = (info.LastPresentTime != 0)
                    .then_some(resource)
                    .flatten()
                    .and_then(|r| r.cast::<ID3D11Texture2D>().ok());
                if let Some(picture) = picture {
                    if frozen {
                        if let Err(e) = hand.over(&slot, &picture, size) {
                            tracing::debug!(error = %e, "taking the duplicated picture failed");
                        }
                    } else if Instant::now() >= look_again {
                        let context = slot.lock().unwrap().context.clone();
                        let screen = context.and_then(|c| sample_card(&device, &c, &picture).ok());
                        let verdict = match (sample_capture(&slot), screen) {
                            (Some(capture), Some(screen)) => doubt.judge(capture, screen),
                            _ => Verdict::Unsure,
                        };
                        tracing::debug!(
                            ?verdict,
                            strikes = doubt.strikes,
                            "compared the two pictures"
                        );
                        match verdict {
                            Verdict::Frozen => {
                                tracing::info!(
                                    front = %crate::diag::foreground(),
                                    cursor = %crate::diag::cursor(),
                                    "a game has the screen to itself; duplicating the desktop"
                                );
                                frozen = true;
                                slot.lock().unwrap().frozen = true;
                            }
                            Verdict::Live => {
                                doubt = Doubt::default();
                                look_again = Instant::now() + TRUSTED;
                            }
                            Verdict::Unsure => look_again = Instant::now() + COMPARE,
                        }
                    }
                }
                let _ = unsafe { dup.ReleaseFrame() };
                if !frozen && look_again > Instant::now() + COMPARE {
                    // Trusted for now, so the duplicate is let go.
                    tracing::debug!("desktop duplication let go; capture is trusted");
                    open = None;
                }
                std::thread::sleep(rest);
            }
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {}
            Err(e) => {
                // An exclusive game takes the duplicate away again and again,
                // so it is remade at once unless nothing ever comes of it.
                tracing::trace!(error = %e, "desktop duplication was lost");
                open = None;
                losses += 1;
                std::thread::sleep(Duration::from_millis(if losses < 20 { 1 } else { 100 }));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_that_stands_still_while_the_screen_moves_is_frozen() {
        let mut d = Doubt::default();
        assert_eq!(d.judge(1, 10), Verdict::Unsure);
        assert_eq!(d.judge(1, 11), Verdict::Unsure);
        assert_eq!(d.judge(1, 12), Verdict::Unsure);
        assert_eq!(d.judge(1, 13), Verdict::Frozen);
    }

    #[test]
    fn a_capture_that_follows_is_left_in_charge_even_if_a_look_late() {
        let mut d = Doubt::default();
        d.judge(1, 10);
        d.judge(1, 11);
        assert_eq!(d.judge(2, 12), Verdict::Live);
        assert_eq!(d.judge(2, 13), Verdict::Unsure);
    }

    #[test]
    fn a_still_screen_proves_nothing() {
        let mut d = Doubt::default();
        for _ in 0..20 {
            assert_eq!(d.judge(1, 10), Verdict::Unsure);
        }
    }

    #[test]
    fn a_fingerprint_notices_a_changed_picture() {
        let mut picture = vec![7u8; 320 * 180 * 4];
        let before = sample_memory(&picture, 320, 180, 320 * 4);
        assert_eq!(before, sample_memory(&picture, 320, 180, 320 * 4));
        picture.fill(8);
        assert_ne!(before, sample_memory(&picture, 320, 180, 320 * 4));
    }
}
