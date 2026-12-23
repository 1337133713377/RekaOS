//! Reads picture files, in any format that Windows knows.

use reka_core::image::Image;
use reka_core::Size;
use windows::core::{Error, Result};
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

/// Reads a picture, made smaller if one of its sides is longer than `longest`. This
/// thread must have initialized COM.
pub fn decode(file: &[u8], longest: u32) -> Result<Image> {
    let (mut w, mut h) = (0, 0);
    // SAFETY: `file` outlives the stream that reads it, every output is writable, and
    // the buffer has the size that is announced.
    let pixels = unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromMemory(file)?;
        let decoder = factory.CreateDecoderFromStream(
            &stream,
            std::ptr::null(),
            WICDecodeMetadataCacheOnDemand,
        )?;
        let frame = decoder.GetFrame(0)?;
        frame.GetSize(&mut w, &mut h)?;
        let scale = (f64::from(longest) / f64::from(w.max(h).max(1))).min(1.0);
        (w, h) = (scaled(w, scale), scaled(h, scale));
        let scaler = factory.CreateBitmapScaler()?;
        scaler.Initialize(&frame, w, h, WICBitmapInterpolationModeFant)?;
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
        let small = decode(png, 64).unwrap();
        assert_eq!(small.size(), Size { w: 64, h: 64 });
        // Rounded corners, and tiles in vivid colors.
        assert_eq!(small.pixels()[..4], [0; 4]);
        assert!(small.vivid_color().is_some());
        assert!(decode(b"not a picture", 64).is_err());
    }
}
