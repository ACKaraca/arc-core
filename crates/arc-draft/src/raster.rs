//! Raster output of plot streams (CORE-DRAFT-032), behind the feature `raster`.
//!
//! [`render`] draws a [`PlotStream`] with anti-aliasing at a requested resolution onto an
//! opaque page in the paper color; [`Raster::png`] encodes the pixels. The rules are stated in
//! the crate specification, section "Plotting as implemented".
//!
//! - One pixel is `25.4 / dpi` millimeters; the image is the page rounded up to whole pixels,
//!   with the page's lower left corner at the lower left of the image.
//! - Curves are flattened with a chord tolerance of a tenth of a pixel.
//! - A pen is `width · dpi / 25.4` pixels wide, at least one pixel, with the pen's end and join
//!   styles; each drawn piece of a dashed stroke is its own subpath, so dash and gap lengths are
//!   those of the stream.
//! - Masks paint the paper color. Everything is clipped to the plotted area and, for viewport
//!   content, to the viewport's clip region.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "pixel coordinates are narrowed to f32 and sizes are checked first"
)]

use arc_base::bitmap::Bitmap;
use arc_base::math::Vector2;
use arc_base::{Color, Error, Result};
use arc_geom::flatten::CurveFlatten;
use arc_geom::{Curve2, Polyline2, Region};
use tiny_skia::{
    FillRule, FilterQuality, IntSize, LineCap, LineJoin, Mask, Paint, Path, PathBuilder, Pattern,
    Pixmap, SpreadMode, Stroke, Transform,
};

use crate::clip::Piece;
use crate::error::codes;
use crate::image::Placed;
use crate::plot::{Item, ItemKind, PlotStream};
use crate::plot_style::{EndStyle, JoinStyle, Pen};

/// The options of rasterization.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RasterOptions {
    /// Pixels per inch, from 1 to 10000.
    pub dpi: f64,
    /// The most pixels of the image.
    pub max_pixels: u64,
}

impl Default for RasterOptions {
    fn default() -> Self {
        Self {
            dpi: 300.0,
            max_pixels: 400_000_000,
        }
    }
}

/// The most vertices of one flattened curve.
const MAX_VERTICES: usize = 1_000_000;
/// The chord tolerance in pixels.
const CHORD_PIXELS: f64 = 0.1;
/// The turning angle tolerance of flattening in radians.
const ANGLE: f64 = std::f64::consts::PI / 12.0;

/// A rendered page: opaque RGBA pixels, row 0 at the top of the page.
#[derive(Debug, Clone, PartialEq)]
pub struct Raster {
    /// The width in pixels.
    pub width: u32,
    /// The height in pixels.
    pub height: u32,
    /// The pixels, 4 bytes each (sRGB, alpha 255), `width · height` of them.
    pub rgba: Vec<u8>,
    /// The number of items that were not drawn: glyph runs (outline glyphs are not rasterized
    /// by this part) and curves that could not be flattened.
    pub skipped: usize,
    /// The resolution the image was rendered at, in pixels per inch; written to TIFF tags.
    pub dpi: f64,
}

impl Raster {
    /// The pixel at column `x` and row `y` (row 0 at the top), if inside the image.
    #[must_use]
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let at = (usize::try_from(y).ok()? * usize::try_from(self.width).ok()?
            + usize::try_from(x).ok()?)
            * 4;
        self.rgba.get(at..at + 4)?.try_into().ok()
    }

    /// The PNG bytes of the image.
    ///
    /// # Errors
    ///
    /// `draft.raster.encode_failed`.
    pub fn png(&self) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        let encoder = image::codecs::png::PngEncoder::new(&mut bytes);
        image::ImageEncoder::write_image(
            encoder,
            &self.rgba,
            self.width,
            self.height,
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|e| {
            Error::new(codes::RASTER_ENCODE_FAILED).with_detail("reason", e.to_string())
        })?;
        Ok(bytes)
    }

    /// The TIFF bytes of the image: an uncompressed baseline RGB file, little-endian, with one
    /// strip, and the resolution tags of [`Raster::dpi`] in inches.
    ///
    /// Alpha is dropped: every pixel of a rendered page is opaque. Classic TIFF addresses the
    /// file with 32-bit offsets, so an image whose file would exceed `u32::MAX` bytes is refused.
    ///
    /// # Errors
    ///
    /// `draft.raster.too_large` when the file would not fit a classic TIFF (argument `limit`:
    /// the most pixels such a file holds); `draft.raster.invalid` when the pixels or the
    /// resolution do not match the image.
    pub fn tiff(&self) -> Result<Vec<u8>> {
        tiff::encode(self)
    }
}

/// The classic TIFF writer and the sizes it checks.
mod tiff {
    use super::{Raster, invalid};
    use arc_base::{Error, Result};

    use crate::error::codes;

    const HEADER: u64 = 8;
    /// The number of entries of the image file directory the writer emits.
    const ENTRIES: u64 = 13;
    /// The bytes of the out-of-line BitsPerSample values: three shorts.
    const BITS: u64 = 6;
    /// The bytes of one rational.
    const RATIONAL: u64 = 8;
    /// The bytes of a file besides its pixels: the header, the padding byte that aligns the
    /// BitsPerSample values, those values, the two resolutions, the directory and its end.
    const FIXED: u64 = HEADER + 1 + BITS + 2 * RATIONAL + 2 + ENTRIES * 12 + 4;

    /// The most pixels a classic file holds: three bytes per pixel within the 32-bit offsets
    /// that remain after the fixed bytes.
    fn max_pixels() -> u64 {
        (u64::from(u32::MAX) - FIXED) / 3
    }

    /// Byte size of the file for `pixels`, with the offsets of its parts, or `None` when a
    /// size overflows `u64` or the file would not fit a classic TIFF.
    struct Layout {
        strip: u64,
        bits: u64,
        x_resolution: u64,
        y_resolution: u64,
        directory: u64,
        end: u64,
    }

    fn align2(at: u64) -> Option<u64> {
        at.checked_add(1).map(|n| n & !1)
    }

    fn layout(data: u64) -> Option<Layout> {
        let strip = HEADER;
        let bits = align2(strip.checked_add(data)?)?;
        let x_resolution = bits.checked_add(BITS)?;
        let y_resolution = x_resolution.checked_add(RATIONAL)?;
        let directory = y_resolution.checked_add(RATIONAL)?;
        // Count, entries and the offset of the next directory (absent).
        let end = directory.checked_add(2 + ENTRIES * 12 + 4)?;
        (end <= u64::from(u32::MAX)).then_some(Layout {
            strip,
            bits,
            x_resolution,
            y_resolution,
            directory,
            end,
        })
    }

    /// The TIFF rational of `dpi`: thousandths of a pixel per inch.
    fn rational(dpi: f64) -> Result<(u32, u32)> {
        let n = (dpi * 1000.0).round();
        if !(dpi.is_finite() && n >= 1.0 && n <= f64::from(u32::MAX)) {
            return Err(invalid("dpi"));
        }
        Ok((n as u32, 1000))
    }

    fn too_large() -> Error {
        Error::new(codes::RASTER_TOO_LARGE)
            .with_arg("limit", i64::try_from(max_pixels()).unwrap_or(i64::MAX))
    }

    pub(super) fn encode(raster: &Raster) -> Result<Vec<u8>> {
        let pixels = u64::from(raster.width) * u64::from(raster.height);
        if pixels > max_pixels() {
            return Err(too_large());
        }
        let data = pixels * 3;
        let layout = layout(data).ok_or_else(too_large)?;
        if u64::try_from(raster.rgba.len()).ok() != Some(pixels * 4) {
            return Err(invalid("pixels"));
        }
        let (x_num, x_den) = rational(raster.dpi)?;
        let (y_num, y_den) = (x_num, x_den);
        let width = raster.width;
        let height = raster.height;
        let data_bytes = u32::try_from(data).map_err(|_| too_large())?;

        let mut out = Vec::with_capacity(layout.end as usize);
        // Header: byte order, magic 42, offset of the image file directory.
        out.extend_from_slice(b"II");
        out.extend_from_slice(&42u16.to_le_bytes());
        out.extend_from_slice(&(layout.directory as u32).to_le_bytes());
        for px in raster.rgba.chunks_exact(4) {
            out.extend_from_slice(&px[..3]);
        }
        out.resize(layout.bits as usize, 0);
        for _ in 0..3 {
            out.extend_from_slice(&8u16.to_le_bytes());
        }
        out.extend_from_slice(&x_num.to_le_bytes());
        out.extend_from_slice(&x_den.to_le_bytes());
        out.extend_from_slice(&y_num.to_le_bytes());
        out.extend_from_slice(&y_den.to_le_bytes());
        debug_assert_eq!(out.len() as u64, layout.directory);

        // Entries in ascending tag order: (tag, type, count, value).
        const SHORT: u16 = 3;
        const LONG: u16 = 4;
        const RATIONAL_TYPE: u16 = 5;
        let entries: [(u16, u16, u32, u32); 13] = [
            (256, LONG, 1, width),
            (257, LONG, 1, height),
            (258, SHORT, 3, layout.bits as u32),
            (259, SHORT, 1, 1),
            (262, SHORT, 1, 2),
            (273, LONG, 1, layout.strip as u32),
            (277, SHORT, 1, 3),
            (278, LONG, 1, height),
            (279, LONG, 1, data_bytes),
            (282, RATIONAL_TYPE, 1, layout.x_resolution as u32),
            (283, RATIONAL_TYPE, 1, layout.y_resolution as u32),
            (284, SHORT, 1, 1),
            (296, SHORT, 1, 2),
        ];
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        for (tag, kind, count, value) in entries {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&kind.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.extend_from_slice(&0u32.to_le_bytes());
        debug_assert_eq!(out.len() as u64, layout.end);
        Ok(out)
    }
}

fn invalid(option: &'static str) -> Error {
    Error::new(codes::RASTER_INVALID).with_arg("option", option)
}

fn srgb(color: Color) -> tiny_skia::Color {
    let [r, g, b, a] = color.to_srgb8();
    tiny_skia::Color::from_rgba8(r, g, b, a)
}

fn paint(color: Color) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color(srgb(color));
    paint.anti_alias = true;
    paint
}

/// Paths from page millimeters to pixels.
struct Space {
    /// Pixels per millimeter.
    scale: f64,
    /// The page height in pixels, the row of the page's lower edge.
    top: f64,
}

impl Space {
    fn point(&self, p: arc_base::math::Point2) -> (f32, f32) {
        (
            (p.x * self.scale) as f32,
            (self.top - p.y * self.scale) as f32,
        )
    }

    fn line(&self, builder: &mut PathBuilder, points: &[arc_base::math::Point2], close: bool) {
        for (i, p) in points.iter().enumerate() {
            let (x, y) = self.point(*p);
            if i == 0 {
                builder.move_to(x, y);
            } else {
                builder.line_to(x, y);
            }
        }
        if close {
            builder.close();
        }
    }

    fn chord(&self) -> f64 {
        CHORD_PIXELS / self.scale
    }

    /// The flattened vertices of a curve; `None` when it cannot be flattened.
    fn flatten(&self, curve: &Curve2) -> Option<Vec<arc_base::math::Point2>> {
        curve.flatten(self.chord(), ANGLE, MAX_VERTICES).ok()
    }

    /// One path of every loop of every part, to be filled with the even-odd rule.
    fn region(&self, region: &Region) -> Option<Path> {
        let mut builder = PathBuilder::new();
        for part in region.parts() {
            for lp in std::iter::once(part.outer()).chain(part.holes()) {
                let mut points: Vec<arc_base::math::Point2> = Vec::new();
                for curve in lp.curves() {
                    for p in curve.flatten(self.chord(), ANGLE, MAX_VERTICES).ok()? {
                        if points.last() != Some(&p) {
                            points.push(p);
                        }
                    }
                }
                if points.len() > 1 && points.first() == points.last() {
                    points.pop();
                }
                self.line(&mut builder, &points, true);
            }
        }
        builder.finish()
    }

    fn polygon(&self, region: &Polyline2) -> Option<Path> {
        let points = region.flatten(self.chord(), ANGLE, MAX_VERTICES).ok()?;
        let mut builder = PathBuilder::new();
        self.line(&mut builder, &points, true);
        builder.finish()
    }
}

fn stroke_of(pen: &Pen, width: f64, scale: f64) -> Stroke {
    Stroke {
        width: (width * scale).max(1.0) as f32,
        miter_limit: 4.0,
        line_cap: match pen.cap {
            EndStyle::Butt => LineCap::Butt,
            EndStyle::Square => LineCap::Square,
            EndStyle::Round => LineCap::Round,
        },
        line_join: match pen.join {
            JoinStyle::Miter => LineJoin::Miter,
            JoinStyle::Bevel => LineJoin::Bevel,
            JoinStyle::Round => LineJoin::Round,
        },
        dash: None,
    }
}

/// The width of a stroke: the pen's, or the mean width of a polyline with widths when larger.
fn width_of(curve: &Curve2, pen: &Pen) -> f64 {
    // shortcut: a polyline with widths is stroked with its mean vertex width instead of
    // tapering per segment; draw it as a filled outline when tapering matters.
    match curve {
        Curve2::Polyline(p) => {
            let n = p.vertices().len().max(1) as f64;
            let mean = p
                .vertices()
                .iter()
                .map(|v| 0.5 * (v.start_width + v.end_width))
                .sum::<f64>()
                / n;
            pen.width.max(mean)
        }
        _ => pen.width,
    }
}

/// Renders `stream` at `options.dpi`.
///
/// # Errors
///
/// `draft.raster.invalid` for a resolution outside 1 to 10000 or a page without area;
/// `draft.raster.too_large` when the image would have more than `options.max_pixels` pixels.
pub fn render(stream: &PlotStream, options: &RasterOptions) -> Result<Raster> {
    let dpi = options.dpi;
    if !(dpi.is_finite() && (1.0..=10_000.0).contains(&dpi)) {
        return Err(invalid("dpi"));
    }
    let scale = dpi / 25.4;
    // Rounded up, with a margin for the rounding of products like 297 mm · 300 / 25.4.
    let size = |mm: f64| (mm * scale - 1e-6).ceil().max(1.0);
    let (w, h) = (size(stream.width), size(stream.height));
    if !(w.is_finite() && h.is_finite()) || w > f64::from(u32::MAX) || h > f64::from(u32::MAX) {
        return Err(invalid("page"));
    }
    let pixels = w * h;
    #[expect(clippy::cast_precision_loss, reason = "a bound far below 2^53")]
    if pixels > options.max_pixels as f64 {
        return Err(Error::new(codes::RASTER_TOO_LARGE).with_arg(
            "limit",
            i64::try_from(options.max_pixels).unwrap_or(i64::MAX),
        ));
    }
    let (width, height) = (w as u32, h as u32);
    let mut pixmap = Pixmap::new(width, height).ok_or_else(|| invalid("page"))?;
    let paper = Color::new(
        stream.paper_color.r,
        stream.paper_color.g,
        stream.paper_color.b,
        1.0,
    );
    pixmap.fill(srgb(paper));
    // The page's lower edge is the bottom of the image.
    let space = Space {
        scale,
        top: f64::from(height),
    };
    let area_path = {
        let [lo, hi] = stream.area;
        let mut builder = PathBuilder::new();
        space.line(
            &mut builder,
            &[
                lo,
                arc_base::math::Point2::new(hi.x, lo.y),
                hi,
                arc_base::math::Point2::new(lo.x, hi.y),
            ],
            true,
        );
        builder.finish()
    };
    let mut base = Mask::new(width, height).ok_or_else(|| invalid("page"))?;
    if let Some(path) = &area_path {
        base.fill_path(path, FillRule::Winding, true, Transform::identity());
    }
    let mut masks: Vec<Option<Mask>> = Vec::with_capacity(stream.clips.len());
    for clip in &stream.clips {
        let mut mask = base.clone();
        match space.polygon(clip) {
            Some(path) => {
                mask.intersect_path(&path, FillRule::Winding, true, Transform::identity());
                masks.push(Some(mask));
            }
            None => masks.push(None),
        }
    }

    let mut skipped = 0;
    for item in &stream.items {
        let mask = match item.clip {
            Some(i) => match masks.get(i) {
                Some(Some(m)) => m,
                _ => continue,
            },
            None => &base,
        };
        let drawn = draw(&mut pixmap, &space, item, mask, paper);
        if !drawn {
            skipped += 1;
        }
    }
    // Straight alpha equals premultiplied for an opaque page.
    Ok(Raster {
        width,
        height,
        rgba: pixmap.take(),
        skipped,
        dpi,
    })
}

/// Draws one item; `false` when it was skipped.
#[expect(clippy::too_many_lines, reason = "one match over the item kinds")]
fn draw(pixmap: &mut Pixmap, space: &Space, item: &Item, mask: &Mask, paper: Color) -> bool {
    let identity = Transform::identity();
    match &item.kind {
        ItemKind::Point { at, pen } => {
            let (x, y) = space.point(*at);
            let radius = ((pen.width * space.scale) as f32).max(1.0) / 2.0;
            let mut builder = PathBuilder::new();
            builder.push_circle(x, y, radius);
            if let Some(path) = builder.finish() {
                pixmap.fill_path(
                    &path,
                    &paint(pen.color),
                    FillRule::Winding,
                    identity,
                    Some(mask),
                );
            }
            true
        }
        ItemKind::Stroke { curve, pieces, pen } => {
            let mut builder = PathBuilder::new();
            let mut dots = Vec::new();
            let mut ok = true;
            match pieces {
                None => match space.flatten(curve) {
                    Some(points) => space.line(&mut builder, &points, false),
                    None => ok = false,
                },
                Some(list) => {
                    for piece in list {
                        match piece {
                            Piece::Point(p) => dots.push(*p),
                            Piece::Curve(c) => match space.flatten(c) {
                                Some(points) => space.line(&mut builder, &points, false),
                                None => ok = false,
                            },
                        }
                    }
                }
            }
            if let Some(path) = builder.finish() {
                let stroke = stroke_of(pen, width_of(curve, pen), space.scale);
                pixmap.stroke_path(&path, &paint(pen.color), &stroke, identity, Some(mask));
            }
            for p in dots {
                let (x, y) = space.point(p);
                let mut builder = PathBuilder::new();
                builder.push_circle(x, y, ((pen.width * space.scale) as f32).max(1.0) / 2.0);
                if let Some(path) = builder.finish() {
                    pixmap.fill_path(
                        &path,
                        &paint(pen.color),
                        FillRule::Winding,
                        identity,
                        Some(mask),
                    );
                }
            }
            ok
        }
        ItemKind::Fill { region, pen } => match space.polygon(region) {
            Some(path) => {
                pixmap.fill_path(
                    &path,
                    &paint(pen.color),
                    FillRule::Winding,
                    identity,
                    Some(mask),
                );
                true
            }
            None => false,
        },
        ItemKind::RegionFill { region, pen } => match space.region(region) {
            Some(path) => {
                pixmap.fill_path(
                    &path,
                    &paint(pen.color),
                    FillRule::EvenOdd,
                    identity,
                    Some(mask),
                );
                true
            }
            None => false,
        },
        ItemKind::Mask { region } => match space.polygon(region) {
            Some(path) => {
                // Opaque paper color, anti-aliased at the edge.
                pixmap.fill_path(
                    &path,
                    &paint(paper),
                    FillRule::Winding,
                    identity,
                    Some(mask),
                );
                true
            }
            None => false,
        },
        ItemKind::Image {
            image,
            opacity,
            pixels,
        } => match (pixels, space.polygon(&image.boundary)) {
            (Some(pixels), Some(path)) => {
                draw_image(pixmap, space, (image, *opacity), pixels, &path, mask)
            }
            _ => false,
        },
        ItemKind::Glyphs { .. } => false,
    }
}

/// Fills `path` with the pixels of an image; `false` when they do not fit a pixmap.
fn draw_image(
    pixmap: &mut Pixmap,
    space: &Space,
    (image, opacity): (&Placed, f64),
    pixels: &Bitmap,
    path: &Path,
    mask: &Mask,
) -> bool {
    let mut shown = image.adjust.apply(pixels, opacity);
    // An image with more pixels than the page shows is halved first, so none are skipped.
    let across = |v: Vector2, n: u32| v.norm() * space.scale / f64::from(n);
    while across(image.width, shown.width()) <= 0.5 && across(image.height, shown.height()) <= 0.5 {
        match shown.half() {
            Some(half) => shown = half,
            None => break,
        }
    }
    let (w, h) = (shown.width(), shown.height());
    let premultiplied = shown
        .rgba()
        .chunks_exact(4)
        .flat_map(|p| {
            let a = u16::from(p[3]);
            let by = |c: u8| ((u16::from(c) * a + 127) / 255) as u8;
            [by(p[0]), by(p[1]), by(p[2]), p[3]]
        })
        .collect();
    let Some(source) = IntSize::from_wh(w, h).and_then(|s| Pixmap::from_vec(premultiplied, s))
    else {
        return false;
    };
    // Column and row to the page: row 0 is at the top of the image.
    let (x0, y0) = space.point(image.at([0.0, 1.0]));
    let step = |v: Vector2, n: u32| {
        let k = space.scale / f64::from(n);
        ((v.x * k) as f32, (-v.y * k) as f32)
    };
    let (right, down) = (step(image.width, w), step(-image.height, h));
    let mut paint = Paint {
        shader: Pattern::new(
            source.as_ref(),
            SpreadMode::Pad,
            FilterQuality::Bilinear,
            1.0,
            Transform::from_row(right.0, right.1, down.0, down.1, x0, y0),
        ),
        ..Paint::default()
    };
    paint.anti_alias = true;
    pixmap.fill_path(
        path,
        &paint,
        FillRule::Winding,
        Transform::identity(),
        Some(mask),
    );
    true
}
