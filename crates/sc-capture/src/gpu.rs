//! The part of recording that stays on the graphics card: keeping the newest
//! screen picture, and turning it into the smaller NV12 picture the encoder
//! wants, without it ever visiting ordinary memory.

use std::collections::HashMap;
use std::mem::ManuallyDrop;
use windows::core::{Interface, Result};
use windows::Win32::Foundation::{E_FAIL, RECT};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D, ID3D11VideoContext,
    ID3D11VideoContext1, ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
    ID3D11VideoProcessorInputView, ID3D11VideoProcessorOutputView, D3D11_BIND_RENDER_TARGET,
    D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ,
    D3D11_TEX2D_ARRAY_VPOV, D3D11_TEX2D_VPIV, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11_USAGE_STAGING, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
    D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2DARRAY,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_TYPE,
    DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709, DXGI_RATIONAL,
};

/// Capture, drawing and encoding use the one device from different threads.
pub fn share_between_threads(context: &ID3D11DeviceContext) {
    if let Ok(guard) = context.cast::<ID3D11Multithread>() {
        unsafe {
            let _ = guard.SetMultithreadProtected(true);
        }
    }
}

/// Our own copy of a captured frame, which Windows takes back after each one.
pub fn spare_texture(
    device: &ID3D11Device,
    like: &D3D11_TEXTURE2D_DESC,
) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        MipLevels: 1,
        ArraySize: 1,
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
        ..*like
    };
    let mut texture = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture))? };
    texture.ok_or_else(|| E_FAIL.into())
}

pub fn size_of(texture: &ID3D11Texture2D) -> (D3D11_TEXTURE2D_DESC, (u32, u32)) {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { texture.GetDesc(&mut desc) };
    (desc, (desc.Width, desc.Height))
}

/// The pixels of a BGRA texture and the bytes in each row.
pub fn read_back(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    texture: &ID3D11Texture2D,
) -> Result<(Vec<u8>, u32)> {
    let (mut desc, _) = size_of(texture);
    desc.Usage = D3D11_USAGE_STAGING;
    desc.BindFlags = 0;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
    desc.MiscFlags = 0;
    let mut staging = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut staging))? };
    let staging = staging.ok_or(E_FAIL)?;
    let row = desc.Width as usize * 4;
    let mut pixels = Vec::with_capacity(row * desc.Height as usize);
    unsafe {
        context.CopyResource(&staging, texture);
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
        for y in 0..desc.Height as usize {
            let start = map.pData.cast::<u8>().add(y * map.RowPitch as usize);
            pixels.extend_from_slice(std::slice::from_raw_parts(start, row));
        }
        context.Unmap(&staging, 0);
    }
    Ok((pixels, row as u32))
}

fn whole((w, h): (u32, u32)) -> RECT {
    RECT {
        left: 0,
        top: 0,
        right: w as i32,
        bottom: h as i32,
    }
}

/// Where a picture goes in one of another shape: whole and centred. The few
/// pixels that rounding to even sizes leaves over are filled, not left black.
fn fit(from: (u32, u32), to: (u32, u32)) -> RECT {
    let scale = |a: u32, b: u32, c: u32| (u64::from(a) * u64::from(b) / u64::from(c)) as u32;
    let (mut w, mut h) = to;
    if u64::from(from.0) * u64::from(to.1) > u64::from(from.1) * u64::from(to.0) {
        h = scale(to.0, from.1, from.0);
    } else {
        w = scale(to.1, from.0, from.1);
    }
    if to.0 - w <= to.0 / 50 && to.1 - h <= to.1 / 50 {
        (w, h) = to;
    }
    let (left, top) = ((to.0 - w) / 2, (to.1 - h) / 2);
    RECT {
        left: left as i32,
        top: top as i32,
        right: (left + w) as i32,
        bottom: (top + h) as i32,
    }
}

/// Draws the screen at the recorded size and keeps doing so when a game or the
/// display settings change the screen's own size.
pub struct Follower {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    to: (u32, u32),
    fps: u32,
    scaler: Scaler,
    from: (u32, u32),
}

impl Follower {
    pub fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        from: (u32, u32),
        to: (u32, u32),
        fps: u32,
    ) -> Result<Self> {
        Ok(Self {
            device: device.clone(),
            context: context.clone(),
            to,
            fps,
            scaler: Scaler::new(device, context, from, to, fps)?,
            from,
        })
    }

    pub fn draw(
        &mut self,
        source: &ID3D11Texture2D,
        target: &ID3D11Texture2D,
        slice: u32,
    ) -> Result<()> {
        let (_, (w, h)) = size_of(source);
        let from = (w & !1, h & !1);
        if from != self.from {
            tracing::info!(?from, to = ?self.to, "the screen changed size; scaling it");
            self.scaler = Scaler::new(&self.device, &self.context, from, self.to, self.fps)?;
            self.from = from;
        }
        self.scaler.draw(source, target, slice)
    }
}

/// The card's video processor, set up to turn the screen's BGRA into NV12 at
/// the recorded size.
pub struct Scaler {
    device: ID3D11VideoDevice,
    context: ID3D11VideoContext,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    input: Option<(usize, ID3D11VideoProcessorInputView)>,
    outputs: HashMap<(usize, u32), ID3D11VideoProcessorOutputView>,
}

// Used from one thread at a time, on a multithread protected device.
unsafe impl Send for Scaler {}

impl Scaler {
    pub fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        from: (u32, u32),
        to: (u32, u32),
        fps: u32,
    ) -> Result<Self> {
        Self::build(
            device,
            context,
            from,
            to,
            fit(from, to),
            fps,
            DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
        )
    }

    /// Only changes the size: BGRA in, BGRA out, into a plain texture.
    pub fn picture(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        from: (u32, u32),
        to: (u32, u32),
    ) -> Result<Self> {
        Self::build(
            device,
            context,
            from,
            to,
            whole(to),
            60,
            DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
        )
    }

    fn build(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        from: (u32, u32),
        to: (u32, u32),
        place: RECT,
        fps: u32,
        out: DXGI_COLOR_SPACE_TYPE,
    ) -> Result<Self> {
        let device: ID3D11VideoDevice = device.cast()?;
        let context: ID3D11VideoContext = context.cast()?;
        let rate = DXGI_RATIONAL {
            Numerator: fps,
            Denominator: 1,
        };
        let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: from.0,
            InputHeight: from.1,
            OutputFrameRate: rate,
            OutputWidth: to.0,
            OutputHeight: to.1,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        let enumerator = unsafe { device.CreateVideoProcessorEnumerator(&content)? };
        let processor = unsafe { device.CreateVideoProcessor(&enumerator, 0)? };
        let colours: ID3D11VideoContext1 = context.cast()?;
        unsafe {
            colours.VideoProcessorSetStreamColorSpace1(
                &processor,
                0,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            );
            colours.VideoProcessorSetOutputColorSpace1(&processor, out);
            // Drivers like to "improve" video. This is a screen, leave it be.
            context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            context.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&whole(from)));
            context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&place));
        }
        Ok(Self {
            device,
            context,
            enumerator,
            processor,
            input: None,
            outputs: HashMap::new(),
        })
    }

    pub fn draw(
        &mut self,
        source: &ID3D11Texture2D,
        target: &ID3D11Texture2D,
        slice: u32,
    ) -> Result<()> {
        let key = source.as_raw() as usize;
        if self.input.as_ref().is_none_or(|(k, _)| *k != key) {
            let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0,
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPIV {
                        MipSlice: 0,
                        ArraySlice: 0,
                    },
                },
            };
            let mut view = None;
            unsafe {
                self.device.CreateVideoProcessorInputView(
                    source,
                    &self.enumerator,
                    &desc,
                    Some(&mut view),
                )?;
            }
            self.input = Some((key, view.ok_or(E_FAIL)?));
        }
        let at = (target.as_raw() as usize, slice);
        if !self.outputs.contains_key(&at) {
            let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2DARRAY,
                Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                    Texture2DArray: D3D11_TEX2D_ARRAY_VPOV {
                        MipSlice: 0,
                        FirstArraySlice: slice,
                        ArraySize: 1,
                    },
                },
            };
            let mut view = None;
            unsafe {
                self.device.CreateVideoProcessorOutputView(
                    target,
                    &self.enumerator,
                    &desc,
                    Some(&mut view),
                )?;
            }
            self.outputs.insert(at, view.ok_or(E_FAIL)?);
        }
        let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: ManuallyDrop::new(self.input.as_ref().map(|(_, v)| v.clone())),
            ..Default::default()
        };
        let done = unsafe {
            self.context.VideoProcessorBlt(
                &self.processor,
                &self.outputs[&at],
                0,
                std::slice::from_ref(&stream),
            )
        };
        unsafe { ManuallyDrop::drop(&mut stream.pInputSurface) };
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDevice, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
        D3D11_SUBRESOURCE_DATA,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC,
    };

    #[test]
    fn another_shape_is_shown_whole_in_the_middle() {
        let edges = |r: RECT| (r.left, r.top, r.right, r.bottom);
        assert_eq!(edges(fit((1280, 960), (1920, 1080))), (240, 0, 1680, 1080));
        assert_eq!(edges(fit((1080, 1920), (1920, 1080))), (656, 0, 1263, 1080));
        assert_eq!(edges(fit((3440, 1440), (1920, 1080))), (0, 138, 1920, 941));
        for same_shape in [(1280, 720), (2560, 1440), (1920, 1080), (1366, 768)] {
            let to = (1920, 1080);
            assert_eq!(edges(fit(same_shape, to)), edges(whole(to)));
        }
        assert_eq!(
            edges(fit((2560, 1440), (852, 480))),
            edges(whole((852, 480)))
        );
    }

    fn card() -> Option<(ID3D11Device, ID3D11DeviceContext)> {
        let (mut device, mut context) = (None, None);
        let made = unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        };
        made.ok()?;
        Some((device?, context?))
    }

    fn green(device: &ID3D11Device, width: u32, height: u32) -> ID3D11Texture2D {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..Default::default()
        };
        let pixels: Vec<u8> = [10u8, 200, 90, 255].repeat((width * height) as usize);
        let data = D3D11_SUBRESOURCE_DATA {
            pSysMem: pixels.as_ptr().cast(),
            SysMemPitch: width * 4,
            SysMemSlicePitch: 0,
        };
        let mut texture = None;
        unsafe { device.CreateTexture2D(&desc, Some(&data), Some(&mut texture)) }.unwrap();
        texture.unwrap()
    }

    #[test]
    fn a_picture_that_changes_size_and_shape_still_fits_the_same_video() {
        let Some((device, context)) = card() else {
            return; // no graphics card here
        };
        let to = (640, 360);
        let big = spare_texture(&device, &size_of(&green(&device, 640, 360)).0).unwrap();
        for (from, bars) in [((640, 360), false), ((320, 240), true)] {
            let place = fit(from, to);
            let out = DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709;
            let Ok(mut scaler) = Scaler::build(&device, &context, from, to, place, 60, out) else {
                return; // a card without a video processor
            };
            scaler
                .draw(&green(&device, from.0, from.1), &big, 0)
                .unwrap();
            let (pixels, stride) = read_back(&device, &context, &big).unwrap();
            let shade = |x: usize| pixels[180 * stride as usize + x * 4 + 1];
            assert!(shade(320).abs_diff(200) <= 3);
            assert_eq!(shade(20) < 5, bars, "{}", shade(20));
        }
    }

    #[test]
    fn the_follower_takes_a_new_screen_size_without_a_restart() {
        let Some((device, context)) = card() else {
            return; // no graphics card here
        };
        let mut desc = size_of(&green(&device, 640, 360)).0;
        desc.Format = DXGI_FORMAT_NV12;
        desc.BindFlags = D3D11_BIND_RENDER_TARGET.0 as u32;
        let mut video = None;
        if unsafe { device.CreateTexture2D(&desc, None, Some(&mut video)) }.is_err() {
            return;
        }
        let video = video.unwrap();
        let Ok(mut f) = Follower::new(&device, &context, (640, 360), (640, 360), 60) else {
            return; // a card without a video processor
        };
        for size in [(640, 360), (320, 240), (1281, 721), (640, 360)] {
            f.draw(&green(&device, size.0, size.1), &video, 0).unwrap();
            assert_eq!(f.from, (size.0 & !1, size.1 & !1));
        }
    }

    #[test]
    fn a_smaller_picture_is_stretched_to_the_recorded_size() {
        let Some((device, context)) = card() else {
            return; // no graphics card here
        };
        let small = green(&device, 320, 240);
        let (desc, _) = size_of(&small);
        let wide = D3D11_TEXTURE2D_DESC {
            Width: 640,
            Height: 360,
            ..desc
        };
        let big = spare_texture(&device, &wide).unwrap();
        let Ok(mut scaler) = Scaler::picture(&device, &context, (320, 240), (640, 360)) else {
            return; // a card without a video processor
        };
        scaler.draw(&small, &big, 0).unwrap();
        let (out, stride) = read_back(&device, &context, &big).unwrap();
        for (x, y) in [(2, 2), (320, 180), (637, 357)] {
            let at = y * stride as usize + x * 4;
            for (c, want) in [10u8, 200, 90].into_iter().enumerate() {
                assert!(
                    out[at + c].abs_diff(want) <= 3,
                    "{x},{y}: {:?}",
                    &out[at..at + 4]
                );
            }
        }
    }
}
