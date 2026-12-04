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

/// The pixels of a BGRA texture and the bytes in each row.
pub fn read_back(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    texture: &ID3D11Texture2D,
) -> Result<(Vec<u8>, u32)> {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { texture.GetDesc(&mut desc) };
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
            60,
            DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
        )
    }

    fn build(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        from: (u32, u32),
        to: (u32, u32),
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
        let rect = |(w, h): (u32, u32)| RECT {
            left: 0,
            top: 0,
            right: w as i32,
            bottom: h as i32,
        };
        unsafe {
            colours.VideoProcessorSetStreamColorSpace1(
                &processor,
                0,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            );
            colours.VideoProcessorSetOutputColorSpace1(&processor, out);
            // Drivers like to "improve" video. This is a screen, leave it be.
            context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            context.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&rect(from)));
            context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&rect(to)));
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
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

    #[test]
    fn a_smaller_picture_is_stretched_to_the_recorded_size() {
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
        let (Ok(()), Some(device), Some(context)) = (made, device, context) else {
            return; // no graphics card here
        };
        let desc = D3D11_TEXTURE2D_DESC {
            Width: 320,
            Height: 240,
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
        let pixels: Vec<u8> = [10u8, 200, 90, 255].repeat(320 * 240);
        let data = D3D11_SUBRESOURCE_DATA {
            pSysMem: pixels.as_ptr().cast(),
            SysMemPitch: 320 * 4,
            SysMemSlicePitch: 0,
        };
        let mut small = None;
        unsafe { device.CreateTexture2D(&desc, Some(&data), Some(&mut small)) }.unwrap();
        let small = small.unwrap();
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
