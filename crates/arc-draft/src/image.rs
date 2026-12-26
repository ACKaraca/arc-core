//! Raster images placed in a drawing (CORE-DRAFT-026).
//!
//! An [`IMAGE`] entity names a file and holds where its pixels lie; the pixels are never part of the
//! document. Its `geometry` is the closed boundary of what is shown: the outline of the whole image,
//! or the clip. The corner at the lower left of the image is `position`, `width_vector` runs along
//! the whole width and `height_vector` along the whole height, so an image can be turned, mirrored
//! and scaled per axis.
//!
//! A display list holds a [`Placed`] image without pixels. A consumer gets them from an
//! [`ImageSource`], which the product implements over the files it may read.

use std::fmt;
use std::sync::Arc;

use arc_base::bitmap::Bitmap;
use arc_base::math::{Point2, Transform2, Vector2};
use arc_base::{Error, Limits, Result, Tolerance};
use arc_command::{CommandSpec, Context, IdParam};
use arc_doc::{Bound, FieldDecl, Finding, GeometryBytes, Value, ValueType};
use arc_geom::encoding::GeomCodec;
use arc_geom::{Curve2, Polyline2, PolylineVertex};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::commands::{Created, create_entity, field_invalid, spec};
use crate::error::codes;
use crate::types::{TEXT_BYTES, common_findings, entity, finding, flag, geometry};

/// A placed raster image: common fields, then `geometry` (the closed boundary of what is shown),
/// `path`, `position`, `width_vector`, `height_vector`, `pixel_width`, `pixel_height`, `frame`,
/// `transparent`, `brightness`, `contrast` and `fade`.
pub const IMAGE: &str = "core.draft.image";

/// The largest side of an image in pixels.
pub const MAX_PIXEL_SIDE: u32 = 1 << 20;

/// Field indices of an image after the common fields.
pub mod field {
    use super::entity::KIND;
    /// `geometry`: the closed boundary of what is shown.
    pub const BOUNDARY: usize = KIND;
    /// `path`: the file, as it is written in the drawing.
    pub const PATH: usize = KIND + 1;
    /// `position`: the lower left corner of the image.
    pub const POSITION: usize = KIND + 2;
    /// `width_vector`: from the lower left to the lower right corner.
    pub const WIDTH: usize = KIND + 3;
    /// `height_vector`: from the lower left to the upper left corner.
    pub const HEIGHT: usize = KIND + 4;
    /// `pixel_width`.
    pub const PIXEL_WIDTH: usize = KIND + 5;
    /// `pixel_height`.
    pub const PIXEL_HEIGHT: usize = KIND + 6;
    /// `frame`: whether the boundary is drawn.
    pub const FRAME: usize = KIND + 7;
    /// `transparent`: whether transparent pixels show what is behind.
    pub const TRANSPARENT: usize = KIND + 8;
    /// `brightness`: 0 to 100, 50 as in the file.
    pub const BRIGHTNESS: usize = KIND + 9;
    /// `contrast`: 0 to 100, 50 as in the file.
    pub const CONTRAST: usize = KIND + 10;
    /// `fade`: 0 to 100, 0 as in the file, 100 invisible.
    pub const FADE: usize = KIND + 11;
}

/// The pixels of the images of a drawing, by the path written in the drawing. `None` when the file
/// cannot be read or may not be.
pub trait ImageSource: Send + Sync {
    /// The pixels of the file at `path`. The same file gives the same allocation until it changes,
    /// so a consumer can tell by the pointer that nothing changed.
    fn image(&self, path: &str) -> Option<Arc<Bitmap>>;
}

/// A shared [`ImageSource`]; two are equal when they are the same source.
#[derive(Clone)]
pub struct Images(pub Arc<dyn ImageSource>);

impl fmt::Debug for Images {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Images")
    }
}

impl PartialEq for Images {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// How the pixels of an image are changed when they are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Adjust {
    /// 0 to 100, 50 as in the file.
    pub brightness: u8,
    /// 0 to 100, 50 as in the file.
    pub contrast: u8,
    /// 0 to 100, 0 as in the file, 100 invisible.
    pub fade: u8,
    /// Whether transparent pixels show what is behind; without it they are opaque.
    pub transparent: bool,
}

impl Default for Adjust {
    fn default() -> Self {
        Self {
            brightness: 50,
            contrast: 50,
            fade: 0,
            transparent: false,
        }
    }
}

impl Adjust {
    /// The pixels of `image` as they are drawn, with the opacity `opacity` of the object.
    #[must_use]
    pub fn apply(&self, image: &Bitmap, opacity: f64) -> Bitmap {
        let byte = |v: f64| {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "clamped to 0..=255"
            )]
            let v = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            v
        };
        let (slope, shift) = (
            f64::from(self.contrast) / 50.0,
            (f64::from(self.brightness) - 50.0) / 100.0,
        );
        let table: Vec<u8> = (0..=255_u8)
            .map(|c| byte((f64::from(c) / 255.0 - 0.5) * slope + 0.5 + shift))
            .collect();
        let shown = opacity.clamp(0.0, 1.0) * (1.0 - f64::from(self.fade) / 100.0);
        let mut rgba = image.rgba().to_vec();
        for pixel in rgba.chunks_exact_mut(4) {
            if let [color @ .., alpha] = pixel {
                for c in color {
                    *c = table.get(usize::from(*c)).copied().unwrap_or(*c);
                }
                let own = if self.transparent { *alpha } else { 255 };
                *alpha = byte(f64::from(own) / 255.0 * shown);
            }
        }
        Bitmap::new(image.width(), image.height(), rgba).unwrap_or_else(|| image.clone())
    }
}

/// An image in a display list or on a page: which file, where its pixels lie and what is shown.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    /// The file, as it is written in the drawing.
    pub path: String,
    /// The closed boundary of what is shown.
    pub boundary: Polyline2,
    /// The lower left corner of the image.
    pub position: Point2,
    /// From the lower left to the lower right corner.
    pub width: Vector2,
    /// From the lower left to the upper left corner.
    pub height: Vector2,
    /// How the pixels are changed.
    pub adjust: Adjust,
}

impl Placed {
    /// The image in the values of an [`IMAGE`] entity.
    ///
    /// # Errors
    ///
    /// `draft.geometry.invalid` when the values are not those of an image.
    pub fn from_values(values: &[Option<Value>]) -> Result<Self> {
        let invalid = || Error::new(codes::GEOMETRY_INVALID);
        let point = |index: usize| match values.get(index) {
            Some(Some(Value::Point2(p))) if p.x.is_finite() && p.y.is_finite() => Ok(*p),
            _ => Err(invalid()),
        };
        let percent = |index: usize| match values.get(index) {
            Some(Some(Value::I64(v))) => u8::try_from((*v).clamp(0, 100)).unwrap_or(0),
            _ => 0,
        };
        let boundary = match values.get(field::BOUNDARY) {
            Some(Some(Value::Geometry(bytes))) => Polyline2::decode(&bytes.0, &Limits::DEFAULT)?,
            _ => return Err(invalid()),
        };
        let (width, height) = (point(field::WIDTH)?.coords, point(field::HEIGHT)?.coords);
        let area = width.x * height.y - width.y * height.x;
        if !boundary.is_closed() || !area.is_finite() || area == 0.0 {
            return Err(invalid());
        }
        Ok(Self {
            path: crate::types::text_at(values, field::PATH)
                .unwrap_or_default()
                .to_owned(),
            boundary,
            position: point(field::POSITION)?,
            width,
            height,
            adjust: Adjust {
                brightness: percent(field::BRIGHTNESS),
                contrast: percent(field::CONTRAST),
                fade: percent(field::FADE),
                transparent: matches!(
                    values.get(field::TRANSPARENT),
                    Some(Some(Value::Bool(true)))
                ),
            },
        })
    }

    /// The image under `t`.
    ///
    /// # Errors
    ///
    /// Those of the boundary under a map that is degenerate.
    pub fn transformed(&self, t: &Transform2, tol: &Tolerance) -> Result<Self> {
        let Curve2::Polyline(boundary) =
            Curve2::Polyline(self.boundary.clone()).transformed(t, tol)?
        else {
            return Err(Error::new(codes::GEOMETRY_INVALID));
        };
        let position = t * self.position;
        Ok(Self {
            boundary,
            position,
            width: t * (self.position + self.width) - position,
            height: t * (self.position + self.height) - position,
            ..self.clone()
        })
    }

    /// The place of `p` in the image: 0 to 1 along its width and, from the bottom, its height.
    #[must_use]
    pub fn unit(&self, p: Point2) -> [f64; 2] {
        let (u, v, d) = (self.width, self.height, p - self.position);
        let area = u.x * v.y - u.y * v.x;
        [
            (d.x * v.y - d.y * v.x) / area,
            (u.x * d.y - u.y * d.x) / area,
        ]
    }

    /// The point at `unit`, the inverse of [`Placed::unit`].
    #[must_use]
    pub fn at(&self, unit: [f64; 2]) -> Point2 {
        self.position + self.width * unit[0] + self.height * unit[1]
    }

    /// Whether the boundary is the outline of the whole image.
    #[must_use]
    pub fn is_whole(&self) -> bool {
        let vertices = self.boundary.vertices();
        vertices.len() == 4
            && CORNERS.iter().all(|c| {
                vertices.iter().any(|v| {
                    let [x, y] = self.unit(v.point);
                    v.bulge == 0.0 && (x - c[0]).abs() < 1e-9 && (y - c[1]).abs() < 1e-9
                })
            })
    }
}

/// The corners of an image, from the lower left counterclockwise.
const CORNERS: [[f64; 2]; 4] = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];

/// The outline of the whole image at `position`.
///
/// # Errors
///
/// Those of a polyline with points that are not finite.
pub fn outline(position: Point2, width: Vector2, height: Vector2) -> Result<Polyline2> {
    let corner = |c: &[f64; 2]| PolylineVertex::new(position + width * c[0] + height * c[1], 0.0);
    Polyline2::new(CORNERS.iter().map(corner).collect(), true)
}

pub(crate) fn fields() -> Vec<FieldDecl> {
    let whole = |name: &str, min: i64, max: i64| {
        FieldDecl::new(name, ValueType::I64).with_bound(Bound::Int { min, max })
    };
    let placed = |name: &str| FieldDecl::new(name, ValueType::Point2).in_aspect("geometry");
    let look = |name: &str, default: i64| {
        whole(name, 0, 100)
            .with_default(Value::I64(default))
            .in_aspect("appearance")
    };
    vec![
        geometry(),
        FieldDecl::new("path", ValueType::String).with_bound(Bound::Length { max: TEXT_BYTES }),
        placed("position"),
        placed("width_vector"),
        placed("height_vector"),
        whole("pixel_width", 1, i64::from(MAX_PIXEL_SIDE)),
        whole("pixel_height", 1, i64::from(MAX_PIXEL_SIDE)),
        flag("frame", true).in_aspect("appearance"),
        flag("transparent", false).in_aspect("appearance"),
        look("brightness", 50),
        look("contrast", 50),
        look("fade", 0),
    ]
}

/// The type validator of an image: a closed boundary and an area.
pub(crate) fn findings(values: &[Option<Value>]) -> Vec<Finding> {
    let mut findings = common_findings(values);
    if let Err(error) = Placed::from_values(values) {
        findings.push(finding(
            Error::new(codes::GEOMETRY_INVALID).with_source(error),
        ));
    }
    findings
}

/// The fields of an image after the common ones, for a new object: the whole image is shown, with
/// its frame.
///
/// # Errors
///
/// Those of [`outline`].
pub fn values(
    path: &str,
    position: Point2,
    width: Vector2,
    height: Vector2,
    pixels: [u32; 2],
) -> Result<Vec<(usize, Value)>> {
    let boundary = outline(position, width, height)?;
    Ok(vec![
        (
            field::BOUNDARY,
            Value::Geometry(GeometryBytes(boundary.encode())),
        ),
        (field::PATH, Value::String(path.to_owned())),
        (field::POSITION, Value::Point2(position)),
        (field::WIDTH, Value::Point2(Point2::from(width))),
        (field::HEIGHT, Value::Point2(Point2::from(height))),
        (field::PIXEL_WIDTH, Value::I64(i64::from(pixels[0]))),
        (field::PIXEL_HEIGHT, Value::I64(i64::from(pixels[1]))),
    ])
}

/// Parameters of `core.draft.image.create`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct CreateImage {
    /// The space or block definition the image belongs to.
    owner: IdParam,
    /// The image file, as it is written in the drawing. It is not read.
    path: String,
    /// The lower left corner in drawing units.
    position: [f64; 2],
    /// From the lower left to the lower right corner, in drawing units.
    width: [f64; 2],
    /// From the lower left to the upper left corner, in drawing units.
    height: [f64; 2],
    /// The width and height of the file in pixels.
    pixels: [u32; 2],
    /// The layer, if any.
    #[serde(default)]
    layer: Option<IdParam>,
}

fn create(ctx: &mut Context<'_>, p: CreateImage) -> Result<Created> {
    if p.path.is_empty() {
        return Err(field_invalid("path"));
    }
    let kind = values(
        &p.path,
        Point2::from(p.position),
        Vector2::from(p.width),
        Vector2::from(p.height),
        p.pixels,
    )
    .map_err(|_| field_invalid("position"))?;
    create_entity(ctx, IMAGE, p.owner.0, p.layer, kind)
}

pub(crate) fn specs() -> Vec<CommandSpec> {
    vec![spec("core.draft.image.create", create)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjusting_changes_color_and_alpha() {
        let image = Bitmap::new(1, 1, vec![51, 128, 204, 0]).unwrap();
        let same = Adjust {
            transparent: true,
            ..Adjust::default()
        };
        assert_eq!(same.apply(&image, 1.0), image);
        assert_eq!(
            Adjust::default().apply(&image, 1.0).rgba(),
            [51, 128, 204, 255]
        );
        let flat = Adjust {
            contrast: 0,
            brightness: 100,
            fade: 50,
            transparent: false,
        };
        assert_eq!(flat.apply(&image, 0.5).rgba(), [255, 255, 255, 64]);
    }

    #[test]
    fn a_turned_image_maps_points_both_ways() {
        let (position, width, height) = (
            Point2::new(3.0, 1.0),
            Vector2::new(0.0, 4.0),
            Vector2::new(-2.0, 0.0),
        );
        let placed = Placed {
            path: String::new(),
            boundary: outline(position, width, height).unwrap(),
            position,
            width,
            height,
            adjust: Adjust::default(),
        };
        assert!(placed.is_whole());
        assert_eq!(placed.unit(Point2::new(2.0, 2.0)), [0.25, 0.5]);
        assert_eq!(placed.at([0.25, 0.5]), Point2::new(2.0, 2.0));
    }
}
