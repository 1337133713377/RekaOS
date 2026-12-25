//! Texts: their fonts, one of which comes with Reka, and their size.

use std::cell::RefCell;
use std::collections::HashMap;

use windows::core::{w, IUnknown, Interface, Result, HSTRING, PCWSTR};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteFactory5, IDWriteFontCollection,
    IDWriteInMemoryFontFileLoader, IDWriteRenderingParams, IDWriteTextFormat, IDWriteTextLayout,
    IDWriteTextLayout1, DWRITE_FACTORY_TYPE_ISOLATED, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_BOLD,
    DWRITE_FONT_WEIGHT_LIGHT, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PIXEL_GEOMETRY_FLAT,
    DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC, DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Weight {
    Light,
    Normal,
    Medium,
    Bold,
    Heavy,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Font<'a> {
    pub family: &'a str,
    pub size: f32,
    pub weight: Weight,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// A line of text, measured and ready to be drawn.
pub struct Text {
    pub(super) layout: IDWriteTextLayout,
    pub width: f32,
    pub height: f32,
}

/// The font that Reka brings: the closest to the one of the Mac that everybody can use.
pub const OWN_FONT: &str = "Inter";
/// Its variant for large texts, and from which size on.
const LARGE_FONT: &str = "Inter Display";
const LARGE: f32 = 19.0;

const FONTS: [&[u8]; 9] = [
    include_bytes!("../../assets/fonts/Inter-Regular.ttf"),
    include_bytes!("../../assets/fonts/Inter-Medium.ttf"),
    include_bytes!("../../assets/fonts/Inter-SemiBold.ttf"),
    include_bytes!("../../assets/fonts/Inter-Bold.ttf"),
    include_bytes!("../../assets/fonts/InterDisplay-Light.ttf"),
    include_bytes!("../../assets/fonts/InterDisplay-Regular.ttf"),
    include_bytes!("../../assets/fonts/InterDisplay-Medium.ttf"),
    include_bytes!("../../assets/fonts/InterDisplay-SemiBold.ttf"),
    include_bytes!("../../assets/fonts/InterDisplay-Bold.ttf"),
];

/// Those fonts, for as long as something is written with them.
struct Own {
    factory: IDWriteFactory5,
    loader: IDWriteInMemoryFontFileLoader,
    fonts: IDWriteFontCollection,
}

impl Own {
    /// Fails before Windows 10 1703.
    fn load(factory: &IDWriteFactory) -> Result<Self> {
        let factory: IDWriteFactory5 = factory.cast()?;
        // SAFETY: the files are a part of the program, so they never go away.
        unsafe {
            let loader = factory.CreateInMemoryFontFileLoader()?;
            factory.RegisterFontFileLoader(&loader)?;
            let load = || {
                let builder = factory.CreateFontSetBuilder()?;
                for font in FONTS {
                    let (data, size) = (font.as_ptr().cast(), font.len() as u32);
                    let file =
                        loader.CreateInMemoryFontFileReference(&factory, data, size, None)?;
                    builder.AddFontFile(&file)?;
                }
                factory.CreateFontCollectionFromFontSet(&builder.CreateFontSet()?)?.cast()
            };
            match load() {
                Ok(fonts) => Ok(Self { factory, loader, fonts }),
                Err(e) => {
                    let _ = factory.UnregisterFontFileLoader(&loader);
                    Err(e)
                }
            }
        }
    }
}

impl Drop for Own {
    fn drop(&mut self) {
        // SAFETY: registered when it was made.
        let _ = unsafe { self.factory.UnregisterFontFileLoader(&self.loader) };
    }
}

/// What texts need.
pub struct Writer {
    factory: IDWriteFactory,
    own: Option<Own>,
    icons: PCWSTR,
    /// By family, size in hundredths, and weight.
    formats: RefCell<HashMap<(String, u32, Weight), IDWriteTextFormat>>,
}

impl Writer {
    pub fn new() -> Result<Self> {
        // Each thread has its own one, with its own fonts: nothing is shared.
        // SAFETY: no preconditions.
        let factory: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_ISOLATED)? };
        // Windows 11, then Windows 10. The characters are the same.
        let fluent = w!("Segoe Fluent Icons");
        let icons = if has_font(&factory, fluent) { fluent } else { w!("Segoe MDL2 Assets") };
        let own = Own::load(&factory).inspect_err(|e| log::warn!("not the usual font: {e}")).ok();
        Ok(Self { factory, own, icons, formats: RefCell::default() })
    }

    fn create_format(
        &self,
        family: &HSTRING,
        fonts: Option<&IDWriteFontCollection>,
        size: f32,
        weight: DWRITE_FONT_WEIGHT,
    ) -> Result<IDWriteTextFormat> {
        // SAFETY: strings are null-terminated. An unknown family is replaced by the
        // system, as missing characters are.
        unsafe {
            let format = self.factory.CreateTextFormat(
                family,
                fonts,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!(""),
            )?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            let ellipsis = self.factory.CreateEllipsisTrimmingSign(&format)?;
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                ..Default::default()
            };
            format.SetTrimming(&trimming, &ellipsis)?;
            Ok(format)
        }
    }

    /// Letters a little stronger than those of Windows, and smooth in both directions.
    pub fn rendering(&self) -> Result<IDWriteRenderingParams> {
        let mode = DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC;
        let geometry = DWRITE_PIXEL_GEOMETRY_FLAT;
        // SAFETY: no preconditions.
        unsafe { self.factory.CreateCustomRenderingParams(1.6, 0.9, 0.0, geometry, mode) }
    }

    /// An empty family stands for the icon font of Windows.
    pub fn text(&self, text: &str, font: Font) -> Result<Text> {
        const UNLIMITED: f32 = 100_000.0;
        let format = self.format(font.family, font.size, font.weight)?;
        let text: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: no preconditions.
        let layout =
            unsafe { self.factory.CreateTextLayout(&text, &format, UNLIMITED, UNLIMITED)? };
        measured(layout)
    }

    fn format(&self, family: &str, size: f32, weight: Weight) -> Result<IDWriteTextFormat> {
        let key = (family.to_owned(), (size * 100.0).round() as u32, weight);
        if let Some(format) = self.formats.borrow().get(&key) {
            return Ok(format.clone());
        }
        let weight = match weight {
            Weight::Light => DWRITE_FONT_WEIGHT_LIGHT,
            Weight::Normal => DWRITE_FONT_WEIGHT_NORMAL,
            Weight::Medium => DWRITE_FONT_WEIGHT_MEDIUM,
            Weight::Bold => DWRITE_FONT_WEIGHT_SEMI_BOLD,
            Weight::Heavy => DWRITE_FONT_WEIGHT_BOLD,
        };
        let format = if family.is_empty() {
            // SAFETY: a constant.
            let icons = HSTRING::from_wide(unsafe { self.icons.as_wide() });
            self.create_format(&icons, None, size, weight)?
        } else {
            let own = self.own.as_ref().filter(|_| family.eq_ignore_ascii_case(OWN_FONT));
            let family = if own.is_some() && size >= LARGE { LARGE_FONT } else { family };
            let fonts = own.map(|own| &own.fonts);
            self.create_format(&HSTRING::from(family), fonts, size, weight)?
        };
        self.formats.borrow_mut().insert(key, format.clone());
        Ok(format)
    }
}

fn measured(layout: IDWriteTextLayout) -> Result<Text> {
    let mut metrics = DWRITE_TEXT_METRICS::default();
    // SAFETY: `metrics` is writable.
    unsafe { layout.GetMetrics(&mut metrics)? };
    // Rounded up, or rounding errors would cut texts that fit.
    let width = metrics.widthIncludingTrailingWhitespace.ceil() + 1.0;
    Ok(Text { layout, width, height: metrics.height })
}

impl Text {
    /// Brings the letters closer, or further with a positive number, in logical pixels.
    pub fn spaced(self, by: f32) -> Self {
        let range = DWRITE_TEXT_RANGE { startPosition: 0, length: u32::MAX };
        // SAFETY: no preconditions.
        let done = self
            .layout
            .cast::<IDWriteTextLayout1>()
            .and_then(|layout| unsafe { layout.SetCharacterSpacing(0.0, by, 0.0, range) });
        match done.and_then(|()| measured(self.layout.clone())) {
            Ok(text) => text,
            Err(_) => self,
        }
    }

    /// Draws a part of it with a brush, given in characters of its UTF-16 form.
    pub(super) fn color(&self, start: u32, length: u32, brush: &IUnknown) -> Result<()> {
        let range = DWRITE_TEXT_RANGE { startPosition: start, length };
        // SAFETY: the text keeps the brush alive.
        unsafe { self.layout.SetDrawingEffect(brush, range) }
    }
}

fn has_font(write: &IDWriteFactory, name: PCWSTR) -> bool {
    let mut fonts = None;
    let (mut index, mut exists) = Default::default();
    // SAFETY: the name is null-terminated, and every output is writable.
    unsafe {
        write.GetSystemFontCollection(&mut fonts, false).is_ok()
            && fonts.is_some_and(|f| f.FindFamilyName(name, &mut index, &mut exists).is_ok())
            && exists.as_bool()
    }
}
