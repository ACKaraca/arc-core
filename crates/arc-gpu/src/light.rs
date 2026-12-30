//! The light of a view beyond its shading mode: the sun with cast shadows, darker corners and
//! fading with depth (parts of CORE-GPU-015).
//!
//! All of it is a per-view input ([`crate::Look`]) that writes no scene buffer. Shadows come from a
//! depth image of the scene as the sun sees it. The image does not depend on the camera, so it is
//! drawn once and kept until the scene, the sun, the section or the overrides change.

use arc_base::math::{Matrix4, Point3, Vector3, matrix4_to_gpu};
use arc_base::{Error, Result};
use arc_geom::view::{Projection, ViewFrame};

use crate::camera::reversed_projection;
use crate::display::{DisplayOverrides, Resolved, Section};
use crate::error::codes;
use crate::scene::{ItemEntry, Scene};

/// The side of the shadow image in pixels, where the adapter allows it.
pub(crate) const SHADOW_SIDE: u32 = 4096;

/// The largest strength of the sun and of the sky.
pub const MAX_LIGHT: f32 = 2.0;

/// Sun and sky instead of the light of [`crate::Lighting`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SunLight {
    /// The strength of the sun, in `0..=`[`MAX_LIGHT`]; 1 is a clear day.
    pub sun: f32,
    /// The strength of the light from everywhere else, in `0..=`[`MAX_LIGHT`].
    pub sky: f32,
}

impl Default for SunLight {
    fn default() -> Self {
        Self { sun: 1.0, sky: 1.0 }
    }
}

/// Darker corners: places that little of the surroundings reaches.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Corners {
    /// How dark, in [0, 1]; 0 is off.
    pub strength: f32,
    /// How far from a corner the darkening reaches, in model units; positive.
    pub radius: f32,
}

/// Fading toward the background with depth. The depth runs from 0 at the nearest to 1 at the
/// farthest point of what is in the scene.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fade {
    /// The depth where fading starts, in [0, 1].
    pub start: f32,
    /// The depth where it is strongest, in [0, 1] and not before `start`.
    pub end: f32,
    /// How much of the background shows there, in [0, 1]; 0 is off.
    pub strength: f32,
}

/// The light of a view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Light {
    /// The direction toward the sun; not zero. It matters with `sunlight` or `shadows`.
    pub toward: [f32; 3],
    /// Sun and sky light; `None` keeps the light of [`crate::Lighting`].
    pub sunlight: Option<SunLight>,
    /// How dark cast shadows are, in [0, 1]; 0 casts none.
    pub shadows: f32,
    /// Darker corners.
    pub corners: Corners,
    /// Fading with depth.
    pub fade: Fade,
}

impl Light {
    /// The light that changes nothing.
    pub const DEFAULT: Self = Self {
        toward: [-0.5, -0.6, 0.62],
        sunlight: None,
        shadows: 0.0,
        corners: Corners {
            strength: 0.0,
            radius: 1.0,
        },
        fade: Fade {
            start: 0.0,
            end: 1.0,
            strength: 0.0,
        },
    };

    pub(crate) fn is_valid(&self) -> bool {
        let unit = |v: f32| (0.0..=1.0).contains(&v);
        let length = self.toward.iter().map(|v| v * v).sum::<f32>();
        length.is_finite()
            && length > f32::MIN_POSITIVE
            && self.sunlight.is_none_or(|l| {
                (0.0..=MAX_LIGHT).contains(&l.sun) && (0.0..=MAX_LIGHT).contains(&l.sky)
            })
            && unit(self.shadows)
            && unit(self.corners.strength)
            && self.corners.radius.is_finite()
            && self.corners.radius > 0.0
            && unit(self.fade.start)
            && unit(self.fade.end)
            && self.fade.start <= self.fade.end
            && unit(self.fade.strength)
    }

    fn direction(&self) -> Vector3 {
        Vector3::from(self.toward.map(f64::from)).normalize()
    }
}

impl Default for Light {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The light as the view uniform holds it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LightUniform {
    /// From positions relative to the translation origin to the shadow image.
    pub(crate) shadow: [f32; 16],
    /// Toward the sun; the darkness of shadows.
    pub(crate) sun: [f32; 4],
    /// 1 for sun and sky light, the strengths of both, and the size of a shadow pixel in model
    /// units.
    pub(crate) tone: [f32; 4],
    /// The strength and radius of corners, and the two terms that turn a depth into a distance.
    pub(crate) corners: [f32; 4],
    /// The distances where fading starts and ends, its strength, and the exposure (0 automatic).
    pub(crate) fade: [f32; 4],
}

fn narrow(value: f64) -> f32 {
    #[allow(clippy::cast_possible_truncation)] // Narrowing to the GPU's precision is the intent.
    let narrowed = value as f32;
    narrowed
}

impl LightUniform {
    /// `light` for `frame`, whose depth range is `depth`, with the nearest and farthest distance of
    /// the scene in `reach`, all from the translation origin. The shadow terms are set by
    /// [`Self::with_shadows`].
    pub(crate) fn new(
        light: &Light,
        frame: &ViewFrame,
        aspect: f64,
        depth: (f64, f64),
        reach: (f64, f64),
    ) -> Self {
        let d = light.direction();
        let p = reversed_projection(frame, aspect, depth.0, depth.1);
        let near = match frame.projection() {
            Projection::Perspective { .. } => reach.0.max(depth.0),
            Projection::Orthographic { .. } => reach.0,
        };
        let span = (reach.1 - near).max(0.0);
        let at = |part: f32| narrow(near + f64::from(part) * span);
        let sunlight = light.sunlight.unwrap_or_default();
        Self {
            shadow: [0.0; 16],
            sun: [narrow(d.x), narrow(d.y), narrow(d.z), 0.0],
            tone: [
                f32::from(u8::from(light.sunlight.is_some())),
                sunlight.sun,
                sunlight.sky,
                0.0,
            ],
            corners: [
                light.corners.strength,
                light.corners.radius,
                narrow(p[(2, 2)]),
                narrow(p[(2, 3)]),
            ],
            fade: [
                at(light.fade.start),
                at(light.fade.end),
                light.fade.strength,
                0.0,
            ],
        }
    }

    /// The exposure of [`crate::ShadingMode::Realistic`]; 0 leaves it to the shader.
    pub(crate) fn with_exposure(mut self, exposure: Option<f32>) -> Self {
        self.fade[3] = exposure.unwrap_or(0.0);
        self
    }

    pub(crate) fn with_shadows(
        mut self,
        strength: f32,
        view: &SunView,
        eye: &Point3,
    ) -> Result<Self> {
        let m = matrix4_to_gpu(&view.matrix(eye));
        if !m.is_finite() {
            return Err(Error::new(codes::PRECISION_INSUFFICIENT));
        }
        self.shadow = m.to_cols_array();
        self.sun[3] = strength;
        self.tone[3] = narrow(view.pixel);
        Ok(self)
    }
}

/// What the shadow image was drawn from; the same key gives the same image.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ShadowKey {
    content: u64,
    toward: [f32; 3],
    section: Option<Section>,
    overrides: Option<DisplayOverrides>,
}

impl ShadowKey {
    pub(crate) fn new(
        scene: &Scene,
        light: &Light,
        section: Option<&Section>,
        overrides: Option<&DisplayOverrides>,
    ) -> Self {
        Self {
            content: scene.content(),
            toward: light.toward,
            section: section.cloned(),
            overrides: overrides.cloned(),
        }
    }
}

/// The scene as the sun sees it: a parallel view along the light that holds everything.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SunView {
    /// Right, up and toward the sun.
    axes: [Vector3; 3],
    /// The range along each axis, measured from the world origin.
    low: [f64; 3],
    high: [f64; 3],
    /// The size of a pixel of the image in model units.
    pixel: f64,
}

impl SunView {
    /// The view for an image of `side` pixels; `None` when nothing casts a shadow.
    pub(crate) fn new(
        light: &Light,
        scene: &Scene,
        resolved: &Resolved,
        side: u32,
    ) -> Option<Self> {
        let toward = light.direction();
        let up = if toward.z.abs() > 0.99 {
            Vector3::y()
        } else {
            Vector3::z()
        };
        let right = up.cross(&toward).normalize();
        let axes = [right, toward.cross(&right), toward];
        let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for item in resolved.casters(scene).iter().flat_map(|(_, items)| items) {
            grow(item, &axes, &mut low, &mut high);
        }
        if !low.iter().chain(&high).all(|v| v.is_finite()) {
            return None;
        }
        let size = (high[0] - low[0])
            .max(high[1] - low[1])
            .max(f64::MIN_POSITIVE);
        // A border of pixels stays empty, so what lies outside the image is in the light.
        let pixel = size / f64::from(side.saturating_sub(8).max(1));
        for k in 0..3 {
            let half = if k < 2 {
                pixel * f64::from(side) / 2.0
            } else {
                (high[k] - low[k]) / 2.0 + 4.0 * pixel
            };
            let middle = f64::midpoint(low[k], high[k]);
            (low[k], high[k]) = (middle - half, middle + half);
        }
        Some(Self {
            axes,
            low,
            high,
            pixel,
        })
    }

    /// From positions relative to `eye` to clip space: depth is 1 nearest to the sun.
    fn matrix(&self, eye: &Point3) -> Matrix4 {
        let mut m = Matrix4::identity();
        for (k, axis) in self.axes.iter().enumerate() {
            let span = self.high[k] - self.low[k];
            let (scale, start) = if k < 2 {
                (2.0 / span, -1.0)
            } else {
                (1.0 / span, 0.0)
            };
            for c in 0..3 {
                m[(k, c)] = axis[c] * scale;
            }
            m[(k, 3)] = start + (axis.dot(&eye.coords) - self.low[k]) * scale;
        }
        m
    }
}

fn grow(item: &ItemEntry, axes: &[Vector3; 3], low: &mut [f64; 3], high: &mut [f64; 3]) {
    let [min, max] = item.bounds;
    for corner in 0..8 {
        let at = |k: usize| {
            if corner & (1 << k) == 0 {
                min[k]
            } else {
                max[k]
            }
        };
        let p = item.origin.coords + Vector3::new(at(0), at(1), at(2));
        for (k, axis) in axes.iter().enumerate() {
            let along = axis.dot(&p);
            low[k] = low[k].min(along);
            high[k] = high[k].max(along);
        }
    }
}
