//! The installed font families, for the font pickers in both windows (the
//! preview's `S` modal and the editor's settings modal). Served as JSON by the
//! `/system-fonts` arm of each window's `app://` protocol handler.
//!
//! DirectWrite, deliberately — not GDI's `EnumFontFamiliesExW`. This is the
//! collection Chromium itself resolves a CSS `font-family` against, so every
//! name listed here is one the webview can match. GDI splits a family into
//! four-face groups ("Yu Gothic UI Semibold" as a family of its own) and adds
//! `@`-prefixed vertical twins. The web's own `queryLocalFonts()` is out too: it
//! needs a permission prompt.

#![cfg(windows)]

use std::sync::{Once, OnceLock};

use serde::Serialize;
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::BOOL;
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteFont, IDWriteFontFace, IDWriteFontFamily,
    IDWriteLocalizedStrings, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_SIMULATIONS_NONE,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_GLYPH_METRICS,
};

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct FontFamily {
    /// The en-US family name: the value that is persisted and put into CSS.
    pub name: String,
    /// The ja-JP family name, only when it differs. Display only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ja: Option<String>,
    /// Designed for Japanese text, not merely able to show kana.
    pub japanese: bool,
    /// Latin glyphs share one advance width.
    pub mono: bool,
    /// The CSS weights the family really has a face for, ascending.
    pub weights: Vec<i32>,
    /// Has a designed italic or oblique; without one the webview slants the upright.
    pub italic: bool,
}

/// The `/system-fonts` body, or `None` while it is still being built.
///
/// ⚠ Never enumerate on the caller's thread: the protocol handler runs on the UI
/// thread, and a first pass opens every font file (about 1 s for 111 families).
/// The first call starts a worker and the page asks again until it gets a list.
/// The result is kept for the life of the process; a failure yields `[]`, which
/// leaves each picker with its built-in choices.
pub fn json() -> Option<&'static [u8]> {
    static LIST: OnceLock<Vec<u8>> = OnceLock::new();
    static WORKER: Once = Once::new();
    WORKER.call_once(|| {
        std::thread::spawn(|| {
            let start = std::time::Instant::now();
            let list = enumerate().unwrap_or_else(|e| {
                crate::dbg_log_write(&format!("[fonts] enumeration failed: {}", e));
                Vec::new()
            });
            crate::dbg_log_write(&format!(
                "[fonts] {} families in {} ms",
                list.len(),
                start.elapsed().as_millis()
            ));
            let _ = LIST.set(serde_json::to_vec(&list).unwrap_or_else(|_| b"[]".to_vec()));
        });
    });
    LIST.get().map(|v| v.as_slice())
}

fn enumerate() -> windows::core::Result<Vec<FontFamily>> {
    let mut out = Vec::new();
    unsafe {
        let factory: IDWriteFactory =
            DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED, &IDWriteFactory::IID)?.cast()?;
        let mut collection = None;
        factory.GetSystemFontCollection(&mut collection, false)?;
        let Some(collection) = collection else { return Ok(out) };
        for i in 0..collection.GetFontFamilyCount() {
            // One unreadable family must not cost the reader the whole list.
            let Ok(family) = collection.GetFontFamily(i) else { continue };
            let Ok(names) = family.GetFamilyNames() else { continue };
            let Some(name) = localized(&names, "en-us").or_else(|| string_at(&names, 0)) else {
                continue;
            };
            let Ok(font) = family.GetFirstMatchingFont(
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
            ) else {
                continue;
            };
            // Symbol / icon fonts cannot set text.
            if font.IsSymbolFont().as_bool() || !has(&font, 'a') {
                continue;
            }
            let ja = localized(&names, "ja-jp").filter(|j| *j != name);
            let Ok(face) = font.CreateFontFace() else { continue };
            let (weights, italic) = faces(&family, &font);
            out.push(FontFamily {
                weights,
                italic,
                japanese: has(&font, 'あ') && declares_jis(&face),
                mono: is_mono(&face),
                name,
                ja,
            });
        }
    }
    out.sort_by_key(|f| f.name.to_lowercase());
    Ok(out)
}

/// The family's own weights, and whether it has a slanted design. ⚠ DirectWrite
/// also lists faces it would synthesize (a bold or an oblique for every family);
/// those are skipped. So are the other widths of a family such as Bahnschrift: the
/// pickers set no `font-stretch`, so a weight that exists only condensed would
/// never be shown.
unsafe fn faces(family: &IDWriteFontFamily, regular: &IDWriteFont) -> (Vec<i32>, bool) {
    let stretch = regular.GetStretch();
    let mut weights = vec![regular.GetWeight().0];
    let mut italic = false;
    for i in 0..family.GetFontCount() {
        let Ok(font) = family.GetFont(i) else { continue };
        if font.GetSimulations() != DWRITE_FONT_SIMULATIONS_NONE || font.GetStretch() != stretch {
            continue;
        }
        weights.push(font.GetWeight().0);
        italic |= font.GetStyle() != DWRITE_FONT_STYLE_NORMAL;
    }
    weights.sort_unstable();
    weights.dedup();
    (weights, italic)
}

unsafe fn has(font: &IDWriteFont, c: char) -> bool {
    font.HasCharacter(c as u32).map(|b| b.as_bool()).unwrap_or(false)
}

/// The OS/2 table's JIS code-page bit (ulCodePageRange1, bit 17). Kana alone does
/// not make a Japanese font: SimSun, Microsoft YaHei and Malgun Gothic all have
/// them.
unsafe fn declares_jis(face: &IDWriteFontFace) -> bool {
    const OS2: u32 = u32::from_le_bytes(*b"OS/2");
    const CODE_PAGE_RANGE_1: usize = 78;
    let (mut data, mut size, mut ctx) = (std::ptr::null_mut(), 0u32, std::ptr::null_mut());
    let mut exists = BOOL(0);
    if face.TryGetFontTable(OS2, &mut data, &mut size, &mut ctx, &mut exists).is_err()
        || !exists.as_bool()
    {
        return false;
    }
    let mut jis = false;
    if !data.is_null() && size as usize >= CODE_PAGE_RANGE_1 + 4 {
        let bytes = std::slice::from_raw_parts(data as *const u8, size as usize);
        let b = &bytes[CODE_PAGE_RANGE_1..CODE_PAGE_RANGE_1 + 4];
        jis = u32::from_be_bytes([b[0], b[1], b[2], b[3]]) & (1 << 17) != 0;
    }
    face.ReleaseFontTable(ctx);
    jis
}

/// Measured from the glyphs rather than read from the font's own fixed-pitch
/// flag, which Japanese half/full-width fonts do not set consistently.
unsafe fn is_mono(face: &IDWriteFontFace) -> bool {
    let chars = ['i' as u32, 'W' as u32, '.' as u32, '0' as u32];
    let mut glyphs = [0u16; 4];
    if face.GetGlyphIndices(chars.as_ptr(), 4, glyphs.as_mut_ptr()).is_err() {
        return false;
    }
    let mut m = [DWRITE_GLYPH_METRICS::default(); 4];
    if face.GetDesignGlyphMetrics(glyphs.as_ptr(), 4, m.as_mut_ptr(), false).is_err() {
        return false;
    }
    !glyphs.contains(&0) && m.iter().all(|g| g.advanceWidth == m[0].advanceWidth)
}

unsafe fn localized(names: &IDWriteLocalizedStrings, locale: &str) -> Option<String> {
    let wide: Vec<u16> = locale.encode_utf16().chain(std::iter::once(0)).collect();
    let mut index = 0u32;
    let mut exists = BOOL(0);
    names.FindLocaleName(PCWSTR(wide.as_ptr()), &mut index, &mut exists).ok()?;
    if exists.as_bool() { string_at(names, index) } else { None }
}

unsafe fn string_at(names: &IDWriteLocalizedStrings, index: u32) -> Option<String> {
    let len = names.GetStringLength(index).ok()? as usize;
    let mut buf = vec![0u16; len + 1];
    names.GetString(index, &mut buf).ok()?;
    let s = String::from_utf16_lossy(&buf[..len]);
    if s.trim().is_empty() { None } else { Some(s) }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Consolas and Segoe UI ship with every supported Windows.
    #[test]
    fn system_fonts_are_listed_and_classified() {
        let start = std::time::Instant::now();
        let list = enumerate().expect("DirectWrite enumeration");
        println!("{} families in {} ms", list.len(), start.elapsed().as_millis());
        for f in &list {
            println!("{:?}", f);
        }
        let find = |n: &str| list.iter().find(|f| f.name == n);
        assert!(find("Consolas").expect("Consolas").mono);
        assert!(!find("Segoe UI").expect("Segoe UI").mono);
        assert!(!find("Consolas").unwrap().japanese);
        let consolas = find("Consolas").unwrap();
        assert_eq!((consolas.weights.as_slice(), consolas.italic), (&[400, 700][..], true));
        assert!(find("Segoe UI").unwrap().weights.contains(&300));
        // One upright face: a synthesized bold or oblique must not be reported.
        let impact = find("Impact").expect("Impact");
        assert_eq!((impact.weights.as_slice(), impact.italic), (&[400][..], false));
        assert!(list.iter().all(|f| f.weights.iter().all(|w| (1..=1000).contains(w))));
        // Optional Windows features, so only checked where installed.
        for (name, japanese) in [("MS Gothic", true), ("Yu Gothic UI", true),
                                 ("SimSun", false), ("Malgun Gothic", false)] {
            if let Some(f) = find(name) {
                assert_eq!(f.japanese, japanese, "{}", name);
            }
        }
        assert!(find("Wingdings").is_none(), "symbol fonts are filtered");
        assert!(list.iter().all(|f| !f.name.starts_with('@')));
        let mut names: Vec<_> = list.iter().map(|f| &f.name).collect();
        names.dedup();
        assert_eq!(names.len(), list.len(), "no duplicate families");
    }
}
