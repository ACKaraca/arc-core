//! The frame, headless rendering, shading modes, highlights, overlays and the identifier pass
//! (CORE-GPU-007, 008, 014, 022, 023, 025, 031).
//!
//! A frame is the list of [`Pass`]es of its [`ShadingMode`] encoded in order into one render
//! pass on an offscreen target, preceded by a highlight mask pass when objects are
//! highlighted. [`Renderer::render_to_image`] renders a [`Scene`] seen through a
//! [`ViewFrame`] to an [`Image`] without a window, on any adapter;
//! [`Renderer::render_with`] adds highlights and an overlay; [`Renderer::pick`] runs the
//! identifier pass for a region of interest.
//!
//! Shading modes, highlights and overlays are per-frame inputs: they are uploaded in a
//! uniform buffer and per-frame buffers created for the frame, never in the scene's pools, so
//! changing them writes no scene buffer.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use arc_base::math::Matrix4;
use arc_base::{Color, Error, ObjectId, Result};
use arc_geom::view::{Projection, ViewFrame};

use crate::adapter::Gpu;
use crate::camera::{camera_data, clip_matrix, depth_origin, region_window, sphere_depth};
use crate::display::{
    DisplayOverrides, GpuStyle, Resolved as ResolvedOverrides, Section, SectionUniform,
};
use crate::error::codes;
use crate::light::{Light, LightUniform, SHADOW_SIDE, ShadowKey, SunView};
use crate::manipulator::Manipulator;
use crate::overlay::{FILL_VERTEX_STRIDE, Overlay, Resolved};
use crate::scene::SILHOUETTE_STRIDE;
use crate::scene::{
    CullView, ItemEntry, ItemGpu, ItemKey, MESH_INSTANCE_STRIDE, SEGMENT_STRIDE, Scene,
    TRANSLATION_STRIDE, VERTEX_STRIDE,
};

/// The color target format: 8-bit sRGB with alpha; blending happens in linear space.
pub const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
/// The depth target format.
pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// The identifier target format.
pub const PICK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Uint;
/// The highlight mask format.
pub const MASK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Uint;
/// How long reading an image back may take.
pub const READBACK_TIMEOUT: Duration = Duration::from_secs(60);
/// The widest highlight outline in pixels.
pub const MAX_OUTLINE_PX: u32 = 8;

/// Identifier-pass values of line segments have this bit set.
const LINE_BIT: u32 = 0x8000_0000;
/// Mask codes: selection and hover.
const MASK_SELECTED: u32 = 1;
const MASK_HOVERED: u32 = 2;

/// A pass of a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pass {
    /// Mesh faces: lit or unlit with depth writes, depth only, or blended without depth
    /// writes, as the shading mode says.
    Meshes,
    /// Feature edges of meshes, one pixel wide, depth-tested against the faces.
    Edges,
    /// Lines, depth-tested against the meshes, blended by coverage.
    Lines,
    /// The highlight tint of selected and hovered objects.
    Tint,
    /// The highlight outline from the mask pass.
    Outline,
    /// The overlay: fills, then lines, without depth testing.
    Overlay,
}

/// How meshes are drawn. Lines draw the same in every mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum ShadingMode {
    /// Feature edges in the instance color, no faces, no hidden-line removal.
    Wireframe,
    /// Feature edges in the instance color; faces only hide what is behind them.
    HiddenLine,
    /// Faces lit by the headlight.
    #[default]
    Shaded,
    /// Lit faces with feature edges in [`RenderSettings::edge_color`].
    ShadedWithEdges,
    /// Unlit faces in their base color.
    ConsistentColors,
    /// Lit faces at [`RenderSettings::xray_opacity`] without depth writes, with feature edges
    /// in the instance color.
    XRay,
    /// Physically based light: sun, sky and its reflection by each instance's [`crate::Finish`],
    /// glass with a Fresnel edge, and tone mapping with [`Look::exposure`].
    Realistic,
}

impl ShadingMode {
    /// Every mode.
    pub const ALL: [Self; 7] = [
        Self::Wireframe,
        Self::HiddenLine,
        Self::Shaded,
        Self::ShadedWithEdges,
        Self::ConsistentColors,
        Self::XRay,
        Self::Realistic,
    ];

    /// The passes of a frame in this mode, in order.
    #[must_use]
    pub fn passes(self) -> &'static [Pass] {
        use Pass::{Edges, Lines, Meshes, Outline, Overlay, Tint};
        match self {
            Self::Wireframe => &[Edges, Lines, Tint, Outline, Overlay],
            Self::Shaded | Self::ConsistentColors | Self::Realistic => {
                &[Meshes, Lines, Tint, Outline, Overlay]
            }
            Self::HiddenLine | Self::ShadedWithEdges | Self::XRay => {
                &[Meshes, Edges, Lines, Tint, Outline, Overlay]
            }
        }
    }

    fn faces(self) -> Option<Kind> {
        match self {
            Self::Wireframe => None,
            Self::HiddenLine => Some(Kind::MeshDepth),
            Self::XRay => Some(Kind::MeshXray),
            Self::Shaded | Self::ShadedWithEdges | Self::ConsistentColors => Some(Kind::Mesh),
            Self::Realistic => Some(Kind::MeshReal),
        }
    }
}

/// The largest width of a contour, in pixels.
pub const MAX_CONTOUR_PX: f32 = 16.0;

/// The look of a view on top of its shading mode. The default changes nothing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    /// Whether [`ShadingMode::Shaded`] and [`ShadingMode::ConsistentColors`] draw feature edges in
    /// [`RenderSettings::edge_color`] too. The other modes draw their edges either way.
    pub edges: bool,
    /// Whether lines and edges are smoothed; when off, a frame has one sample and
    /// [`RenderSettings::line_smoothing`] is off.
    pub smooth: bool,
    /// The opacity of faces, in [0, 1], in the modes with colored opaque faces (shaded, shaded with
    /// edges, consistent colors). Below 1 what lies behind a face shows through it.
    pub face_opacity: f32,
    /// The width in pixels of the contours, the lines where what is seen ends in front of something
    /// farther away or of nothing; at most [`MAX_CONTOUR_PX`], 0 draws none. Drawn in every mode
    /// that has faces.
    pub contour_px: f32,
    /// The share of [`RenderSettings::tint`] that selected and hovered faces get, in [0, 1]: a
    /// view that shows materials keeps their colors readable with a small one. The outline stays.
    pub tint: f32,
    /// Sun and sky, cast shadows, darker corners and fading with depth, in the modes with colored
    /// faces.
    pub light: Light,
    /// The exposure of [`ShadingMode::Realistic`], in `(0, `[`MAX_EXPOSURE`]`]`; 1 keeps the
    /// light as it is. `None` derives it from the height and strength of the sun and the sky.
    pub exposure: Option<f32>,
}

/// The largest [`Look::exposure`].
pub const MAX_EXPOSURE: f32 = 16.0;

impl Look {
    /// The look that changes nothing.
    pub const DEFAULT: Self = Self {
        edges: false,
        smooth: true,
        face_opacity: 1.0,
        contour_px: 0.0,
        tint: 1.0,
        light: Light::DEFAULT,
        exposure: None,
    };
}

impl Default for Look {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// How lit faces are lit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Lighting {
    /// One light at the eye over the ambient term [`RenderSettings::ambient`].
    #[default]
    Headlight,
    /// A soft light from the sky, a key light over the viewer's left shoulder and a little light
    /// from the eye: the faces of a building stay apart in every view, and none is dark.
    Soft,
}

/// What the colors of drawings are adapted to: every line, and the fills and texts of drawings
/// ([`crate::draft::DRAFT_FILL`], [`crate::draft::DRAFT_TEXT`]). They are authored light on
/// dark. The faces of the model and the overlay keep their colors.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Ink {
    /// Colors as authored.
    #[default]
    Authored,
    /// A dark background: the middle tones of lines step back behind the light ones.
    OnDark,
    /// A light background: the lightness is turned over and the hue kept, so what is light on
    /// dark is dark on light.
    OnLight,
}

/// The settings of one rendering.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderSettings {
    /// The requested multisample count: 1 or 4. Adapters without four-sample support render
    /// with one sample (reported as [`crate::ReducedFeature::Multisampling`]).
    pub sample_count: u32,
    /// Whether triangles facing away from the eye are culled. Front faces are counterclockwise.
    pub cull_back_faces: bool,
    /// Whether line edges are antialiased by coverage.
    pub line_smoothing: bool,
    /// The background color, also of what masks out in a drawing. With an alpha below 1 the
    /// image is premultiplied: a transparent background adds nothing to what is under the image.
    pub background: Color,
    /// How lit faces are lit.
    pub lighting: Lighting,
    /// What the colors of drawings are adapted to.
    pub ink: Ink,
    /// The ambient term of [`Lighting::Headlight`], in [0, 1].
    pub ambient: f32,
    /// Model units per paper millimetre, for paper widths; positive.
    pub plot_scale: f64,
    /// The shading mode.
    pub mode: ShadingMode,
    /// The look on top of the shading mode.
    pub look: Look,
    /// The edge color of [`ShadingMode::ShadedWithEdges`].
    pub edge_color: Color,
    /// The face opacity of [`ShadingMode::XRay`], in [0, 1].
    pub xray_opacity: f32,
    /// The tint and outline color of selected objects.
    pub selection_color: Color,
    /// The tint and outline color of the hovered object.
    pub hover_color: Color,
    /// The tint strength: the alpha the highlight color is blended with, in [0, 1].
    pub tint: f32,
    /// The outline width in pixels, at most [`MAX_OUTLINE_PX`]; 0 draws no outline.
    pub outline_px: u32,
    /// Whether lineweights are displayed; when off, lines whose width is a lineweight draw
    /// one pixel wide. Switching writes no scene buffer.
    pub lineweights: bool,
    /// The paper color of sheets: sheet backgrounds and the wipeout masks on a sheet.
    pub paper: Color,
    /// The chord tolerance of curve flattening in pixels, in `[MIN_CURVE_TOLERANCE_PX,
    /// MAX_CURVE_TOLERANCE_PX]`.
    pub curve_tolerance_px: f32,
    /// Whether silhouette edges are drawn with the feature edges in the modes that draw edges
    /// over faces (hidden line, shaded with edges and X-ray). Needs
    /// [`crate::SceneLimits::silhouette_edges`] when the geometry was added.
    pub silhouette_edges: bool,
    /// The largest projected error in pixels a level of detail may have; 0 always draws the
    /// finest level.
    pub lod_budget_px: f32,
    /// Whether items wholly outside the view are skipped before drawing and picking
    /// (CORE-GPU-018, CPU path). The image is the same either way; switching it off serves
    /// comparisons and tests.
    pub cull_items: bool,
}

/// The smallest chord tolerance of curve flattening, in pixels.
pub const MIN_CURVE_TOLERANCE_PX: f32 = 0.01;
/// The largest chord tolerance of curve flattening, in pixels.
pub const MAX_CURVE_TOLERANCE_PX: f32 = 16.0;

impl RenderSettings {
    /// The default settings.
    pub const DEFAULT: Self = Self {
        sample_count: 1,
        cull_back_faces: false,
        line_smoothing: true,
        background: Color::BLACK,
        lighting: Lighting::Headlight,
        ink: Ink::Authored,
        ambient: 0.25,
        plot_scale: 1.0,
        mode: ShadingMode::Shaded,
        look: Look::DEFAULT,
        edge_color: Color::BLACK,
        xray_opacity: 0.3,
        selection_color: Color::new(0.0, 0.45, 1.0, 1.0),
        hover_color: Color::new(1.0, 0.6, 0.0, 1.0),
        tint: 0.35,
        outline_px: 2,
        lineweights: true,
        paper: Color::WHITE,
        curve_tolerance_px: 0.5,
        silhouette_edges: false,
        lod_budget_px: 1.0,
        cull_items: true,
    };

    pub(crate) fn validate(&self) -> Result<()> {
        let unit = |v: f32| (0.0..=1.0).contains(&v);
        let colors = [
            self.background,
            self.edge_color,
            self.selection_color,
            self.hover_color,
            self.paper,
        ];
        let valid = matches!(self.sample_count, 1 | 4)
            && unit(self.ambient)
            && unit(self.xray_opacity)
            && unit(self.look.face_opacity)
            && unit(self.look.tint)
            && (0.0..=MAX_CONTOUR_PX).contains(&self.look.contour_px)
            && self.look.light.is_valid()
            && self
                .look
                .exposure
                .is_none_or(|e| e > 0.0 && e <= MAX_EXPOSURE)
            && unit(self.tint)
            && self.outline_px <= MAX_OUTLINE_PX
            && self.plot_scale > 0.0
            && self.plot_scale.is_finite()
            && (MIN_CURVE_TOLERANCE_PX..=MAX_CURVE_TOLERANCE_PX).contains(&self.curve_tolerance_px)
            && self.lod_budget_px.is_finite()
            && self.lod_budget_px >= 0.0
            && colors
                .iter()
                .all(|c| [c.r, c.g, c.b, c.a].iter().all(|v| v.is_finite()));
        if valid {
            Ok(())
        } else {
            Err(Error::new(codes::SETTINGS_INVALID))
        }
    }

    /// Whether the look adds edges to a mode that draws none.
    fn added_edges(&self) -> bool {
        self.look.edges
            && matches!(
                self.mode,
                ShadingMode::Shaded | ShadingMode::ConsistentColors
            )
    }

    /// The passes of a frame, in order: the mode's, with the edges the look adds.
    fn passes(&self) -> &'static [Pass] {
        if self.added_edges() {
            ShadingMode::ShadedWithEdges.passes()
        } else {
            self.mode.passes()
        }
    }

    /// The opacity of faces in this mode.
    fn face_opacity(&self) -> f32 {
        match self.mode {
            ShadingMode::XRay => self.xray_opacity,
            ShadingMode::Wireframe | ShadingMode::HiddenLine => 1.0,
            ShadingMode::Shaded
            | ShadingMode::ShadedWithEdges
            | ShadingMode::ConsistentColors
            | ShadingMode::Realistic => self.look.face_opacity,
        }
    }

    fn faces(&self) -> Option<Kind> {
        match self.mode.faces() {
            Some(Kind::Mesh) if self.look.face_opacity < 1.0 => Some(Kind::MeshXray),
            Some(Kind::MeshReal) if self.look.face_opacity < 1.0 => Some(Kind::MeshRealXray),
            faces => faces,
        }
    }

    /// The pipeline of the blended pass of faces with an opacity below 1.
    fn fade_kind(&self) -> Kind {
        if self.mode == ShadingMode::Realistic {
            Kind::MeshRealFade
        } else {
            Kind::MeshFade
        }
    }

    /// Whether a highlight tints faces, else edges: there are none in a wireframe, and through
    /// faces that a look lets shine through, the tints of all that lie behind each other would add
    /// up to a solid color.
    fn tints_faces(&self) -> bool {
        self.mode.faces().is_some()
            && (self.mode == ShadingMode::XRay || self.face_opacity() >= 1.0)
    }

    /// Whether faces have colors that light and shadow change.
    fn colored(&self) -> bool {
        !matches!(self.mode, ShadingMode::Wireframe | ShadingMode::HiddenLine)
    }

    fn casts_shadows(&self) -> bool {
        self.colored() && self.look.light.shadows > 0.0
    }

    /// Whether corners are darkened: what lies behind a face that shines through has none.
    fn darkens_corners(&self) -> bool {
        self.colored() && self.look.light.corners.strength > 0.0 && self.face_opacity() >= 1.0
    }

    /// Whether contours are drawn.
    fn contours(&self) -> bool {
        self.look.contour_px > 0.0 && self.mode.faces().is_some()
    }

    /// The color of the contours: the edge color, or a light one where faces show the dark
    /// background.
    fn contour_color(&self) -> Color {
        if self.mode == ShadingMode::HiddenLine && self.ink == Ink::OnDark {
            Color::new(0.8, 0.8, 0.8, 1.0)
        } else {
            self.edge_color
        }
    }
}

impl Default for RenderSettings {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Per-frame inputs beyond the scene and the settings. None of them writes a scene buffer.
#[derive(Debug, Clone, Copy, Default)]
pub struct FrameExtras<'a> {
    /// The object under the pointer, highlighted in the hover color over any selection.
    pub hovered: Option<ObjectId>,
    /// The selected objects, highlighted in the selection color. Unknown identifiers are
    /// ignored.
    pub selected: &'a [ObjectId],
    /// The overlay, drawn above everything.
    pub overlay: Option<&'a Overlay>,
    /// The display overrides of the view (CORE-GPU-016).
    pub overrides: Option<&'a DisplayOverrides>,
    /// The section planes and box of the view (CORE-GPU-024).
    pub section: Option<&'a Section>,
    /// The manipulator, drawn in the overlay (CORE-GPU-026).
    pub manipulator: Option<&'a Manipulator>,
}

/// The region of an identifier pass, in pixels of the image (x right, y down).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PickRegion {
    /// The left column.
    pub x: u32,
    /// The top row.
    pub y: u32,
    /// The width; at least 1.
    pub width: u32,
    /// The height; at least 1.
    pub height: u32,
    /// Lines are widened by this many pixels on each side, so a line within this distance of
    /// a pixel center covers it.
    pub tolerance_px: f32,
}

impl PickRegion {
    /// The single pixel `(x, y)`.
    #[must_use]
    pub fn pixel(x: u32, y: u32, tolerance_px: f32) -> Self {
        Self {
            x,
            y,
            width: 1,
            height: 1,
            tolerance_px,
        }
    }
}

/// What the identifier pass found: the item, and the element of it (the instance index of a
/// mesh item or the segment index of a line item, in path order).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PickHit {
    /// The item: object identifier and sub-item index.
    pub key: ItemKey,
    /// The instance or segment within the item.
    pub element: u32,
}

/// A rendered image: rows top to bottom, four bytes per pixel, sRGB-encoded color with
/// straight alpha.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `width * height * 4` bytes.
    pub rgba8: Vec<u8>,
}

impl Image {
    /// The pixel at `(x, y)`, or `None` outside the image.
    #[must_use]
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let at = usize::try_from((u64::from(y) * u64::from(self.width) + u64::from(x)) * 4).ok()?;
        let bytes = self.rgba8.get(at..at + 4)?;
        bytes.try_into().ok()
    }
}

/// A render pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Mesh,
    MeshDepth,
    MeshFade,
    MeshXray,
    MeshReal,
    MeshRealFade,
    MeshRealXray,
    MeshTint,
    MeshMask,
    MeshPick,
    /// Depth only, one sample: the shadow image and the depth that corners are found in.
    MeshCast,
    Edge,
    Silhouette,
    EdgeTint,
    Line,
    LineTint,
    LineMask,
    LinePick,
    OverlayLine,
    OverlayFill,
    Outline,
    Image,
    ContourMask,
    Contour,
}

#[derive(Debug)]
struct Shared {
    view_layout: wgpu::BindGroupLayout,
    outline_layout: wgpu::BindGroupLayout,
    contour_layout: wgpu::BindGroupLayout,
    view_pipeline: wgpu::PipelineLayout,
    outline_pipeline: wgpu::PipelineLayout,
    contour_pipeline: wgpu::PipelineLayout,
    image_pipeline: wgpu::PipelineLayout,
    mesh: wgpu::ShaderModule,
    line: wgpu::ShaderModule,
    overlay: wgpu::ShaderModule,
    outline: wgpu::ShaderModule,
    contour: wgpu::ShaderModule,
    /// Stands for a depth image that a view does not use.
    no_depth: wgpu::TextureView,
    /// Stands for the image of faces that no image covers.
    no_image: wgpu::BindGroup,
    shadow_sampler: wgpu::Sampler,
}

/// Pipelines and per-frame resources on one device.
#[derive(Debug)]
pub struct Renderer {
    gpu: Gpu,
    shared: Option<Shared>,
    /// The sample count and culling the cached pipelines were built for.
    key: (u32, bool),
    /// The pipelines by kind; the flag selects the variant that culls per fragment.
    pipelines: HashMap<(Kind, bool), wgpu::RenderPipeline>,
    /// The shadow image of the last frame with shadows and what it was drawn from.
    shadow: Option<(ShadowKey, SunView, wgpu::TextureView)>,
}

/// The depth images the scene shaders read.
#[derive(Clone, Copy, Default)]
struct Depths<'a> {
    shadow: Option<&'a wgpu::TextureView>,
    seen: Option<&'a wgpu::TextureView>,
}

fn attributes(offset_location: u32, formats: &[wgpu::VertexFormat]) -> Vec<wgpu::VertexAttribute> {
    let mut offset = 0;
    formats
        .iter()
        .zip(offset_location..)
        .map(|(format, location)| {
            let attribute = wgpu::VertexAttribute {
                format: *format,
                offset,
                shader_location: location,
            };
            offset += format.size();
            attribute
        })
        .collect()
}

fn narrow(value: f64) -> f32 {
    #[allow(clippy::cast_possible_truncation)] // Narrowing to the GPU's precision is the intent.
    let narrowed = value as f32;
    narrowed
}

fn color4(c: Color) -> [f32; 4] {
    [c.r, c.g, c.b, c.a]
}

/// The view uniform shared by all scene shaders (1088 bytes).
#[derive(Debug, Clone, Copy)]
struct ViewUniform {
    view_proj: [f32; 16],
    light: [f32; 4],
    viewport: [f32; 4],
    shading: [f32; 4],
    edge_color: [f32; 4],
    highlight: [f32; 4],
    codes: [u32; 4],
    background: [f32; 4],
    paper: [f32; 4],
    /// x: lineweight display; y: pixels per item unit at clip w = 1; z: perspective;
    /// w: the ink.
    draft: [f32; 4],
    section: SectionUniform,
    /// x: two-pass transparency; y: identifier pass; z: the object style is in use.
    over: [f32; 4],
    object_style: GpuStyle,
    /// Category styles: per category a color and `(opacity, hidden, ghost, 0)`.
    styles: [GpuStyle; crate::display::CATEGORIES],
    light_of_view: LightUniform,
}

impl ViewUniform {
    fn bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(1088);
        for v in self
            .view_proj
            .iter()
            .chain(&self.light)
            .chain(&self.viewport)
            .chain(&self.shading)
            .chain(&self.edge_color)
            .chain(&self.highlight)
        {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for v in self.codes {
            out.extend_from_slice(&v.to_le_bytes());
        }
        let section = &self.section;
        for v in self
            .background
            .iter()
            .chain(&self.paper)
            .chain(&self.draft)
            .chain(&section.counts)
            .chain(&section.cap_color)
            .chain(section.planes.iter().flatten())
            .chain(&section.box_min)
            .chain(&section.box_max)
            .chain(&section.hatch)
            .chain(&section.hatch_color)
            .chain(&self.over)
            .chain(self.object_style.iter().flatten())
            .chain(self.styles.iter().flatten().flatten())
            .chain(&self.light_of_view.shadow)
            .chain(&self.light_of_view.sun)
            .chain(&self.light_of_view.tone)
            .chain(&self.light_of_view.corners)
            .chain(&self.light_of_view.fade)
        {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out
    }

    /// Sets the per-view state: category styles, section, and the passes it needs. `translucent`
    /// when an override or an instance color has an opacity below 1.
    fn with_view_state(
        mut self,
        eye: &arc_base::math::Point3,
        resolved: &ResolvedOverrides,
        section: Option<&Section>,
        (picking, translucent): (bool, bool),
    ) -> Result<Self> {
        self.styles = resolved.table;
        self.section = section.map_or(Ok(SectionUniform::NONE), |s| s.resolve(eye))?;
        // Faces of these modes have colors that caps and translucency apply to.
        let colored = self.shading[1] >= 1.0;
        if !colored || picking {
            self.section.counts[2] = 0.0;
        }
        self.over[0] = f32::from(u8::from(translucent && colored && !picking));
        self.over[1] = f32::from(u8::from(picking));
        Ok(self)
    }

    /// This uniform for the draws of one object style.
    fn with_object_style(mut self, style: GpuStyle) -> Self {
        self.object_style = style;
        self.over[2] = 1.0;
        self
    }

    /// This uniform for a highlight draw: tint color and mask code.
    fn highlighted(mut self, color: Color, strength: f32, code: u32) -> Self {
        self.highlight = [color.r, color.g, color.b, strength];
        self.codes[0] = code;
        self
    }
}

/// Everything a color frame needs besides the scene.
struct ColorFrame<'a> {
    /// Whether back faces are culled: by the rasterizer, or per fragment for mirrored items.
    cull: bool,
    width: u32,
    height: u32,
    samples: u32,
    settings: &'a RenderSettings,
    base: ViewUniform,
    selected: Vec<ObjectId>,
    hovered: Option<ObjectId>,
    overlay: Option<Resolved>,
    resolved: ResolvedOverrides,
}

impl ColorFrame<'_> {
    /// The pipelines the frame needs; `images` when the scene has images.
    fn kinds(&self, images: bool) -> Vec<Kind> {
        let faces = self.settings.faces();
        let mut kinds = vec![Kind::Line];
        kinds.extend(faces);
        if faces.is_some() && images {
            kinds.push(Kind::Image);
        }
        if self.settings.casts_shadows() || self.settings.darkens_corners() {
            kinds.push(Kind::MeshCast);
        }
        if self.base.over[0] > 0.5 {
            kinds.push(self.settings.fade_kind());
        }
        if self.settings.passes().contains(&Pass::Edges) {
            kinds.push(Kind::Edge);
            if self.settings.silhouette_edges && faces.is_some() {
                kinds.push(Kind::Silhouette);
            }
        }
        if self.settings.contours() {
            kinds.extend([Kind::MeshPick, Kind::ContourMask, Kind::Contour]);
        }
        if !self.selected.is_empty() || self.hovered.is_some() {
            let tint = if self.settings.tints_faces() {
                Kind::MeshTint
            } else {
                Kind::EdgeTint
            };
            kinds.extend([tint, Kind::LineTint, Kind::MeshMask, Kind::LineMask]);
            if self.settings.outline_px > 0 {
                kinds.push(Kind::Outline);
            }
        }
        if self.overlay.is_some() {
            kinds.extend([Kind::OverlayLine, Kind::OverlayFill]);
        }
        kinds
    }
}

impl Renderer {
    /// Creates a renderer on `gpu`. Pipelines are built on first use.
    #[must_use]
    pub fn new(gpu: &Gpu) -> Self {
        Self {
            gpu: gpu.clone(),
            shared: None,
            key: (0, false),
            pipelines: HashMap::new(),
            shadow: None,
        }
    }

    /// Builds the pipelines in `kinds` that are not cached for `samples` and `cull`. Runs
    /// inside the caller's error scope.
    fn ensure(&mut self, samples: u32, cull: bool, kinds: &[Kind]) {
        let device = self.gpu.device();
        if self.key != (samples, cull) {
            self.pipelines.clear();
            self.key = (samples, cull);
        }
        let shared = self
            .shared
            .get_or_insert_with(|| build_shared(device, self.gpu.queue()));
        for kind in kinds {
            for fragment in [false, true] {
                if fragment && !(cull && culls_mesh(*kind)) {
                    continue;
                }
                self.pipelines.entry((*kind, fragment)).or_insert_with(|| {
                    build_pipeline(device, shared, *kind, samples, cull, fragment)
                });
            }
        }
    }

    fn pipeline(&self, kind: Kind, fragment: bool) -> Result<&wgpu::RenderPipeline> {
        self.pipelines
            .get(&(kind, fragment))
            .ok_or_else(|| Error::new(codes::VALIDATION))
    }

    /// Draws the mesh items of a pass with the pipeline of `kind`. Under culling, an item with a
    /// mirrored instance is drawn with the variant that culls per fragment: the rasterizer would
    /// cull the front faces of a mirrored instance.
    fn draw_mesh_items<'a>(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        scene: &Scene,
        kind: Kind,
        items: impl Iterator<Item = &'a ItemEntry>,
        cull: bool,
        edges: bool,
    ) -> Result<()> {
        let split = cull && culls_mesh(kind);
        let painted = matches!(
            kind,
            Kind::Mesh
                | Kind::MeshDepth
                | Kind::MeshFade
                | Kind::MeshXray
                | Kind::MeshReal
                | Kind::MeshRealFade
                | Kind::MeshRealXray
        );
        let no_image = &self
            .shared
            .as_ref()
            .ok_or_else(|| Error::new(codes::VALIDATION))?
            .no_image;
        let (mut plain, mut mirrored) = (Vec::new(), Vec::new());
        // The faces of images are drawn by `draw_images`.
        for item in items.filter(|i| !(painted && i.image.is_some())) {
            if split && item.mirrored {
                mirrored.push(item);
            } else {
                plain.push(item);
            }
        }
        for (fragment, group) in [(false, plain), (true, mirrored)] {
            if group.is_empty() {
                continue;
            }
            pass.set_pipeline(self.pipeline(kind, fragment)?);
            if !painted {
                draw_meshes(pass, scene, group.into_iter(), edges)?;
                continue;
            }
            let (covered, bare): (Vec<_>, Vec<_>) =
                group.into_iter().partition(|i| i.surface.is_some());
            pass.set_bind_group(1, no_image, &[]);
            draw_meshes(pass, scene, bare.into_iter(), edges)?;
            for item in covered {
                if let Some(image) = &item.surface {
                    pass.set_bind_group(1, &image.group, &[]);
                    draw_meshes(pass, scene, std::iter::once(item), edges)?;
                }
            }
        }
        Ok(())
    }

    /// Draws the image items in `items` in order, over the faces that are there.
    fn draw_images(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        scene: &Scene,
        items: &[&ItemEntry],
    ) -> Result<()> {
        for item in items {
            if let Some(image) = &item.image {
                pass.set_pipeline(self.pipeline(Kind::Image, false)?);
                pass.set_bind_group(1, &image.group, &[]);
                draw_meshes(pass, scene, std::iter::once(*item), false)?;
            }
        }
        Ok(())
    }

    fn view_bind_group(&self, uniform: &ViewUniform) -> Result<wgpu::BindGroup> {
        self.lit_bind_group(uniform, Depths::default())
    }

    fn lit_bind_group(&self, uniform: &ViewUniform, depths: Depths<'_>) -> Result<wgpu::BindGroup> {
        let shared = self
            .shared
            .as_ref()
            .ok_or_else(|| Error::new(codes::VALIDATION))?;
        let bytes = uniform.bytes();
        let device = self.gpu.device();
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("arc-gpu view"),
            size: bytes.len() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.gpu.queue().write_buffer(&buffer, 0, &bytes);
        Ok(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("arc-gpu view"),
            layout: &shared.view_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(
                        depths.shadow.unwrap_or(&shared.no_depth),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&shared.shadow_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(
                        depths.seen.unwrap_or(&shared.no_depth),
                    ),
                },
            ],
        }))
    }

    /// Validates the settings and the image size and returns the sample count to use.
    fn check(
        &self,
        scene: &Scene,
        width: u32,
        height: u32,
        settings: &RenderSettings,
    ) -> Result<u32> {
        settings.validate()?;
        let max_side = scene
            .limits()
            .max_image_side
            .min(self.gpu.device().limits().max_texture_dimension_2d);
        if width == 0 || height == 0 || width > max_side || height > max_side {
            return Err(Error::new(codes::LIMIT_EXCEEDED).with_detail("limit", "max_image_side"));
        }
        if !settings.look.smooth {
            return Ok(1);
        }
        Ok(settings.sample_count.min(self.gpu.report().max_samples))
    }

    /// The camera translation origin and the view uniform of `frame` for an image of
    /// `width × height`, remapped by `window`, with a viewport of `viewport` pixels.
    #[allow(clippy::too_many_arguments)]
    fn view_uniform(
        scene: &Scene,
        frame: &ViewFrame,
        width: u32,
        height: u32,
        settings: &RenderSettings,
        window: &Matrix4,
        viewport: (u32, u32),
    ) -> Result<(arc_base::math::Point3, ViewUniform, f64, CullView)> {
        let aspect = f64::from(width) / f64::from(height);
        let bounds = scene
            .items()
            .map(|item| sphere_depth(frame, &item.origin, item.radius))
            .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)));
        let (eye, depth) = depth_origin(frame, bounds);
        let camera = camera_data(frame, aspect, depth, window)?;
        let cull = CullView {
            clip: clip_matrix(frame, aspect, depth),
            eye,
            pixel: [2.0 / f64::from(width), 2.0 / f64::from(height)],
            extra_px: 0.0,
        };
        let unit_px = camera.y_scale * f64::from(height) * 0.5;
        let paper = narrow(settings.plot_scale * unit_px);
        let smoothing = if settings.line_smoothing && settings.look.smooth {
            1.0
        } else {
            0.0
        };
        let mode = settings.mode;
        #[allow(clippy::cast_precision_loss)] // Sides are at most the texture limit.
        let uniform = ViewUniform {
            view_proj: camera.view_proj,
            light: [
                camera.light[0],
                camera.light[1],
                camera.light[2],
                settings.ambient,
            ],
            viewport: [viewport.0 as f32, viewport.1 as f32, paper, smoothing],
            shading: [
                match (mode, settings.lighting) {
                    (ShadingMode::ConsistentColors, _) => 0.0,
                    (_, Lighting::Headlight) => 1.0,
                    (_, Lighting::Soft) => 2.0,
                },
                settings.face_opacity(),
                if mode == ShadingMode::ShadedWithEdges || settings.added_edges() {
                    1.0
                } else {
                    0.0
                },
                0.0,
            ],
            edge_color: color4(settings.edge_color),
            highlight: [0.0; 4],
            codes: [0; 4],
            background: color4(settings.background),
            paper: color4(settings.paper),
            draft: [
                if settings.lineweights { 1.0 } else { 0.0 },
                narrow(unit_px),
                f32::from(u8::from(matches!(
                    frame.projection(),
                    Projection::Perspective { .. }
                ))),
                match settings.ink {
                    Ink::Authored => 0.0,
                    Ink::OnDark => 1.0,
                    Ink::OnLight => 2.0,
                },
            ],
            section: SectionUniform::NONE,
            over: [0.0; 4],
            object_style: [[0.0; 4]; 2],
            styles: [[[0.0; 4]; 2]; crate::display::CATEGORIES],
            light_of_view: LightUniform::new(
                &settings.look.light,
                frame,
                aspect,
                depth,
                bounds.map_or(depth, |(low, high)| {
                    let shift = (eye - frame.eye()).dot(&frame.forward());
                    (low - shift, high - shift)
                }),
            )
            .with_exposure(settings.look.exposure),
        };
        Ok((eye, uniform, unit_px, cull))
    }

    /// Renders `scene` seen through `frame` into an image of `width × height` pixels in the
    /// settings' shading mode, without highlights or overlay. The result is deterministic for
    /// a given adapter.
    ///
    /// # Errors
    ///
    /// As [`Renderer::render_with`].
    pub fn render_to_image(
        &mut self,
        scene: &mut Scene,
        frame: &ViewFrame,
        width: u32,
        height: u32,
        settings: &RenderSettings,
    ) -> Result<Image> {
        self.render_with(
            scene,
            frame,
            width,
            height,
            settings,
            &FrameExtras::default(),
        )
    }

    /// Renders `scene` seen through `frame` with the highlights and overlay of `extras`.
    ///
    /// # Errors
    ///
    /// `gpu.settings.invalid` for invalid settings; `gpu.limit.exceeded` for a zero size or a
    /// side above the scene limit or the device's texture limit, or an overlay beyond the
    /// limits; overlay errors (see [`Overlay`]); `gpu.precision.insufficient` when the view
    /// cannot be represented in `f32`; `gpu.timeout`, `gpu.readback.failed`,
    /// `gpu.device.lost`, `gpu.out_of_memory` and `gpu.validation` from the device.
    pub fn render_with(
        &mut self,
        scene: &mut Scene,
        frame: &ViewFrame,
        width: u32,
        height: u32,
        settings: &RenderSettings,
        extras: &FrameExtras<'_>,
    ) -> Result<Image> {
        let (_, rgba8) = self.draw(scene, frame, (width, height), settings, extras, true)?;
        Ok(Image {
            width,
            height,
            rgba8: rgba8.unwrap_or_default(),
        })
    }

    /// Renders a frame into a new color texture that can be sampled and copied, and reads it
    /// back when `readback` is set. Without readback the call returns once the device has
    /// finished the frame, so at most one frame is in flight.
    pub(crate) fn draw(
        &mut self,
        scene: &mut Scene,
        frame: &ViewFrame,
        (width, height): (u32, u32),
        settings: &RenderSettings,
        extras: &FrameExtras<'_>,
        readback: bool,
    ) -> Result<(wgpu::Texture, Option<Vec<u8>>)> {
        let samples = self.check(scene, width, height, settings)?;
        let (eye, base, unit_px, cull) = Self::view_uniform(
            scene,
            frame,
            width,
            height,
            settings,
            &Matrix4::identity(),
            (width, height),
        )?;
        let resolved = ResolvedOverrides::new(extras.overrides, scene.limits().max_objects)?;
        let translucent =
            resolved.translucent || scene.items_with_object().any(|(_, i)| i.translucent);
        let base = base.with_view_state(&eye, &resolved, extras.section, (false, translucent))?;
        let manipulated;
        let overlay = match extras.manipulator {
            Some(m) => {
                let mut o = extras.overlay.cloned().unwrap_or_default();
                m.append_to(&mut o, frame, (width, height))?;
                manipulated = o;
                Some(&manipulated)
            }
            None => extras.overlay,
        };
        let overlay = overlay
            .map(|o| o.resolve(frame, width, height, scene.limits()))
            .transpose()?;
        let mut selected: Vec<ObjectId> = extras
            .selected
            .iter()
            .filter(|id| !scene.object_items(id).is_empty() && resolved.visible(id))
            .copied()
            .collect();
        selected.sort_unstable();
        selected.dedup();
        // Caps are the back faces that show through a cut, so they must not be culled.
        let capping = extras
            .section
            .is_some_and(|s| s.cap_color.is_some() && !s.is_empty());
        let mut plan = ColorFrame {
            cull: settings.cull_back_faces && !capping,
            width,
            height,
            samples,
            settings,
            base,
            selected,
            hovered: extras
                .hovered
                .filter(|id| !scene.object_items(id).is_empty() && resolved.visible(id)),
            overlay,
            resolved,
        };
        let clips = Clips {
            frame,
            image: (width, height),
            region: (0, 0, width, height),
        };
        let gpu = self.gpu.clone();
        gpu.scoped(|| {
            refresh_curves(scene, frame, unit_px, settings)?;
            refresh_levels(scene, frame, unit_px, settings);
            scene.cull(settings.cull_items.then_some(&cull));
            scene.prepare_frame(&eye)?;
            let kinds = plan.kinds(!scene.textures.is_empty());
            self.ensure(samples, plan.cull, &kinds);
            if settings.casts_shadows() {
                let light = &settings.look.light;
                let key = ShadowKey::new(scene, light, extras.section, extras.overrides);
                if self.shadow.as_ref().is_none_or(|(k, ..)| *k != key) {
                    self.shadow = None;
                    self.shadow = self.draw_shadows(scene, &plan, &eye, key)?;
                }
                if let Some((_, view, _)) = &self.shadow {
                    plan.base.light_of_view =
                        plan.base
                            .light_of_view
                            .with_shadows(light.shadows, view, &eye)?;
                }
            } else {
                self.shadow = None;
            }
            let (texture, encoder) = self.encode_color(scene, &plan, &clips)?;
            if readback {
                let rgba8 = read_texture(&self.gpu, encoder, &texture, width, height)?;
                return Ok((texture, Some(rgba8)));
            }
            self.gpu.queue().submit([encoder.finish()]);
            let done = Arc::new(OnceLock::new());
            let signal = Arc::clone(&done);
            self.gpu.queue().on_submitted_work_done(move || {
                let _ = signal.set(());
            });
            wait(&self.gpu, &done)?;
            Ok((texture, None))
        })
    }

    /// Draws the scene as the sun sees it; `None` when nothing casts a shadow.
    fn draw_shadows(
        &self,
        scene: &Scene,
        plan: &ColorFrame<'_>,
        eye: &arc_base::math::Point3,
        key: ShadowKey,
    ) -> Result<Option<(ShadowKey, SunView, wgpu::TextureView)>> {
        let device = self.gpu.device();
        let side = SHADOW_SIDE.min(device.limits().max_texture_dimension_2d);
        let light = &plan.settings.look.light;
        let Some(view) = SunView::new(light, scene, &plan.resolved, side) else {
            return Ok(None);
        };
        let mut uniform = plan.base;
        uniform.view_proj = uniform
            .light_of_view
            .with_shadows(light.shadows, &view, eye)?
            .shadow;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("arc-gpu shadows"),
        });
        let image = self.encode_depth(
            scene,
            &uniform,
            &plan.resolved.casters(scene),
            (side, side),
            &mut encoder,
        )?;
        self.gpu.queue().submit([encoder.finish()]);
        Ok(Some((key, view, image)))
    }

    /// Draws the depth of the opaque faces of `groups` as `uniform` sees them, one sample a pixel.
    fn encode_depth(
        &self,
        scene: &Scene,
        uniform: &ViewUniform,
        groups: &[(Option<GpuStyle>, Vec<&ItemEntry>)],
        size: (u32, u32),
        encoder: &mut wgpu::CommandEncoder,
    ) -> Result<wgpu::TextureView> {
        let view = texture(
            self.gpu.device(),
            "arc-gpu depth image",
            size,
            1,
            DEPTH_FORMAT,
            wgpu::TextureUsages::TEXTURE_BINDING,
        )
        .create_view(&wgpu::TextureViewDescriptor::default());
        // As in the identifier pass, ghosts are left out.
        let mut uniform = *uniform;
        uniform.over[1] = 1.0;
        let base = self.view_bind_group(&uniform)?;
        let binds = groups
            .iter()
            .map(|(style, _)| {
                style
                    .map(|s| self.view_bind_group(&uniform.with_object_style(s)))
                    .transpose()
            })
            .collect::<Result<Vec<_>>>()?;
        let mut keep = depth_attachment(&view);
        if let Some(ops) = &mut keep.depth_ops {
            ops.store = wgpu::StoreOp::Store;
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("arc-gpu depth image"),
            color_attachments: &[],
            depth_stencil_attachment: Some(keep),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(self.pipeline(Kind::MeshCast, false)?);
        draw_styled(&mut pass, groups, &binds, &base, |p, items| {
            let items = items.iter().copied().filter(|i| i.image.is_none());
            draw_meshes(p, scene, items, false)
        })?;
        drop(pass);
        Ok(view)
    }

    #[allow(clippy::too_many_lines)] // The passes of a frame, in order.
    fn encode_color(
        &self,
        scene: &Scene,
        plan: &ColorFrame<'_>,
        clips: &Clips<'_>,
    ) -> Result<(wgpu::Texture, wgpu::CommandEncoder)> {
        let device = self.gpu.device();
        let settings = plan.settings;
        let (width, height) = (plan.width, plan.height);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("arc-gpu frame"),
        });
        // The visible items by object style; each style has its own bind group.
        let styled = plan.resolved.groups(scene, false);
        let seen = settings
            .darkens_corners()
            .then(|| self.encode_depth(scene, &plan.base, &styled, (width, height), &mut encoder))
            .transpose()?;
        let depths = Depths {
            shadow: self.shadow.as_ref().map(|(_, _, image)| image),
            seen: seen.as_ref(),
        };
        let base = self.lit_bind_group(&plan.base, depths)?;
        let selection = self.view_bind_group(&plan.base.highlighted(
            settings.selection_color,
            settings.tint * settings.look.tint,
            MASK_SELECTED,
        ))?;
        let hover = self.view_bind_group(&plan.base.highlighted(
            settings.hover_color,
            settings.tint * settings.look.tint,
            MASK_HOVERED,
        ))?;
        let highlighted = !plan.selected.is_empty() || plan.hovered.is_some();
        let style_binds = styled
            .iter()
            .map(|(style, _)| {
                style
                    .map(|s| self.lit_bind_group(&plan.base.with_object_style(s), depths))
                    .transpose()
            })
            .collect::<Result<Vec<_>>>()?;
        let visible: Vec<&ItemEntry> = styled
            .iter()
            .flat_map(|(_, items)| items.iter().copied())
            .collect();
        let groups: [(&[ObjectId], &wgpu::BindGroup); 2] = [
            (&plan.selected, &selection),
            (plan.hovered.as_slice(), &hover),
        ];
        let resolved_texture = texture(
            device,
            "arc-gpu color",
            (width, height),
            1,
            COLOR_FORMAT,
            wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::TEXTURE_BINDING,
        );
        let resolved = resolved_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let multisampled = (plan.samples > 1).then(|| {
            texture(
                device,
                "arc-gpu color (multisampled)",
                (width, height),
                plan.samples,
                COLOR_FORMAT,
                wgpu::TextureUsages::empty(),
            )
            .create_view(&wgpu::TextureViewDescriptor::default())
        });
        let depth = texture(
            device,
            "arc-gpu depth",
            (width, height),
            plan.samples,
            DEPTH_FORMAT,
            wgpu::TextureUsages::empty(),
        )
        .create_view(&wgpu::TextureViewDescriptor::default());

        // The highlight mask: whole objects, regardless of depth, hover over selection.
        let outline = if highlighted && settings.outline_px > 0 {
            let mask_texture = texture(
                device,
                "arc-gpu highlight mask",
                (width, height),
                1,
                MASK_FORMAT,
                wgpu::TextureUsages::TEXTURE_BINDING,
            );
            let mask = mask_texture.create_view(&wgpu::TextureViewDescriptor::default());
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("arc-gpu highlight mask"),
                    color_attachments: &[Some(attachment(&mask, None, wgpu::Color::TRANSPARENT))],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                for (objects, group) in groups {
                    pass.set_bind_group(0, group, &[]);
                    let items = || objects.iter().flat_map(|id| scene.object_items(id));
                    pass.set_pipeline(self.pipeline(Kind::MeshMask, false)?);
                    draw_meshes(&mut pass, scene, items(), false)?;
                    pass.set_pipeline(self.pipeline(Kind::LineMask, false)?);
                    draw_lines(&mut pass, scene, items(), clips)?;
                }
            }
            Some(self.outline_bind_group(
                &mask,
                [settings.selection_color, settings.hover_color],
                [i32::try_from(settings.outline_px).unwrap_or(0), 0, 0, 0],
            )?)
        } else {
            None
        };

        let contours = if settings.contours() {
            Some(self.encode_contours(scene, plan, &mut encoder)?)
        } else {
            None
        };

        let overlay = plan.overlay.as_ref().map(|o| overlay_buffers(device, o));
        {
            let (view, resolve_target) = match &multisampled {
                Some(ms) => (ms, Some(&resolved)),
                None => (&resolved, None),
            };
            let b = settings.background;
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("arc-gpu frame"),
                color_attachments: &[Some(attachment(
                    view,
                    resolve_target,
                    wgpu::Color {
                        r: f64::from(b.r * b.a),
                        g: f64::from(b.g * b.a),
                        b: f64::from(b.b * b.a),
                        a: f64::from(b.a),
                    },
                ))],
                depth_stencil_attachment: Some(depth_attachment(&depth)),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &base, &[]);
            let faces = settings.faces();
            for step in settings.passes() {
                match step {
                    Pass::Meshes => {
                        if let Some(kind) = faces {
                            draw_styled(&mut pass, &styled, &style_binds, &base, |p, items| {
                                self.draw_mesh_items(
                                    p,
                                    scene,
                                    kind,
                                    items.iter().copied(),
                                    plan.cull,
                                    false,
                                )
                            })?;
                            // Faces with an opacity below 1 blend over the opaque ones.
                            if plan.base.over[0] > 0.5 {
                                draw_styled(
                                    &mut pass,
                                    &styled,
                                    &style_binds,
                                    &base,
                                    |p, items| {
                                        // Without overrides only transparent colors blend.
                                        let all = plan.resolved.translucent;
                                        let items = items.iter().copied();
                                        self.draw_mesh_items(
                                            p,
                                            scene,
                                            settings.fade_kind(),
                                            items.filter(|i| all || i.translucent),
                                            plan.cull,
                                            false,
                                        )
                                    },
                                )?;
                            }
                            draw_styled(&mut pass, &styled, &style_binds, &base, |p, items| {
                                self.draw_images(p, scene, items)
                            })?;
                        }
                    }
                    Pass::Edges => {
                        pass.set_pipeline(self.pipeline(Kind::Edge, false)?);
                        draw_styled(&mut pass, &styled, &style_binds, &base, |p, items| {
                            // Faces without shading are told apart by their edges alone.
                            let lit = matches!(
                                settings.mode,
                                ShadingMode::ShadedWithEdges | ShadingMode::Shaded
                            );
                            let items = items.iter().copied().filter(|i| !(lit && i.crowded));
                            draw_meshes(p, scene, items, true)
                        })?;
                        if settings.silhouette_edges && faces.is_some() {
                            pass.set_pipeline(self.pipeline(Kind::Silhouette, false)?);
                            draw_styled(&mut pass, &styled, &style_binds, &base, |p, items| {
                                draw_silhouettes(p, scene, items.iter().copied())
                            })?;
                        }
                    }
                    Pass::Lines => {
                        // The contours lie over faces and edges, under the lines of drawings.
                        if let Some(group) = &contours {
                            pass.set_pipeline(self.pipeline(Kind::Contour, false)?);
                            pass.set_bind_group(0, group, &[]);
                            pass.draw(0..3, 0..1);
                            pass.set_bind_group(0, &base, &[]);
                        }
                        pass.set_pipeline(self.pipeline(Kind::Line, false)?);
                        draw_lines(&mut pass, scene, visible.iter().copied(), clips)?;
                    }
                    Pass::Tint => {
                        if !highlighted {
                            continue;
                        }
                        for (objects, group) in groups {
                            pass.set_bind_group(0, group, &[]);
                            let items = || objects.iter().flat_map(|id| scene.object_items(id));
                            let (kind, edges) = if settings.tints_faces() {
                                (Kind::MeshTint, false)
                            } else {
                                (Kind::EdgeTint, true)
                            };
                            self.draw_mesh_items(
                                &mut pass,
                                scene,
                                kind,
                                items(),
                                plan.cull,
                                edges,
                            )?;
                            pass.set_pipeline(self.pipeline(Kind::LineTint, false)?);
                            draw_lines(&mut pass, scene, items(), clips)?;
                        }
                        pass.set_bind_group(0, &base, &[]);
                    }
                    Pass::Outline => {
                        if let Some(group) = &outline {
                            pass.set_pipeline(self.pipeline(Kind::Outline, false)?);
                            pass.set_bind_group(0, group, &[]);
                            pass.draw(0..3, 0..1);
                            pass.set_bind_group(0, &base, &[]);
                        }
                    }
                    Pass::Overlay => {
                        let (Some((segments, zeros, fill)), Some(o)) = (&overlay, &plan.overlay)
                        else {
                            continue;
                        };
                        if let Some(fill) = fill {
                            pass.set_pipeline(self.pipeline(Kind::OverlayFill, false)?);
                            pass.set_vertex_buffer(0, fill.slice(..));
                            pass.draw(0..o.fill_vertices, 0..1);
                        }
                        if let (Some(segments), Some(zeros)) = (segments, zeros) {
                            pass.set_pipeline(self.pipeline(Kind::OverlayLine, false)?);
                            pass.set_vertex_buffer(0, segments.slice(..));
                            pass.set_vertex_buffer(1, zeros.slice(..));
                            pass.draw(0..6, 0..o.segment_count);
                        }
                    }
                }
            }
        }
        Ok((resolved_texture, encoder))
    }

    /// Marks the pixels of the contours: the depth of what is seen, one sample per pixel, and the
    /// places where it ends. Returns the bind group that draws them.
    fn encode_contours(
        &self,
        scene: &Scene,
        plan: &ColorFrame<'_>,
        encoder: &mut wgpu::CommandEncoder,
    ) -> Result<wgpu::BindGroup> {
        let device = self.gpu.device();
        let shared = self
            .shared
            .as_ref()
            .ok_or_else(|| Error::new(codes::VALIDATION))?;
        let size = (plan.width, plan.height);
        let target = |label, format, usage| {
            texture(device, label, size, 1, format, usage)
                .create_view(&wgpu::TextureViewDescriptor::default())
        };
        let sampled = wgpu::TextureUsages::TEXTURE_BINDING;
        let ids = target(
            "arc-gpu contour faces",
            PICK_FORMAT,
            wgpu::TextureUsages::empty(),
        );
        let depth = target("arc-gpu contour depth", DEPTH_FORMAT, sampled);
        let mask = target("arc-gpu contour mask", MASK_FORMAT, sampled);
        // As in the identifier pass, ghosts are left out.
        let mut uniform = plan.base;
        uniform.over[1] = 1.0;
        let group = self.view_bind_group(&uniform)?;
        {
            let mut keep = depth_attachment(&depth);
            if let Some(ops) = &mut keep.depth_ops {
                ops.store = wgpu::StoreOp::Store;
            }
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("arc-gpu contour depth"),
                color_attachments: &[Some(attachment(&ids, None, wgpu::Color::TRANSPARENT))],
                depth_stencil_attachment: Some(keep),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &group, &[]);
            let solid = plan.resolved.groups(scene, true);
            let items = solid.iter().flat_map(|(_, i)| i.iter().copied());
            self.draw_mesh_items(&mut pass, scene, Kind::MeshPick, items, plan.cull, false)?;
        }
        let depths = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("arc-gpu contour depth"),
            layout: &shared.contour_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&depth),
            }],
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("arc-gpu contour mask"),
                color_attachments: &[Some(attachment(&mask, None, wgpu::Color::TRANSPARENT))],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(self.pipeline(Kind::ContourMask, false)?);
            pass.set_bind_group(0, &depths, &[]);
            pass.draw(0..3, 0..1);
        }
        let look = &plan.settings.look;
        // At most MAX_CONTOUR_PX, checked with the settings.
        #[allow(clippy::cast_possible_truncation)]
        let (reach, half_width) = (
            (look.contour_px * 0.5 + 0.5).ceil() as i32,
            (look.contour_px * 128.0) as i32,
        );
        self.outline_bind_group(
            &mask,
            [plan.settings.contour_color(); 2],
            [reach, half_width, i32::from(look.smooth), 0],
        )
    }

    /// The bind group of a full-image pass over `mask` with two colors and the values of the
    /// shader's `radius`.
    fn outline_bind_group(
        &self,
        mask: &wgpu::TextureView,
        colors: [Color; 2],
        radius: [i32; 4],
    ) -> Result<wgpu::BindGroup> {
        let shared = self
            .shared
            .as_ref()
            .ok_or_else(|| Error::new(codes::VALIDATION))?;
        let device = self.gpu.device();
        let mut bytes = Vec::with_capacity(48);
        for v in colors.map(color4).as_flattened() {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        for v in radius {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("arc-gpu outline"),
            size: bytes.len() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.gpu.queue().write_buffer(&buffer, 0, &bytes);
        Ok(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("arc-gpu outline"),
            layout: &shared.outline_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(mask),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: buffer.as_entire_binding(),
                },
            ],
        }))
    }

    /// Runs the identifier pass for `region` of an image of `width × height` pixels and
    /// returns the distinct hits in it, sorted. Only the region is rendered, into a target of
    /// its size at the same pixel scale. Faces are picked in every shading mode; meshes are
    /// drawn first with depth writes, then lines (widened by the region's tolerance) where
    /// they are not behind a face, so a visible line wins over the face it lies on. A pixel
    /// shows the nearest face or, among lines, the last drawn one. A pick counts as a frame for
    /// write accounting.
    ///
    /// # Errors
    ///
    /// `gpu.pick.invalid` for an empty region, a region outside the image or a tolerance that
    /// is negative, not finite or above `max_line_width_px`; `gpu.limit.exceeded` when an
    /// instance pool is too large for identifier values; otherwise as
    /// [`Renderer::render_with`].
    pub fn pick(
        &mut self,
        scene: &mut Scene,
        frame: &ViewFrame,
        width: u32,
        height: u32,
        settings: &RenderSettings,
        region: &PickRegion,
    ) -> Result<Vec<PickHit>> {
        self.pick_with(
            scene,
            frame,
            (width, height),
            settings,
            region,
            &FrameExtras::default(),
        )
    }

    /// As [`Renderer::pick`] for a view with the display overrides and section of `extras`:
    /// hidden, isolated-out and ghosted objects and clipped parts are not picked.
    ///
    /// # Errors
    ///
    /// As [`Renderer::pick`].
    pub fn pick_with(
        &mut self,
        scene: &mut Scene,
        frame: &ViewFrame,
        (width, height): (u32, u32),
        settings: &RenderSettings,
        region: &PickRegion,
        extras: &FrameExtras<'_>,
    ) -> Result<Vec<PickHit>> {
        let samples = self.check(scene, width, height, settings)?;
        let inside = |start: u32, size: u32, side: u32| {
            size > 0 && start.checked_add(size).is_some_and(|end| end <= side)
        };
        let tolerance = region.tolerance_px;
        if !(inside(region.x, region.width, width)
            && inside(region.y, region.height, height)
            && tolerance.is_finite()
            && (0.0..=scene.limits().max_line_width_px).contains(&tolerance))
        {
            return Err(Error::new(codes::PICK_INVALID));
        }
        let memory = scene.memory();
        let units = (memory.mesh_instance.capacity_bytes / MESH_INSTANCE_STRIDE)
            .max(memory.line_segment.capacity_bytes / SEGMENT_STRIDE);
        if units >= u64::from(LINE_BIT - 1) {
            return Err(Error::new(codes::LIMIT_EXCEEDED).with_detail("limit", "max_pool_bytes"));
        }
        let window = region_window(
            (width, height),
            (region.x, region.y, region.width, region.height),
        );
        let (eye, mut uniform, unit_px, mut cull) = Self::view_uniform(
            scene,
            frame,
            width,
            height,
            settings,
            &window,
            (region.width, region.height),
        )?;
        uniform.shading[3] = tolerance;
        // A pick widens the lines it tests by the tolerance, so the culling margin includes it.
        cull.extra_px = f64::from(tolerance);
        let resolved = ResolvedOverrides::new(extras.overrides, scene.limits().max_objects)?;
        let uniform = uniform.with_view_state(&eye, &resolved, extras.section, (true, false))?;
        let capping = extras
            .section
            .is_some_and(|s| s.cap_color.is_some() && !s.is_empty());
        let clips = Clips {
            frame,
            image: (width, height),
            region: (region.x, region.y, region.width, region.height),
        };
        let gpu = self.gpu.clone();
        let values = gpu.scoped(|| {
            refresh_curves(scene, frame, unit_px, settings)?;
            refresh_levels(scene, frame, unit_px, settings);
            scene.cull(settings.cull_items.then_some(&cull));
            scene.prepare_frame(&eye)?;
            self.ensure(
                samples,
                settings.cull_back_faces && !capping,
                &[Kind::MeshPick, Kind::LinePick],
            );
            self.encode_pick(
                scene,
                &uniform,
                region,
                &clips,
                &resolved,
                settings.cull_back_faces && !capping,
            )
        })?;
        let mut found: Vec<u32> = values
            .chunks_exact(4)
            .filter_map(|b| b.try_into().ok().map(u32::from_le_bytes))
            .filter(|v| *v != 0)
            .collect();
        found.sort_unstable();
        found.dedup();
        let table = scene.instance_table();
        let mut hits: Vec<PickHit> = found
            .into_iter()
            .filter_map(|v| {
                let line = v & LINE_BIT != 0;
                let index = u64::from((v & !LINE_BIT).checked_sub(1)?);
                let at = table.partition_point(|(l, range, _)| (*l, range.start) <= (line, index));
                let (l, range, key) = table.get(at.checked_sub(1)?)?;
                (*l == line && range.contains(&index)).then(|| PickHit {
                    key: *key,
                    element: u32::try_from(index - range.start).unwrap_or(u32::MAX),
                })
            })
            .collect();
        hits.sort_unstable();
        hits.dedup();
        Ok(hits)
    }

    fn encode_pick(
        &self,
        scene: &Scene,
        uniform: &ViewUniform,
        region: &PickRegion,
        clips: &Clips<'_>,
        resolved: &ResolvedOverrides,
        cull: bool,
    ) -> Result<Vec<u8>> {
        let device = self.gpu.device();
        let size = (region.width, region.height);
        let target = texture(
            device,
            "arc-gpu identifiers",
            size,
            1,
            PICK_FORMAT,
            wgpu::TextureUsages::COPY_SRC,
        );
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let depth = texture(
            device,
            "arc-gpu identifier depth",
            size,
            1,
            DEPTH_FORMAT,
            wgpu::TextureUsages::empty(),
        )
        .create_view(&wgpu::TextureViewDescriptor::default());
        let group = self.view_bind_group(uniform)?;
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("arc-gpu identifiers"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("arc-gpu identifiers"),
                color_attachments: &[Some(attachment(&view, None, wgpu::Color::TRANSPARENT))],
                depth_stencil_attachment: Some(depth_attachment(&depth)),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, &group, &[]);
            let pickable = resolved.groups(scene, true);
            let items = || pickable.iter().flat_map(|(_, i)| i.iter().copied());
            self.draw_mesh_items(&mut pass, scene, Kind::MeshPick, items(), cull, false)?;
            pass.set_pipeline(self.pipeline(Kind::LinePick, false)?);
            draw_lines(&mut pass, scene, items(), clips)?;
        }
        read_texture(&self.gpu, encoder, &target, region.width, region.height)
    }
}

/// The segment buffer with its zero translations, and the fill vertex buffer, of a resolved
/// overlay; `None` for an empty part.
type OverlayBuffers = (
    Option<wgpu::Buffer>,
    Option<wgpu::Buffer>,
    Option<wgpu::Buffer>,
);

fn overlay_buffers(device: &wgpu::Device, o: &Resolved) -> OverlayBuffers {
    use wgpu::util::DeviceExt;
    let init = |label, contents: &[u8]| {
        (!contents.is_empty()).then(|| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage: wgpu::BufferUsages::VERTEX,
            })
        })
    };
    // Overlay segments are in pixels; their translations are zero (buffers start zeroed).
    let zeros = (o.segment_count > 0).then(|| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("arc-gpu overlay translations"),
            size: u64::from(o.segment_count) * TRANSLATION_STRIDE,
            usage: wgpu::BufferUsages::VERTEX,
            mapped_at_creation: false,
        })
    });
    (
        init("arc-gpu overlay segments", &o.segments),
        zeros,
        init("arc-gpu overlay fills", &o.fill),
    )
}

fn attachment<'a>(
    view: &'a wgpu::TextureView,
    resolve_target: Option<&'a wgpu::TextureView>,
    clear: wgpu::Color,
) -> wgpu::RenderPassColorAttachment<'a> {
    wgpu::RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target,
        ops: wgpu::Operations {
            load: wgpu::LoadOp::Clear(clear),
            store: wgpu::StoreOp::Store,
        },
    }
}

fn depth_attachment(view: &wgpu::TextureView) -> wgpu::RenderPassDepthStencilAttachment<'_> {
    wgpu::RenderPassDepthStencilAttachment {
        view,
        // Reversed-Z: clear to the far value.
        depth_ops: Some(wgpu::Operations {
            load: wgpu::LoadOp::Clear(0.0),
            store: wgpu::StoreOp::Discard,
        }),
        stencil_ops: None,
    }
}

fn to_u32(range: std::ops::Range<u64>) -> Result<std::ops::Range<u32>> {
    match (u32::try_from(range.start), u32::try_from(range.end)) {
        (Ok(start), Ok(end)) => Ok(start..end),
        _ => Err(Error::new(codes::LIMIT_EXCEEDED)),
    }
}

/// Draws the faces, or with `edges` the feature edges, of the mesh items in `items`. The
/// pipeline and bind group are set by the caller.
fn draw_meshes<'a>(
    pass: &mut wgpu::RenderPass<'_>,
    scene: &Scene,
    items: impl Iterator<Item = &'a ItemEntry>,
    edges: bool,
) -> Result<()> {
    let buffers = scene.buffers();
    let Some(translations) = buffers.mesh_translations else {
        return Ok(());
    };
    pass.set_vertex_buffer(0, buffers.vertices.slice(..));
    pass.set_vertex_buffer(1, buffers.mesh_instances.slice(..));
    pass.set_vertex_buffer(2, translations.slice(..));
    pass.set_index_buffer(buffers.indices.slice(..), wgpu::IndexFormat::Uint32);
    for item in items {
        let ItemGpu::Mesh { geometry, .. } = item.gpu else {
            continue;
        };
        // The level of detail chosen for this frame, if the geometry has levels.
        let geometry = item.shown.unwrap_or(geometry);
        let (Some((first_vertex, first_index, count)), Some(instances)) = (
            scene.geometry_ranges(geometry),
            scene.instance_range(item.gpu),
        ) else {
            continue;
        };
        let (first_index, count) = if edges {
            match scene.edge_range(geometry) {
                Some(range) => range,
                None => continue,
            }
        } else {
            (first_index, count)
        };
        let indices = to_u32(first_index..first_index + u64::from(count))?;
        let base = i32::try_from(first_vertex).map_err(|_| Error::new(codes::LIMIT_EXCEEDED))?;
        pass.draw_indexed(indices, base, to_u32(instances)?);
    }
    Ok(())
}

/// Draws the silhouette edges of the mesh items in `items`: every edge has two records, drawn as
/// a line list instanced over the item's instances. The pipeline and bind group are set by the
/// caller.
fn draw_silhouettes<'a>(
    pass: &mut wgpu::RenderPass<'_>,
    scene: &Scene,
    items: impl Iterator<Item = &'a ItemEntry>,
) -> Result<()> {
    let buffers = scene.buffers();
    let Some(translations) = buffers.mesh_translations else {
        return Ok(());
    };
    pass.set_vertex_buffer(1, buffers.mesh_instances.slice(..));
    pass.set_vertex_buffer(2, translations.slice(..));
    for item in items {
        let ItemGpu::Mesh { geometry, .. } = item.gpu else {
            continue;
        };
        let geometry = item.shown.unwrap_or(geometry);
        let (Some((first_unit, edges)), Some(instances)) = (
            scene.silhouette_range(geometry),
            scene.instance_range(item.gpu),
        ) else {
            continue;
        };
        // The records start at their vertex unit of the pool and are read with their own stride.
        pass.set_vertex_buffer(0, buffers.vertices.slice(first_unit * VERTEX_STRIDE..));
        pass.draw(0..edges * 2, to_u32(instances)?);
    }
    Ok(())
}

/// Runs `draw` for each group of items with the bind group of its object style (the base one
/// for items without a style), then restores the base bind group.
fn draw_styled<'a>(
    pass: &mut wgpu::RenderPass<'_>,
    groups: &[(Option<GpuStyle>, Vec<&'a ItemEntry>)],
    binds: &[Option<wgpu::BindGroup>],
    base: &wgpu::BindGroup,
    mut draw: impl FnMut(&mut wgpu::RenderPass<'_>, &[&'a ItemEntry]) -> Result<()>,
) -> Result<()> {
    for ((_, items), bind) in groups.iter().zip(binds) {
        pass.set_bind_group(0, bind.as_ref().unwrap_or(base), &[]);
        draw(pass, items)?;
    }
    pass.set_bind_group(0, base, &[]);
    Ok(())
}

/// Draws the line and curve items in `items`, each clipped item inside its scissor
/// rectangle. The pipeline and bind group are set by the caller.
fn draw_lines<'a>(
    pass: &mut wgpu::RenderPass<'_>,
    scene: &Scene,
    items: impl Iterator<Item = &'a ItemEntry>,
    clips: &Clips<'_>,
) -> Result<()> {
    let buffers = scene.buffers();
    let Some(translations) = buffers.segment_translations else {
        return Ok(());
    };
    pass.set_vertex_buffer(0, buffers.segments.slice(..));
    pass.set_vertex_buffer(1, translations.slice(..));
    let (_, _, width, height) = clips.region;
    let mut scissored = false;
    for item in items {
        if !matches!(item.gpu, ItemGpu::Lines { .. }) {
            continue;
        }
        let Some(range) = scene.instance_range(item.gpu) else {
            continue;
        };
        match clips.scissor(item) {
            Scissor::Empty => continue,
            Scissor::Rect([x, y, w, h]) => {
                pass.set_scissor_rect(x, y, w, h);
                scissored = true;
            }
            Scissor::Full if scissored => {
                pass.set_scissor_rect(0, 0, width, height);
                scissored = false;
            }
            Scissor::Full => {}
        }
        pass.draw(0..6, to_u32(range)?);
    }
    if scissored {
        pass.set_scissor_rect(0, 0, width, height);
    }
    Ok(())
}

/// Flattens again the curve items whose zoom left the factor-of-two band (CORE-GPU-010).
/// `unit_px` is the pixels per unit at view distance 1.
fn refresh_curves(
    scene: &mut Scene,
    frame: &ViewFrame,
    unit_px: f64,
    settings: &RenderSettings,
) -> Result<()> {
    let perspective = matches!(frame.projection(), Projection::Perspective { .. });
    let (eye, forward, near) = (frame.eye(), frame.forward(), frame.near());
    let scale = |origin: &arc_base::math::Point3, radius: f64| {
        if perspective {
            // The zoom at the item's nearest depth in front of the near plane.
            let depth = ((origin - eye).dot(&forward) - radius).max(near);
            unit_px / depth
        } else {
            unit_px
        }
    };
    let hint = (!perspective).then_some(unit_px);
    scene.refresh_curves(scale, settings.curve_tolerance_px, hint)
}

/// Chooses the level of detail of every item with levels (CORE-GPU-019). `unit_px` is the
/// pixels per unit at view distance 1 (per unit for orthographic views).
fn refresh_levels(scene: &mut Scene, frame: &ViewFrame, unit_px: f64, settings: &RenderSettings) {
    let perspective = matches!(frame.projection(), Projection::Perspective { .. });
    let (eye, forward, near) = (frame.eye(), frame.forward(), frame.near());
    let distance = |origin: &arc_base::math::Point3, radius: f64| {
        if perspective {
            // The nearest depth of the item in front of the near plane.
            ((origin - eye).dot(&forward) - radius).max(near)
        } else {
            1.0
        }
    };
    scene.select_levels(distance, unit_px, f64::from(settings.lod_budget_px));
}

/// The scissor of an item in a target.
enum Scissor {
    /// The whole target.
    Full,
    /// `[x, y, width, height]` in target pixels.
    Rect([u32; 4]),
    /// Nothing of the item is inside the target.
    Empty,
}

/// Maps item clip rectangles to scissor rectangles of a target showing the pixel region
/// `region` (`x, y, width, height`) of an image of `image` pixels.
struct Clips<'a> {
    frame: &'a ViewFrame,
    image: (u32, u32),
    region: (u32, u32, u32, u32),
}

impl Clips<'_> {
    /// The scissor of `item`: the pixels whose centers are inside its clip rectangle, when the
    /// view maps the rectangle to an image-aligned one (orthographic views); otherwise the
    /// whole target.
    fn scissor(&self, item: &ItemEntry) -> Scissor {
        let Some([low, high]) = Scene::clip_of(item) else {
            return Scissor::Full;
        };
        let Projection::Orthographic { height } = self.frame.projection() else {
            return Scissor::Full;
        };
        let (w, h) = (f64::from(self.image.0), f64::from(self.image.1));
        let half = height / 2.0;
        let pixel = |x: f64, y: f64| {
            let world = item.origin + arc_base::math::Vector3::new(x, y, 0.0);
            let v = self.frame.world_to_view_point(&world);
            [
                (v.x / half / (w / h) * 0.5 + 0.5) * w,
                (0.5 - v.y / half * 0.5) * h,
            ]
        };
        let corners = [
            pixel(low.x, low.y),
            pixel(high.x, low.y),
            pixel(high.x, high.y),
            pixel(low.x, high.y),
        ];
        let fold = |axis: usize, f: fn(f64, f64) -> f64, start: f64| {
            corners.iter().map(|c| c[axis]).fold(start, f)
        };
        let (x0, x1) = (
            fold(0, f64::min, f64::INFINITY),
            fold(0, f64::max, f64::NEG_INFINITY),
        );
        let (y0, y1) = (
            fold(1, f64::min, f64::INFINITY),
            fold(1, f64::max, f64::NEG_INFINITY),
        );
        let near = |v: f64, a: f64, b: f64| (v - a).abs() < 1e-3 || (v - b).abs() < 1e-3;
        let aligned = corners
            .iter()
            .all(|c| near(c[0], x0, x1) && near(c[1], y0, y1));
        if !(aligned && [x0, x1, y0, y1].iter().all(|v| v.is_finite())) {
            return Scissor::Full;
        }
        // Pixels whose centers are inside, relative to the region, clamped to it.
        let (rx, ry, rw, rh) = self.region;
        let span = |low: f64, high: f64, offset: u32, size: u32| {
            let first = ((low - 0.5).ceil() - f64::from(offset)).clamp(0.0, f64::from(size));
            let end = ((high - 0.5).floor() + 1.0 - f64::from(offset)).clamp(0.0, f64::from(size));
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // Clamped above.
            let range = (first as u32, end.max(first) as u32);
            range
        };
        let (left, right) = span(x0, x1, rx, rw);
        let (top, bottom) = span(y0, y1, ry, rh);
        if right <= left || bottom <= top {
            Scissor::Empty
        } else {
            Scissor::Rect([left, top, right - left, bottom - top])
        }
    }
}

/// A single-sample depth image in a bind group layout.
fn depth_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Depth,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

/// What faces bind that no image covers.
fn no_image(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::BindGroup {
    let one = texture(
        device,
        "arc-gpu no image",
        (1, 1),
        1,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        wgpu::TextureUsages::TEXTURE_BINDING,
    )
    .create_view(&wgpu::TextureViewDescriptor::default());
    crate::image::bind(device, queue, &one, [[0.0; 3]; 2], false)
}

fn build_shared(device: &wgpu::Device, queue: &wgpu::Queue) -> Shared {
    let view_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("arc-gpu view"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            depth_entry(1),
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                count: None,
            },
            depth_entry(3),
        ],
    });
    let outline_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("arc-gpu outline"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Uint,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    });
    let contour_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("arc-gpu contour"),
        entries: &[depth_entry(0)],
    });
    let pipeline_layout = |label, layouts: &[Option<&wgpu::BindGroupLayout>]| {
        device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(label),
            bind_group_layouts: layouts,
            immediate_size: 0,
        })
    };
    let image = crate::image::layout(device);
    let module = |label, source: &'static str| {
        device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        })
    };
    Shared {
        view_pipeline: pipeline_layout("arc-gpu view", &[Some(&view_layout)]),
        image_pipeline: pipeline_layout("arc-gpu image", &[Some(&view_layout), Some(&image)]),
        outline_pipeline: pipeline_layout("arc-gpu outline", &[Some(&outline_layout)]),
        contour_pipeline: pipeline_layout("arc-gpu contour", &[Some(&contour_layout)]),
        view_layout,
        outline_layout,
        contour_layout,
        mesh: module("arc-gpu meshes", include_str!("shaders/mesh.wgsl")),
        line: module("arc-gpu lines", include_str!("shaders/line.wgsl")),
        overlay: module("arc-gpu overlay", include_str!("shaders/overlay.wgsl")),
        outline: module("arc-gpu outline", include_str!("shaders/outline.wgsl")),
        contour: module("arc-gpu contour", include_str!("shaders/contour.wgsl")),
        no_depth: texture(
            device,
            "arc-gpu no depth",
            (1, 1),
            1,
            DEPTH_FORMAT,
            wgpu::TextureUsages::TEXTURE_BINDING,
        )
        .create_view(&wgpu::TextureViewDescriptor::default()),
        no_image: no_image(device, queue),
        shadow_sampler: device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("arc-gpu shadows"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            // Reversed-Z: in the light is what is at least as near to the sun.
            compare: Some(wgpu::CompareFunction::GreaterEqual),
            ..wgpu::SamplerDescriptor::default()
        }),
    }
}

/// The color target of a pipeline.
enum Target {
    /// The frame's color target, with a blend state and write mask.
    Color(Option<wgpu::BlendState>, wgpu::ColorWrites),
    /// A single-sample integer target (mask or identifiers).
    Integer(wgpu::TextureFormat),
    /// Depth alone, one sample.
    Depth,
}

/// The vertex input of a pipeline.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Input {
    Mesh,
    Silhouette,
    Segment,
    Fill,
    None,
}

#[allow(clippy::too_many_lines)] // One table row per pipeline.
/// Whether the mesh pipeline of `kind` culls back faces (see `build_pipeline`).
fn culls_mesh(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Mesh
            | Kind::MeshDepth
            | Kind::MeshFade
            | Kind::MeshXray
            | Kind::MeshReal
            | Kind::MeshRealFade
            | Kind::MeshRealXray
            | Kind::MeshTint
            | Kind::MeshPick
    )
}

/// Builds the pipeline of `kind`. With `cull`, a culled kind culls back faces in the rasterizer;
/// `fragment` builds the variant for items with a mirrored instance instead, which does not cull
/// in the rasterizer and discards back faces in its fragment stage.
#[allow(clippy::too_many_lines)] // One table row per pipeline.
fn build_pipeline(
    device: &wgpu::Device,
    shared: &Shared,
    kind: Kind,
    samples: u32,
    cull: bool,
    fragment: bool,
) -> wgpu::RenderPipeline {
    use wgpu::CompareFunction::{Always, Greater, GreaterEqual};
    use wgpu::PrimitiveTopology::{LineList, TriangleList};
    let alpha = Target::Color(
        Some(wgpu::BlendState::ALPHA_BLENDING),
        wgpu::ColorWrites::ALL,
    );
    let opaque = Target::Color(None, wgpu::ColorWrites::ALL);
    let mask = Target::Integer(MASK_FORMAT);
    let ids = Target::Integer(PICK_FORMAT);
    // (module, vertex entry, fragment entry, input, topology, culled, depth (write, compare)
    // or none, target).
    let (module, vs, fs, input, topology, culled, depth, target) = match kind {
        Kind::Mesh => (
            &shared.mesh,
            "vs_main",
            "fs_main",
            Input::Mesh,
            TriangleList,
            true,
            Some((true, Greater)),
            opaque,
        ),
        Kind::MeshDepth => (
            &shared.mesh,
            "vs_main",
            "fs_main",
            Input::Mesh,
            TriangleList,
            true,
            Some((true, Greater)),
            Target::Color(None, wgpu::ColorWrites::empty()),
        ),
        Kind::MeshFade => (
            &shared.mesh,
            "vs_main",
            "fs_fade",
            Input::Mesh,
            TriangleList,
            true,
            Some((false, Greater)),
            alpha,
        ),
        Kind::MeshXray => (
            &shared.mesh,
            "vs_main",
            "fs_main",
            Input::Mesh,
            TriangleList,
            true,
            Some((false, Always)),
            alpha,
        ),
        Kind::MeshReal => (
            &shared.mesh,
            "vs_main",
            "fs_real",
            Input::Mesh,
            TriangleList,
            true,
            Some((true, Greater)),
            opaque,
        ),
        Kind::MeshRealFade => (
            &shared.mesh,
            "vs_main",
            "fs_real_fade",
            Input::Mesh,
            TriangleList,
            true,
            Some((false, Greater)),
            alpha,
        ),
        Kind::MeshRealXray => (
            &shared.mesh,
            "vs_main",
            "fs_real",
            Input::Mesh,
            TriangleList,
            true,
            Some((false, Always)),
            alpha,
        ),
        Kind::MeshTint => (
            &shared.mesh,
            "vs_main",
            "fs_tint_faces",
            Input::Mesh,
            TriangleList,
            true,
            Some((false, GreaterEqual)),
            alpha,
        ),
        // Behind the fills of a drawing, which lie at the same depth and are drawn first.
        Kind::Image => (
            &shared.mesh,
            "vs_main",
            "fs_image",
            Input::Mesh,
            TriangleList,
            false,
            Some((false, Greater)),
            alpha,
        ),
        Kind::MeshMask => (
            &shared.mesh,
            "vs_main",
            "fs_mask",
            Input::Mesh,
            TriangleList,
            false,
            None,
            mask,
        ),
        Kind::MeshPick => (
            &shared.mesh,
            "vs_main",
            "fs_pick",
            Input::Mesh,
            TriangleList,
            true,
            Some((true, Greater)),
            ids,
        ),
        Kind::MeshCast => (
            &shared.mesh,
            "vs_main",
            "fs_cast",
            Input::Mesh,
            TriangleList,
            false,
            Some((true, Greater)),
            Target::Depth,
        ),
        Kind::Edge => (
            &shared.mesh,
            "vs_edge",
            "fs_edge",
            Input::Mesh,
            LineList,
            false,
            Some((false, GreaterEqual)),
            alpha,
        ),
        Kind::Silhouette => (
            &shared.mesh,
            "vs_silhouette",
            "fs_silhouette",
            Input::Silhouette,
            LineList,
            false,
            Some((false, GreaterEqual)),
            alpha,
        ),
        Kind::EdgeTint => (
            &shared.mesh,
            "vs_edge",
            "fs_tint",
            Input::Mesh,
            LineList,
            false,
            Some((false, GreaterEqual)),
            alpha,
        ),
        Kind::Line => (
            &shared.line,
            "vs_main",
            "fs_main",
            Input::Segment,
            TriangleList,
            false,
            Some((false, GreaterEqual)),
            alpha,
        ),
        Kind::LineTint => (
            &shared.line,
            "vs_main",
            "fs_tint",
            Input::Segment,
            TriangleList,
            false,
            Some((false, GreaterEqual)),
            alpha,
        ),
        Kind::LineMask => (
            &shared.line,
            "vs_main",
            "fs_mask",
            Input::Segment,
            TriangleList,
            false,
            None,
            mask,
        ),
        Kind::LinePick => (
            &shared.line,
            "vs_main",
            "fs_pick",
            Input::Segment,
            TriangleList,
            false,
            Some((false, GreaterEqual)),
            ids,
        ),
        Kind::OverlayLine => (
            &shared.line,
            "vs_main",
            "fs_main",
            Input::Segment,
            TriangleList,
            false,
            Some((false, Always)),
            alpha,
        ),
        Kind::OverlayFill => (
            &shared.overlay,
            "vs_main",
            "fs_main",
            Input::Fill,
            TriangleList,
            false,
            Some((false, Always)),
            alpha,
        ),
        Kind::Outline => (
            &shared.outline,
            "vs_main",
            "fs_main",
            Input::None,
            TriangleList,
            false,
            Some((false, Always)),
            opaque,
        ),
        Kind::ContourMask => (
            &shared.contour,
            "vs_main",
            "fs_main",
            Input::None,
            TriangleList,
            false,
            None,
            mask,
        ),
        Kind::Contour => (
            &shared.outline,
            "vs_main",
            "fs_contour",
            Input::None,
            TriangleList,
            false,
            Some((false, Always)),
            alpha,
        ),
    };
    use wgpu::VertexFormat::{Float32x2, Float32x3, Float32x4, Uint32x2, Uint32x4};
    let translation = attributes(7, &[Float32x3]);
    let vertex = attributes(0, &[Float32x3, Float32x3]);
    let instance = attributes(2, &[Float32x4, Float32x4, Float32x4, Float32x4, Uint32x4]);
    let mut segment = attributes(
        0,
        &[
            Float32x3, Float32x3, Float32x3, Float32x3, Float32x4, Float32x2, Uint32x2,
        ],
    );
    // The width at the end, pattern positions and period, and the pattern intervals.
    segment.extend(
        attributes(8, &[Float32x4, Float32x4, Float32x4])
            .into_iter()
            .map(|mut a| {
                a.offset += 80;
                a
            }),
    );
    let fill = attributes(0, &[Float32x2, Float32x4]);
    // A silhouette record: position, the normals of the two faces (the second at location 8).
    let mut silhouette = attributes(0, &[Float32x3, Float32x3]);
    silhouette.push(wgpu::VertexAttribute {
        format: Float32x3,
        offset: 24,
        shader_location: 8,
    });
    let layout = |stride, step_mode, attributes| {
        Some(wgpu::VertexBufferLayout {
            array_stride: stride,
            step_mode,
            attributes,
        })
    };
    use wgpu::VertexStepMode::{Instance as PerInstance, Vertex as PerVertex};
    let buffers: Vec<Option<wgpu::VertexBufferLayout<'_>>> = match input {
        Input::Mesh => vec![
            layout(VERTEX_STRIDE, PerVertex, &vertex),
            layout(MESH_INSTANCE_STRIDE, PerInstance, &instance),
            layout(TRANSLATION_STRIDE, PerInstance, &translation),
        ],
        Input::Silhouette => vec![
            layout(SILHOUETTE_STRIDE, PerVertex, &silhouette),
            layout(MESH_INSTANCE_STRIDE, PerInstance, &instance),
            layout(TRANSLATION_STRIDE, PerInstance, &translation),
        ],
        Input::Segment => vec![
            layout(SEGMENT_STRIDE, PerInstance, &segment),
            layout(TRANSLATION_STRIDE, PerInstance, &translation),
        ],
        Input::Fill => vec![layout(FILL_VERTEX_STRIDE, PerVertex, &fill)],
        Input::None => vec![],
    };
    let color = |format, blend, write_mask| {
        Some(wgpu::ColorTargetState {
            format,
            blend,
            write_mask,
        })
    };
    let (targets, count) = match target {
        Target::Color(blend, mask) => (vec![color(COLOR_FORMAT, blend, mask)], samples),
        Target::Integer(format) => (vec![color(format, None, wgpu::ColorWrites::ALL)], 1),
        Target::Depth => (vec![], 1),
    };
    let layout = match kind {
        Kind::Outline | Kind::Contour => &shared.outline_pipeline,
        Kind::ContourMask => &shared.contour_pipeline,
        Kind::Image
        | Kind::Mesh
        | Kind::MeshDepth
        | Kind::MeshFade
        | Kind::MeshXray
        | Kind::MeshReal
        | Kind::MeshRealFade
        | Kind::MeshRealXray => &shared.image_pipeline,
        _ => &shared.view_pipeline,
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("arc-gpu pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some(vs),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &buffers,
        },
        primitive: wgpu::PrimitiveState {
            topology,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: (culled && cull && !fragment).then_some(wgpu::Face::Back),
            ..wgpu::PrimitiveState::default()
        },
        depth_stencil: depth.map(|(write, compare)| wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(write),
            // Reversed-Z: nearer is greater.
            depth_compare: Some(compare),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState {
            count,
            ..wgpu::MultisampleState::default()
        },
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(fs),
            compilation_options: wgpu::PipelineCompilationOptions {
                constants: if fragment && culled && cull {
                    &[("fragment_cull", 1.0)]
                } else {
                    &[]
                },
                ..wgpu::PipelineCompilationOptions::default()
            },
            targets: &targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn texture(
    device: &wgpu::Device,
    label: &str,
    (width, height): (u32, u32),
    samples: u32,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: samples,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: usage | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    })
}

/// How long a wait for the device sleeps between two looks.
const WAIT_STEP: Duration = Duration::from_micros(250);

/// Waits until a callback of the device has set `answer`, at most [`READBACK_TIMEOUT`].
///
/// It looks and sleeps instead of one long wait: `wgpu` holds a lock of the device during a wait,
/// and a window on another thread could not show its next frame until the drawing here is done.
/// A `PollType::Wait` that times out panics inside `wgpu` 30 when the other thread polls the end of
/// the work at the same moment. That thread may also run the callback, so only the callback itself
/// tells that it has run, not the end of the work.
fn wait<T: Copy>(gpu: &Gpu, answer: &OnceLock<T>) -> Result<T> {
    let start = Instant::now();
    loop {
        if let Err(error) = gpu.device().poll(wgpu::PollType::Poll) {
            gpu.check()?;
            return Err(Error::new(codes::VALIDATION).with_source(error));
        }
        if let Some(answer) = answer.get() {
            return Ok(*answer);
        }
        if gpu.is_lost() {
            return Err(Error::new(codes::DEVICE_LOST));
        }
        if start.elapsed() >= READBACK_TIMEOUT {
            return Err(Error::new(codes::TIMEOUT));
        }
        std::thread::sleep(WAIT_STEP);
    }
}

/// Submits `encoder` with a copy of `texture` (four bytes per texel) and reads it back
/// without the row padding of the copy.
fn read_texture(
    gpu: &Gpu,
    mut encoder: wgpu::CommandEncoder,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
) -> Result<Vec<u8>> {
    let device = gpu.device();
    // Rows of the copy are padded to the copy alignment.
    let row = u64::from(width) * 4;
    let align = u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let padded = row.div_ceil(align) * align;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("arc-gpu readback"),
        size: padded * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let padded_u32 = u32::try_from(padded).map_err(|_| Error::new(codes::LIMIT_EXCEEDED))?;
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded_u32),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    gpu.queue().submit([encoder.finish()]);
    let mapped = Arc::new(OnceLock::new());
    let signal = Arc::clone(&mapped);
    readback.map_async(wgpu::MapMode::Read, .., move |result| {
        let _ = signal.set(result.is_ok());
    });
    if !wait(gpu, &mapped)? {
        gpu.check()?;
        return Err(Error::new(codes::READBACK_FAILED));
    }
    let view = readback
        .get_mapped_range(..)
        .map_err(|e| Error::new(codes::READBACK_FAILED).with_source(e))?;
    let row_len = usize::try_from(row).map_err(|_| Error::new(codes::LIMIT_EXCEEDED))?;
    let padded_len = usize::try_from(padded).map_err(|_| Error::new(codes::LIMIT_EXCEEDED))?;
    let mut out = Vec::with_capacity(row_len * usize::try_from(height).unwrap_or(0));
    for line in view.chunks(padded_len) {
        out.extend_from_slice(
            line.get(..row_len)
                .ok_or_else(|| Error::new(codes::READBACK_FAILED))?,
        );
    }
    drop(view);
    readback.unmap();
    Ok(out)
}
