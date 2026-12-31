//! The real-time viewport renderer of the Arc suite on `wgpu`.
//!
//! This first part provides adapter selection with fallbacks and a reported feature set
//! (CORE-GPU-001), a retained viewport scene keyed by object identifier (CORE-GPU-002) on
//! pooled GPU buffers with compaction and per-category memory reports (CORE-GPU-006),
//! camera-relative precision (CORE-GPU-004), instanced meshes with reversed-Z depth
//! (CORE-GPU-007), exact-width lines with round and square caps and round, miter and bevel
//! joins (CORE-GPU-008), and headless rendering to images (CORE-GPU-031).
//!
//! The second part adds shading modes with feature edges extracted once per geometry
//! (CORE-GPU-014), the identifier pass for picking a pixel or a rectangle (CORE-GPU-022),
//! pre-selection and selection highlights with outline and tint (CORE-GPU-023), overlays drawn
//! above the scene (CORE-GPU-025) and `f64` navigation functions (CORE-GPU-027).
//!
//! The third part adds incremental extraction from document snapshots on a worker pool
//! (CORE-GPU-003) and viewports rendered on their own thread (CORE-GPU-029) that draw only when
//! an input changed (CORE-GPU-030).
//!
//! The fourth part adds curve items: exact curves flattened for the current zoom and flattened
//! again only when the zoom changes by more than a factor of two (CORE-GPU-010), with polyline
//! widths, a lineweight display switch and dash patterns evaluated in the line shader by the
//! position along each path (CORE-GPU-009). With the feature `draft`, the module [`draft`]
//! extracts `arc-draft` display lists of spaces, entities and sheets (CORE-GPU-013), with hatches
//! (CORE-GPU-011) and outline text from glyph meshes (CORE-GPU-012).
//!
//! The sixth part adds tiled large items (CORE-GPU-005), display overrides (CORE-GPU-016),
//! silhouette edges (CORE-GPU-017), levels of detail chosen by projected error (CORE-GPU-019),
//! section planes and box with caps (CORE-GPU-024) and manipulators (CORE-GPU-026).
//!
//! Typical use: create a [`Gpu`] from [`GpuSettings`], a [`Scene`] on it, upload geometry with
//! [`Scene::add_geometry`], set items with [`Scene::update`], and render with
//! [`Renderer::render_to_image`].
//!
//! Device errors never panic: validation and out-of-memory errors are captured in error scopes
//! and returned as `gpu.validation` and `gpu.out_of_memory`; device loss is `gpu.device.lost`.
//! Every wait on the device is bounded.

mod block;

pub mod adapter;
pub mod camera;
pub mod curve;
pub mod display;
#[cfg(feature = "draft")]
pub mod draft;
pub mod error;
pub mod extract;
#[cfg(feature = "draft")]
pub mod glyph;
pub mod image;
pub mod light;
pub mod manipulator;
pub mod navigation;
pub mod overlay;
pub mod pool;
pub mod quality;
pub mod render;
pub mod scene;
pub mod tile;
pub mod viewport;

pub use adapter::{AdapterKind, AdapterReport, BackendKind, Gpu, GpuSettings, ReducedFeature};
pub use curve::{CurveItem, CurvePath, CurveShape, DashPattern, MAX_DASH_INTERVALS};
pub use display::{
    CapHatch, DisplayOverrides, Isolation, Others, OverrideStyle, Section, SectionBox,
    SectionPlane, category_flags,
};
pub use extract::{
    ApplyReport, Extraction, ExtractionDriver, ExtractionResult, Extractor, ExtractorRegistry,
    Outcome, SHUTDOWN_WAIT,
};
pub use image::ImageItem;
pub use light::{Corners, Fade, Light, MAX_LIGHT, SunLight};
pub use manipulator::{Axis, Manipulator, ManipulatorKind};
pub use overlay::{Anchor, Grid, MarkerShape, Overlay, OverlayPrimitive};
pub use pool::PoolUsage;
pub use quality::AdaptiveQuality;
pub use render::{
    FrameExtras, Image, Ink, Lighting, Look, MAX_CONTOUR_PX, MAX_EXPOSURE, Pass, PickHit,
    PickRegion, RenderSettings, Renderer, ShadingMode,
};
pub use scene::{
    CullStats, FEATURE_EDGE_ANGLE, Finish, GeometryId, ItemKey, LineCap, LineItem, LineJoin,
    LinePath, LineStyle, LineWidth, MemoryReport, MeshInstance, MeshItem, RenderItem, Scene,
    SceneLimits, WriteCounters,
};
pub use tile::{LineTile, MeshTile, TILE_SIZE, TiledGeometry, split_lines, split_mesh};
pub use viewport::{DirtyReasons, Frame, Viewport, ViewportConfig};
/// The pinned `wgpu` version, re-exported for products that add their own passes.
pub use wgpu;
