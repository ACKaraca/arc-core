//! The paper rule of pen resolution: a pen equal to the paper color plots in the contrasting
//! extreme unless the style table set the color.

#![allow(clippy::unwrap_used, clippy::float_cmp, reason = "test code")]

mod support;

use arc_base::Color;
use arc_doc::{ColorSource, ColorValue};
use arc_draft::plot_style::{Appearance, PlotStyleTable, resolve_pen_on_paper};
use serde_json::json;
use support::Fixture;

fn pen_color(
    table: Option<&PlotStyleTable>,
    rgba: Color,
    index: Option<u8>,
    paper: Color,
) -> Color {
    let value = ColorValue {
        rgba,
        source: index.map(ColorSource::Indexed),
    };
    let appearance = Appearance {
        color: &value,
        lineweight: None,
        linetype: None,
        transparency: 0.0,
        style_name: None,
    };
    resolve_pen_on_paper(table, &appearance, paper).color
}

#[test]
fn paper_colored_pens_take_the_contrasting_extreme() {
    let black = Color::new(0.0, 0.0, 0.0, 1.0);
    assert_eq!(pen_color(None, Color::WHITE, None, Color::WHITE), black);
    // Within the tolerance counts as equal; outside does not.
    let near = Color::new(0.997, 1.0, 1.0, 1.0);
    assert_eq!(pen_color(None, near, None, Color::WHITE), black);
    let far = Color::new(0.98, 1.0, 1.0, 1.0);
    assert_eq!(pen_color(None, far, None, Color::WHITE), far);
    // Black paper gets white ink; other colors are untouched.
    assert_eq!(pen_color(None, black, None, black), Color::WHITE);
    let red = Color::new(1.0, 0.0, 0.0, 1.0);
    assert_eq!(pen_color(None, red, None, Color::WHITE), red);
    // The alpha survives.
    let half = Color::new(1.0, 1.0, 1.0, 0.5);
    assert_eq!(pen_color(None, half, None, Color::WHITE).a, 0.5);
}

#[test]
fn an_explicit_style_color_is_kept_even_when_it_equals_the_paper() {
    let mut f = Fixture::new();
    let id = f.create(
        "core.draft.plot_style_table.create",
        json!({"name": "t", "kind": "color_mapped",
               "styles": [{"index": 7, "color": [1.0, 1.0, 1.0, 1.0]}]}),
    );
    let table = PlotStyleTable::from_values(&f.values(id));
    // Index 7 has the explicit white; index 8 has no style and falls under the rule.
    assert_eq!(
        pen_color(Some(&table), Color::WHITE, Some(7), Color::WHITE),
        Color::WHITE
    );
    assert_eq!(
        pen_color(Some(&table), Color::WHITE, Some(8), Color::WHITE),
        Color::new(0.0, 0.0, 0.0, 1.0)
    );
}

mod ink {
    use arc_base::Color;
    use arc_doc::ColorValue;
    use arc_draft::plot_style::{Appearance, InkMapping, ink_color, resolve_pen_on_paper_inked};

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 2e-3
    }

    #[test]
    fn invert_lightness_swaps_extremes_keeps_grays_gray_and_alpha() {
        let m = InkMapping::InvertLightness;
        let white = ink_color(Color::new(1.0, 1.0, 1.0, 0.5), m);
        assert!(near(white.r, 0.0) && near(white.g, 0.0) && near(white.b, 0.0) && white.a == 0.5);
        let black = ink_color(Color::BLACK, m);
        assert!(near(black.r, 1.0) && near(black.g, 1.0) && near(black.b, 1.0));
        let gray = ink_color(Color::new(0.02, 0.02, 0.02, 1.0), m);
        assert!(near(gray.r, gray.g) && near(gray.g, gray.b) && gray.r > 0.3);
        let c = Color::new(0.3, 0.4, 0.5, 1.0);
        assert_eq!(ink_color(c, InkMapping::Identity), c);
    }

    #[test]
    fn invert_lightness_keeps_the_hue_and_stays_in_gamut() {
        let m = InkMapping::InvertLightness;
        // A saturated yellow on a dark screen becomes a dark, still yellowish ink.
        let ink = ink_color(Color::new(1.0, 0.9, 0.0, 1.0), m);
        for c in [ink.r, ink.g, ink.b] {
            assert!((0.0..=1.0).contains(&c));
        }
        assert!(ink.r + ink.g < 1.0, "dark");
        assert!(ink.r > ink.b && ink.g > ink.b, "hue kept: yellow, not blue");
        // Applying it twice is nearly the identity for a color well inside the gamut.
        let c = Color::new(0.2, 0.3, 0.4, 1.0);
        let back = ink_color(ink_color(c, m), m);
        assert!(near(back.r, c.r) && near(back.g, c.g) && near(back.b, c.b));
    }

    #[test]
    fn the_pen_maps_the_objects_color_before_the_paper_rule() {
        let value = ColorValue {
            rgba: Color::WHITE,
            source: None,
        };
        let appearance = Appearance {
            color: &value,
            lineweight: None,
            linetype: None,
            transparency: 0.0,
            style_name: None,
        };
        let pen = |ink| resolve_pen_on_paper_inked(None, &appearance, Color::WHITE, ink).color;
        // White on white paper is already made black by the paper rule; the mapping agrees.
        let mapped = pen(InkMapping::InvertLightness);
        assert!(near(mapped.r, 0.0) && near(mapped.g, 0.0));
        // On black paper the mapped (black) pen equals the paper and flips to white.
        let on_black = resolve_pen_on_paper_inked(
            None,
            &appearance,
            Color::BLACK,
            InkMapping::InvertLightness,
        )
        .color;
        assert!(near(on_black.r, 1.0));
    }
}
