//! The bundled interface fonts: a sans family in Regular and SemiBold and a monospaced companion,
//! under the SIL Open Font License 1.1 (`fonts/IBMPlex-OFL.txt`). They cover Latin with Turkish
//! and Cyrillic; their figures all have one width, so numbers align in columns.
//!
//! [`install`] sets them up in a context, with a font of the system behind them for the
//! characters they lack. Hierarchy comes from weight: [`semibold`] is the family of titles.

use std::sync::Arc;

use egui::{FontData, FontDefinitions, FontFamily, RichText};

const REGULAR: &[u8] = include_bytes!("../fonts/IBMPlexSans-Regular.ttf");
const SEMIBOLD: &[u8] = include_bytes!("../fonts/IBMPlexSans-SemiBold.ttf");
const MONO: &[u8] = include_bytes!("../fonts/IBMPlexMono-Regular.ttf");

/// The family of the semibold weight. A context that never saw [`install`] has no such family
/// and shows none of its text.
#[must_use]
pub fn semibold() -> FontFamily {
    FontFamily::Name("arc-semibold".into())
}

/// `text` at the body size in the semibold weight: titles of panels, sections and columns.
#[must_use]
pub fn title(text: impl Into<String>) -> RichText {
    RichText::new(text).family(semibold())
}

/// Sets the bundled fonts as the fonts of `ctx`; `system`, the bytes of a font file, draws the
/// characters they lack.
pub fn install(ctx: &egui::Context, system: Option<Vec<u8>>) {
    let mut fonts = FontDefinitions::empty();
    let mut add = |name: &str, data: FontData| {
        fonts.font_data.insert(name.into(), Arc::new(data));
    };
    add("regular", FontData::from_static(REGULAR));
    add("semibold", FontData::from_static(SEMIBOLD));
    add("mono", FontData::from_static(MONO));
    let fallback = system.map(|bytes| {
        add("system", FontData::from_owned(bytes));
        "system"
    });
    for (family, chain) in [
        (FontFamily::Proportional, ["regular", "mono"]),
        (semibold(), ["semibold", "regular"]),
        (FontFamily::Monospace, ["mono", "regular"]),
    ] {
        let names = chain.into_iter().chain(fallback).map(String::from);
        fonts.families.insert(family, names.collect());
    }
    ctx.set_fonts(fonts);
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::FontId;

    #[test]
    fn figures_have_one_width_and_turkish_is_covered() {
        let ctx = egui::Context::default();
        install(&ctx, None);
        let mut full = ctx.run_ui(egui::RawInput::default(), |ui| {
            for family in [FontFamily::Proportional, semibold(), FontFamily::Monospace] {
                let id = FontId::new(13.0, family);
                ui.fonts_mut(|f| {
                    let zero = f.glyph_width(&id, '0');
                    assert!(zero > 0.0);
                    for digit in '1'..='9' {
                        assert!((f.glyph_width(&id, digit) - zero).abs() < 1e-4);
                    }
                    assert!(f.has_glyphs(&id, "ğĞüÜşŞıİöÖçÇâîû²³°×"));
                });
            }
        });
        full.textures_delta.clear();
    }
}
