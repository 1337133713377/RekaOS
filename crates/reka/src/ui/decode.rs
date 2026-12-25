//! Reads picture files, in any format that Windows knows.

use reka_core::image::Image;
use reka_core::Size;
use windows::core::{Error, Result};
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::Graphics::Gdi::{HBITMAP, HPALETTE};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmapSource, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapIgnoreAlpha, WICBitmapInterpolationModeFant,
    WICBitmapPaletteTypeCustom, WICBitmapUsePremultipliedAlpha, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::WindowsAndMessaging::HICON;

// Threads that call these functions must have initialized COM.

fn factory() -> Result<IWICImagingFactory> {
    // SAFETY: no preconditions.
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}

/// Reads a picture, made smaller if one of its sides is longer than `longest`.
pub fn decode(file: &[u8], longest: u32) -> Result<Image> {
    decode_with_size(file, longest).map(|(image, _)| image)
}

/// The same, with the size of the whole picture.
pub fn decode_with_size(file: &[u8], longest: u32) -> Result<(Image, Size)> {
    // SAFETY: `file` outlives the stream that reads it.
    unsafe {
        let factory = factory()?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromMemory(file)?;
        let decoder = factory.CreateDecoderFromStream(
            &stream,
            std::ptr::null(),
            WICDecodeMetadataCacheOnDemand,
        )?;
        let frame = decoder.GetFrame(0)?.into();
        let (mut w, mut h) = (0, 0);
        IWICBitmapSource::GetSize(&frame, &mut w, &mut h)?;
        Ok((read(&factory, &frame, longest)?, Size { w: w as i32, h: h as i32 }))
    }
}

/// Copies a bitmap whose pixels may be transparent, as the shell makes them.
pub fn from_bitmap(bitmap: HBITMAP) -> Result<Image> {
    // SAFETY: the pixels are copied.
    unsafe {
        let factory = factory()?;
        let copy = |alpha| {
            let source = factory.CreateBitmapFromHBITMAP(bitmap, HPALETTE::default(), alpha)?;
            read(&factory, &source.into(), u32::MAX)
        };
        let image = copy(WICBitmapUsePremultipliedAlpha)?;
        if image.pixels().chunks_exact(4).any(|pixel| pixel[3] != 0) {
            Ok(image)
        } else if image.pixels().iter().any(|part| *part != 0) {
            // Old programs draw icons without knowing about transparency.
            copy(WICBitmapIgnoreAlpha)
        } else {
            Err(Error::from_hresult(E_INVALIDARG))
        }
    }
}

pub fn from_icon(icon: HICON) -> Result<Image> {
    // SAFETY: the pixels are copied.
    unsafe {
        let factory = factory()?;
        read(&factory, &factory.CreateBitmapFromHICON(icon)?.into(), u32::MAX)
    }
}

fn read(factory: &IWICImagingFactory, source: &IWICBitmapSource, longest: u32) -> Result<Image> {
    let (mut w, mut h) = (0, 0);
    // SAFETY: every output is writable, and the buffer has the size that is announced.
    let pixels = unsafe {
        source.GetSize(&mut w, &mut h)?;
        let scale = (f64::from(longest) / f64::from(w.max(h).max(1))).min(1.0);
        (w, h) = (scaled(w, scale), scaled(h, scale));
        let scaler = factory.CreateBitmapScaler()?;
        scaler.Initialize(source, w, h, WICBitmapInterpolationModeFant)?;
        let converter = factory.CreateFormatConverter()?;
        converter.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let mut pixels = vec![0; w as usize * h as usize * 4];
        converter.CopyPixels(std::ptr::null(), w * 4, &mut pixels)?;
        pixels
    };
    let size = Size { w: w as i32, h: h as i32 };
    Image::new(size, pixels).ok_or_else(|| Error::from_hresult(E_INVALIDARG))
}

fn scaled(length: u32, scale: f64) -> u32 {
    ((f64::from(length) * scale).round() as u32).max(1)
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

    use super::*;

    #[test]
    fn pictures_can_be_read() {
        // SAFETY: first COM call of this thread.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let png = crate::ui::tray::largest_picture();
        let whole = decode(png, 1000).unwrap();
        assert_eq!(whole.size(), Size { w: 256, h: 256 });
        let (small, size) = decode_with_size(png, 64).unwrap();
        assert_eq!(size, whole.size());
        assert_eq!(small.size(), Size { w: 64, h: 64 });
        // Rounded corners, and tiles in vivid colors.
        assert_eq!(small.pixels()[..4], [0; 4]);
        assert!(small.vivid_color().is_some());
        assert!(decode(b"not a picture", 64).is_err());
    }
}
