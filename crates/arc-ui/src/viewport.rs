//! The viewport widget (CORE-UI-005, CORE-UI-027 for the viewport).
//!
//! [`ViewportWidget::show`] allocates the available space, paints the texture the caller
//! registered for the current frame, turns egui input into [`ViewEvent`]s for the
//! [`Gestures`] state machine and returns a [`ViewportOutput`]: the pixel size it wants, the
//! camera to send to the `arc_gpu::Viewport`, the pre-selected object, the rubber-band
//! overlay, at most one selection intent per gesture and prompt answers. It never changes the
//! selection or runs a command.
//!
//! Registering the `arc_gpu::Frame` texture with the egui renderer belongs to the
//! application's integration, so this crate does not depend on `egui-wgpu`.
//!
//! Several viewports of one document each have a widget. Their cameras are independent, or
//! follow each other through a shared [`ViewLink`]: a camera change in one linked widget is
//! published and every other linked widget returns it as its camera on its next frame.

use std::sync::{Arc, Mutex, PoisonError};

use arc_base::error::Value;
use arc_base::math::Point3;
use arc_base::{Color, Error, ObjectId, Result, Tolerance};
use arc_command::prompt::{Prompt, PromptInput};
use arc_geom::view::ViewFrame;
use arc_gpu::{
    Anchor, Overlay, OverlayPrimitive, PickHit, PickRegion, RenderSettings, Renderer, Scene,
    SceneLimits,
};
use egui::epaint::PathStroke;
use egui::{
    Color32, Event, Modifiers, MouseWheelSource, MouseWheelUnit, Pos2, Rect, Response, Sense,
    TextureId, Ui, Vec2, WidgetInfo,
};

use crate::command::Intent;
use crate::command_line::prompt_text;
use crate::dynamic_input::{self, DynamicEvent, DynamicField};
use crate::gesture::{
    Band, BandKind, DRAG_THRESHOLD, Gestures, View, ViewEvent, ViewPicker, ViewportCommands,
};
use crate::hooks::{
    PointerEvent, PointerHandler, PointerKind, ProductOverlay, ViewProjection, WorkPlane,
    paint_overlays,
};
use crate::text::{Localize, messages, resolve};
use crate::theme::{Colors, UiScale};

/// Points per wheel line when the platform reports lines.
const POINTS_PER_LINE: f64 = 40.0;
/// Dash and gap lengths in points of the crossing band outline.
const DASH: f64 = 6.0;
const GAP: f64 = 4.0;
/// The most dashes per band edge.
const MAX_DASHES: f64 = 256.0;
/// The alpha of band fills.
const BAND_FILL_ALPHA: u8 = 40;

/// A camera shared by linked viewports. Clones share it.
#[derive(Debug, Clone, Default)]
pub struct ViewLink {
    inner: Arc<Mutex<(u64, Option<ViewFrame>)>>,
}

impl ViewLink {
    /// A link with no camera yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Publishes `frame`; returns its version.
    pub fn publish(&self, frame: ViewFrame) -> u64 {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard.0 = guard.0.wrapping_add(1);
        guard.1 = Some(frame);
        guard.0
    }

    /// The latest camera and its version.
    #[must_use]
    pub fn latest(&self) -> Option<(u64, ViewFrame)> {
        let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard.1.map(|f| (guard.0, f))
    }
}

/// Picking through an `arc-gpu` renderer and the scene the viewport shows.
pub struct ScenePicker<'a> {
    /// The renderer.
    pub renderer: &'a mut Renderer,
    /// The scene.
    pub scene: &'a mut Scene,
    /// The render settings of the viewport (shading mode, back-face culling).
    pub settings: &'a RenderSettings,
}

impl ViewPicker for ScenePicker<'_> {
    fn pick(
        &mut self,
        frame: &ViewFrame,
        width: u32,
        height: u32,
        region: &PickRegion,
    ) -> Result<Vec<PickHit>> {
        self.renderer
            .pick(self.scene, frame, width, height, self.settings, region)
    }

    fn bounds(&mut self) -> Option<(Point3, f64)> {
        self.scene.bounding_sphere(None)
    }
}

/// A dynamic input panel a product asks for beside the pointer.
#[derive(Debug, Clone, Copy)]
pub struct DynamicPanel<'a> {
    /// The prompt's message identifier, shown above the fields.
    pub prompt: &'a str,
    /// The fields, in order.
    pub fields: &'a [DynamicField],
}

/// What a product gives the widget for one frame; see [`crate::hooks`].
pub struct ProductInput<'a> {
    /// The handler offered each pointer event before the widget's own handling.
    pub pointer: Option<&'a mut dyn PointerHandler>,
    /// Overlays painted over the scene in model coordinates, in order: two lists, so that
    /// those of two owners need no copy.
    pub overlays: [&'a [ProductOverlay]; 2],
    /// The dynamic input panel, when the product asks for point input.
    pub dynamic: Option<DynamicPanel<'a>>,
    /// The plane clicks answer point prompts on and [`PointerEvent::model`] lies on; `None` is
    /// the plane through the camera target that faces the eye.
    pub work_plane: Option<WorkPlane>,
}

/// What one frame of the widget reads.
pub struct ViewportInput<'a> {
    /// The latest rendered frame, registered by the caller; `None` paints the viewport background
    /// only.
    pub image: Option<ViewportImage>,
    /// The current camera.
    pub frame: &'a ViewFrame,
    /// The active prompt, when a command is prompting.
    pub prompt: Option<&'a Prompt>,
    /// The number of selected objects.
    pub selected: usize,
    /// The picking interface.
    pub picker: &'a mut dyn ViewPicker,
    /// The commands intents name.
    pub commands: &'a ViewportCommands,
    /// The message source.
    pub localize: &'a dyn Localize,
    /// The theme colors (viewport background and band colors).
    pub colors: &'a Colors,
    /// The UI scale; with the pixels-per-point factor it scales the gesture thresholds.
    pub scale: UiScale,
    /// The document tolerance.
    pub tolerance: &'a Tolerance,
    /// The view's name (user data, such as a named view), part of the accessible name.
    pub name: &'a str,
    /// The caller's clock in seconds.
    pub time: f64,
    /// The product's pointer handler, overlays and dynamic input; `None` for none of them.
    pub product: Option<ProductInput<'a>>,
}

/// A rendered frame as the widget shows it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewportImage {
    /// The registered texture.
    pub texture: TextureId,
    /// The camera the frame was drawn for.
    pub camera: ViewFrame,
    /// Its width and height in pixels.
    pub size: [u32; 2],
}

/// What one frame of the widget produced.
#[derive(Debug)]
pub struct ViewportOutput {
    /// The response of the viewport area.
    pub response: Response,
    /// The image size in pixels the viewport wants; resize the `arc_gpu::Viewport` to it.
    pub size: [u32; 2],
    /// The pixels of `size` to a point of the widget: the window's, or less for a widget larger
    /// than the renderer draws.
    pub pixels_per_point: f64,
    /// The new camera for the `arc_gpu::Viewport`, when it changed.
    pub camera: Option<ViewFrame>,
    /// The pre-selected object, for `arc_gpu::Viewport::set_highlight`.
    pub hover: Option<ObjectId>,
    /// The overlay of the rubber band (empty without one), for `set_overlay`.
    pub overlay: Overlay,
    /// The selection intent of a finished gesture.
    pub intent: Option<Intent>,
    /// An answer for the active prompt (`CommandLine::answer`).
    pub answer: Option<PromptInput>,
    /// Picking and navigation errors of this frame.
    pub errors: Vec<Error>,
    /// The projection of the camera after this frame, for the product's next frame.
    pub projection: ViewProjection,
    /// What the user did in the dynamic input panel this frame.
    pub dynamic: Vec<DynamicEvent>,
    /// The model point under the pointer, when it is over the viewport.
    pub pointer_model: Option<Point3>,
    /// Escape ended a press the product had claimed this frame; the product cancels its gesture.
    pub claim_cancelled: bool,
}

/// What the viewport draws under the scene and over it: the grid, the axes with the origin
/// marker, and the crosshair that replaces the pointer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewportDisplay {
    /// Draws the grid on the plane `z = 0`.
    pub grid: bool,
    /// Draws the X and Y axes and the origin marker.
    pub axes: bool,
    /// The grid spacing in model units; `None` picks a spacing that keeps lines about
    /// [`MIN_GRID_PIXELS`] points apart.
    pub spacing: Option<f64>,
}

impl Default for ViewportDisplay {
    fn default() -> Self {
        Self {
            grid: true,
            axes: true,
            spacing: None,
        }
    }
}

/// How scrolling is read: a mouse wheel zooms, two fingers on a touchpad pan. With Ctrl (Command
/// on macOS) a scroll zooms whatever the device.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ScrollDevice {
    /// The device is told apart by what each event reports.
    #[default]
    Auto,
    /// Every scroll comes from a mouse wheel: it zooms.
    Mouse,
    /// Every scroll comes from a touchpad: it pans.
    Touchpad,
}

/// How long after an unmistakable touchpad event an ambiguous one still belongs to it.
const TOUCHPAD_HOLD_SECONDS: f64 = 0.25;

/// The least distance between neighboring grid lines of the automatic spacing, in points.
pub const MIN_GRID_PIXELS: f64 = 14.0;
/// The most grid lines drawn per direction.
const MAX_GRID_LINES: i64 = 400;
/// Every this many grid lines is a stronger one.
const MAJOR_EVERY: i64 = 5;

/// The state of one viewport widget.
#[derive(Debug, Clone, Default)]
pub struct ViewportWidget {
    /// What is drawn besides the scene.
    pub display: ViewportDisplay,
    /// A rectangle (the view cube) whose pointer presses and wheel turns belong to another
    /// widget: the viewport ignores them there.
    pub blocked: Option<Rect>,
    /// What scroll events are taken to come from.
    pub scroll: ScrollDevice,
    /// Until this time an ambiguous scroll still comes from the touchpad.
    touchpad_until: f64,
    /// The widget identifier of the viewport as of its last frame, so a host can tell whether
    /// the viewport holds keyboard focus.
    pub id: Option<egui::Id>,
    gestures: Gestures,
    link: Option<ViewLink>,
    seen: u64,
    /// The last press: its button and pixel position, for click detection.
    press_start: Option<(egui::PointerButton, [f64; 2])>,
    /// The button a product consumed the press of; its events are the product's until release.
    product_press: Option<egui::PointerButton>,
    /// Escape ended a claimed press since the last frame's output.
    claim_cancelled: bool,
}

impl ViewportWidget {
    /// A widget with an independent camera.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A widget whose camera follows `link`.
    #[must_use]
    pub fn linked(link: ViewLink) -> Self {
        Self {
            link: Some(link),
            ..Self::default()
        }
    }

    /// Whether the product holds a claimed press (a drag it owns) right now.
    #[must_use]
    pub fn holds_product_press(&self) -> bool {
        self.product_press.is_some()
    }

    /// The gesture state.
    #[must_use]
    pub fn gestures(&self) -> &Gestures {
        &self.gestures
    }

    /// Whether a scroll event pans (a touchpad) rather than zooms (a wheel).
    fn pans(
        &mut self,
        time: f64,
        unit: MouseWheelUnit,
        delta: Vec2,
        source: MouseWheelSource,
    ) -> bool {
        match self.scroll {
            ScrollDevice::Mouse => false,
            ScrollDevice::Touchpad => true,
            ScrollDevice::Auto => match source {
                MouseWheelSource::Trackpad | MouseWheelSource::Momentum => true,
                MouseWheelSource::Wheel => false,
                // Windows and X11 report touchpads in lines, as fractions or sideways; a wheel
                // turns in whole vertical notches.
                MouseWheelSource::Unknown => {
                    let sure = unit == MouseWheelUnit::Point
                        || (unit == MouseWheelUnit::Line
                            && (delta.x != 0.0 || delta.y.fract() != 0.0));
                    if sure {
                        self.touchpad_until = time + TOUCHPAD_HOLD_SECONDS;
                    }
                    sure || time < self.touchpad_until
                }
            },
        }
    }

    /// Draws the viewport in the available space and handles its input.
    ///
    /// Each pointer event first goes to the product's [`PointerHandler`] (see [`crate::hooks`]).
    /// A consumed event is not handled by the widget. A press the product consumes belongs to the
    /// product until its release. A primary click the product consumes ends the widget's press
    /// without an answer.
    #[allow(clippy::too_many_lines, reason = "one frame of the widget")]
    pub fn show(&mut self, ui: &mut Ui, input: ViewportInput<'_>) -> ViewportOutput {
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        self.id = Some(response.id);
        // An image larger than the renderer draws has fewer pixels per point and is stretched.
        let longest = f64::from(rect.width().max(rect.height()).max(1.0));
        let limit = f64::from(SceneLimits::DEFAULT.max_image_side);
        let ppp = f64::from(ui.ctx().pixels_per_point()).min(limit / longest);
        let scale = ppp * f64::from(input.scale.factor());
        let size = pixel_size(rect, ppp);
        self.gestures.set_scale(scale);

        let mut frame = *input.frame;
        let mut camera = None;
        if let Some((version, linked)) = self.link.as_ref().and_then(ViewLink::latest)
            && version != self.seen
        {
            self.seen = version;
            if linked != frame {
                frame = linked;
                camera = Some(linked);
            }
        }

        let events = collect_events(
            ui,
            &response,
            rect,
            self.blocked,
            ppp,
            input.time,
            self.gestures.is_pressed(),
            |unit, delta, source| self.pans(input.time, unit, delta, source),
        );
        if events
            .iter()
            .any(|e| matches!(e, ViewEvent::Pressed { .. }))
        {
            response.request_focus();
        }

        let (prompt, selected, tolerance, name) =
            (input.prompt, input.selected, input.tolerance, input.name);
        let product = input.product;
        let (overlays, dynamic) = match &product {
            Some(p) => (p.overlays, p.dynamic),
            None => ([&[][..]; 2], None),
        };
        let work_plane = product.as_ref().and_then(|p| p.work_plane);
        let mut handler = product.and_then(|p| p.pointer);
        let modifiers = ui.input(|i| i.modifiers);
        let mut view = View {
            frame,
            width: size[0],
            height: size[1],
            prompt,
            selected,
            tolerance,
            picker: input.picker,
            commands: input.commands,
            work_plane,
        };
        let mut out = ViewportOutput {
            response: response.clone(),
            size,
            pixels_per_point: ppp,
            camera,
            hover: None,
            overlay: Overlay::new(),
            intent: None,
            answer: None,
            errors: Vec::new(),
            projection: ViewProjection::new(frame, size[0], size[1]).with_work_plane(work_plane),
            dynamic: Vec::new(),
            pointer_model: None,
            claim_cancelled: false,
        };
        let moved_here = self.route(&mut view, &events, &mut handler, modifiers, scale, &mut out);
        let (waits, error) = self.gestures.settle(&mut view);
        out.errors.extend(error);
        if waits {
            ui.ctx().request_repaint();
        }
        // A double click is told to the product after the clicks that made it.
        let primary = egui::PointerButton::Primary;
        if (response.double_clicked_by(primary) || response.triple_clicked_by(primary))
            && let (Some(h), Some(pos)) = (handler.as_mut(), response.interact_pointer_pos())
        {
            let at = [
                f64::from(pos.x - rect.min.x) * ppp,
                f64::from(pos.y - rect.min.y) * ppp,
            ];
            let projection =
                ViewProjection::new(view.frame, size[0], size[1]).with_work_plane(view.work_plane);
            h.pointer(&PointerEvent {
                kind: PointerKind::DoubleClick,
                button: Some(egui::PointerButton::Primary),
                modifiers,
                pixel: at,
                model: projection.pixel_to_model(at),
                pixels_per_unit: projection.pixels_per_unit(),
            });
        }
        if moved_here && let Some(link) = &self.link {
            self.seen = link.publish(view.frame);
        }
        out.claim_cancelled = std::mem::take(&mut self.claim_cancelled);
        out.hover = self.gestures.hover();
        out.projection =
            ViewProjection::new(view.frame, size[0], size[1]).with_work_plane(work_plane);
        if let Some(band) = self.gestures.band() {
            out.overlay = band_overlay(&band, input.colors, scale);
        }

        out.pointer_model = pointer_model(ui, &response, rect, ppp, &out.projection);
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, input.colors.viewport);
        paint_grid(
            &painter,
            rect,
            ppp,
            &out.projection,
            input.colors,
            &self.display,
        );
        if let Some(image) = &input.image {
            let at = image_rect(image, rect, ppp, &out.projection, input.tolerance);
            let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
            painter.image(image.texture, at, uv, Color32::WHITE);
        }
        if overlays.iter().any(|o| !o.is_empty()) {
            paint_overlays(
                ui,
                input.localize,
                input.colors,
                rect,
                ppp,
                &out.projection,
                overlays.into_iter().flatten(),
            );
        }
        if let Some(panel) = dynamic {
            let pointer = ui
                .input(|i| i.pointer.latest_pos())
                .unwrap_or(rect.center());
            out.dynamic = dynamic_input::show_fields(
                ui.ctx(),
                input.localize,
                panel.prompt,
                rect,
                pointer,
                panel.fields,
            );
        }

        announce(ui, &response, input.localize, name, selected, prompt);
        out
    }

    /// Hands each event to the product first and the rest to the gestures, which may move the
    /// camera and produce an intent, an answer or errors. Returns whether the camera moved.
    fn route(
        &mut self,
        view: &mut View<'_>,
        events: &[ViewEvent],
        handler: &mut Option<&mut dyn PointerHandler>,
        modifiers: Modifiers,
        scale: f64,
        out: &mut ViewportOutput,
    ) -> bool {
        let mut moved_here = false;
        for event in events {
            let projection = ViewProjection::new(view.frame, view.width, view.height)
                .with_work_plane(view.work_plane);
            if self.offer(handler, &projection, modifiers, event, scale) {
                if matches!(event, ViewEvent::Moved(_)) {
                    // A consumed move still clears the widget's pre-selection.
                    self.gestures.handle(view, &ViewEvent::Left);
                }
                continue;
            }
            let r = self.gestures.handle(view, event);
            if let Some(c) = r.camera {
                out.camera = Some(c);
                moved_here = true;
            }
            // Gestures end on a release, so two intents in one frame come only from two
            // gestures; the later one wins.
            out.intent = r.intent.or(out.intent.take());
            out.answer = r.answer.or(out.answer.take());
            out.errors.extend(r.error);
        }
        moved_here
    }

    /// Offers one event to the product's handler, and tracks the product's and the widget's
    /// presses. Returns `true` when the event is consumed: the widget then does not handle it.
    fn offer(
        &mut self,
        handler: &mut Option<&mut dyn PointerHandler>,
        projection: &ViewProjection,
        modifiers: Modifiers,
        event: &ViewEvent,
        scale: f64,
    ) -> bool {
        let press = self.press_start;
        let mut send = |kind: PointerKind, button: Option<egui::PointerButton>, at: [f64; 2]| {
            let Some(h) = handler.as_mut() else {
                return false;
            };
            h.pointer(&PointerEvent {
                kind,
                button,
                modifiers,
                pixel: at,
                model: projection.pixel_to_model(at),
                pixels_per_unit: projection.pixels_per_unit(),
            })
        };
        match *event {
            ViewEvent::Moved(at) if !self.gestures.is_pressed() => {
                send(PointerKind::Move, None, at)
            }
            ViewEvent::Pressed { at, button, .. } => {
                self.press_start = Some((button, at));
                if self.gestures.is_pressed() {
                    return false;
                }
                let consumed = send(PointerKind::Press, Some(button), at);
                if consumed {
                    self.product_press = Some(button);
                }
                consumed
            }
            ViewEvent::Released { at, button } if self.product_press == Some(button) => {
                self.product_press = None;
                send(PointerKind::Release, Some(button), at);
                if is_click(press, button, at, DRAG_THRESHOLD * scale) {
                    send(PointerKind::Click, Some(button), at);
                }
                true
            }
            ViewEvent::Key {
                key: egui::Key::Escape,
                ..
            } if self.product_press.is_some() => {
                // Escape ends the product's press: the widget neither clears the selection nor
                // answers the release, and the product learns of it as the shell's cancel.
                self.product_press = None;
                self.claim_cancelled = true;
                true
            }
            ViewEvent::Released { at, button } if self.gestures.is_pressed() => {
                // The widget owns this press: the product sees the release, and may consume the
                // click, which ends the press without the widget's answer.
                send(PointerKind::Release, Some(button), at);
                let clicked = self.gestures.band().is_none()
                    && is_click(press, button, at, DRAG_THRESHOLD * scale);
                if clicked && send(PointerKind::Click, Some(button), at) {
                    self.gestures.cancel_press();
                    return true;
                }
                false
            }
            _ => false,
        }
    }
}

/// Whether a release at `at` of `button` ends a click that started at `start` within `threshold`
/// pixels.
fn is_click(
    start: Option<(egui::PointerButton, [f64; 2])>,
    button: egui::PointerButton,
    at: [f64; 2],
    threshold: f64,
) -> bool {
    match start {
        Some((pressed, from)) if pressed == button && button == egui::PointerButton::Primary => {
            (from[0] - at[0]).hypot(from[1] - at[1]) <= threshold
        }
        _ => false,
    }
}

/// The model point under the pointer, when it is over the viewport `rect`.
fn pointer_model(
    ui: &Ui,
    response: &Response,
    rect: Rect,
    ppp: f64,
    projection: &ViewProjection,
) -> Option<Point3> {
    let p = ui
        .input(|i| i.pointer.latest_pos())
        .filter(|p| rect.contains(*p) && response.contains_pointer())?;
    projection.pixel_to_model([
        f64::from(p.x - rect.min.x) * ppp,
        f64::from(p.y - rect.min.y) * ppp,
    ])
}

/// The spacing of the automatic grid: 1, 2 or 5 times a power of ten of model units, the least
/// one that is at least [`MIN_GRID_PIXELS`] points wide at `points_per_unit`.
#[must_use]
pub fn grid_spacing(points_per_unit: f64) -> Option<f64> {
    if !points_per_unit.is_finite() || points_per_unit <= 0.0 {
        return None;
    }
    let least = MIN_GRID_PIXELS / points_per_unit;
    let decade = 10f64.powf(least.log10().floor());
    [1.0, 2.0, 5.0, 10.0]
        .iter()
        .map(|m| m * decade)
        .find(|s| *s >= least)
}

/// A color with its alpha set.
fn faint(c: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha)
}

/// Where the grid of a tilted view starts to fade, as a share of the way from the center of the
/// view to its edge.
const FADE_FROM: f32 = 0.35;
/// The pieces a fading line is drawn in; its color changes along each.
const FADE_PIECES: u8 = 8;

/// The part of the segment from `a` to `b` inside `rect`, if any.
fn cut_to(rect: Rect, a: Pos2, b: Pos2) -> Option<[Pos2; 2]> {
    let d = b - a;
    let (mut from, mut to) = (0.0_f32, 1.0_f32);
    for (start, delta, low, high) in [
        (a.x, d.x, rect.left(), rect.right()),
        (a.y, d.y, rect.top(), rect.bottom()),
    ] {
        if delta.abs() < f32::EPSILON {
            if start < low || start > high {
                return None;
            }
            continue;
        }
        let (s, t) = ((low - start) / delta, (high - start) / delta);
        from = from.max(s.min(t));
        to = to.min(s.max(t));
    }
    (from < to).then(|| [a + d * from, a + d * to])
}

/// Paints the grid on the plane `z = 0`, the axes and the origin marker under the scene.
#[allow(
    clippy::cast_possible_truncation,
    reason = "grid indices are bounded by MAX_GRID_LINES"
)]
fn paint_grid(
    painter: &egui::Painter,
    rect: Rect,
    ppp: f64,
    projection: &ViewProjection,
    colors: &Colors,
    display: &ViewportDisplay,
) {
    if !display.grid && !display.axes {
        return;
    }
    // Seen from the side, as in a section, the ground is one line: the drawing has its own.
    let slope = projection.frame().forward().z.abs();
    if slope < 0.01 {
        return;
    }
    let [w, h] = projection.size().map(f64::from);
    let corners = [[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]].map(|c| projection.pixel_to_model(c));
    let (mut low, mut high) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for c in corners {
        let Some(c) = c else {
            return;
        };
        low = [low[0].min(c.x), low[1].min(c.y)];
        high = [high[0].max(c.x), high[1].max(c.y)];
    }
    let Some(ppu) = projection.pixels_per_unit().map(|p| p / ppp) else {
        return;
    };
    let to_screen = |x: f64, y: f64| {
        projection.model_to_pixel(&Point3::new(x, y, 0.0)).map(|p| {
            Pos2::new(
                rect.min.x + (p[0] / ppp) as f32,
                rect.min.y + (p[1] / ppp) as f32,
            )
        })
    };
    // Seen at an angle the ground runs to the horizon: its lines fade out toward the edges of the
    // view, so they lie around the model instead of across the window.
    let tilted = slope < 0.999;
    let fading = |color: Color32| {
        let (center, half) = (rect.center(), rect.size() * 0.5);
        PathStroke::new_uv(1.0, move |_, p| {
            let d = (p - center) / half;
            let t = ((d.length() - FADE_FROM) / (1.0 - FADE_FROM)).clamp(0.0, 1.0);
            color.gamma_multiply(1.0 - t * t * (3.0 - 2.0 * t))
        })
    };
    let line = |a: (f64, f64), b: (f64, f64), color: Color32, faded: &PathStroke| {
        let (Some(a), Some(b)) = (to_screen(a.0, a.1), to_screen(b.0, b.1)) else {
            return;
        };
        if !tilted {
            painter.line_segment([a, b], egui::Stroke::new(1.0, color));
        } else if let Some([a, b]) = cut_to(rect, a, b) {
            let points =
                (0..=FADE_PIECES).map(|i| a.lerp(b, f32::from(i) / f32::from(FADE_PIECES)));
            painter.line(points.collect(), faded.clone());
        }
    };
    if display.grid
        && let Some(step) = display
            .spacing
            .filter(|s| *s > 0.0 && *s * ppu >= MIN_GRID_PIXELS / 4.0)
            .or_else(|| grid_spacing(ppu))
    {
        // Minor lines fade out as zooming brings them together, before a coarser step replaces them.
        let room = ((step * ppu / MIN_GRID_PIXELS - 1.0) as f32).clamp(0.0, 1.0);
        let minor = colors.grid_minor.gamma_multiply(0.4 + 0.6 * room);
        let (minor, major) = (
            (minor, fading(minor)),
            (colors.grid_major, fading(colors.grid_major)),
        );
        for axis in 0..2 {
            let first = (low[axis] / step).floor() as i64;
            let last = (high[axis] / step).ceil() as i64;
            if last.saturating_sub(first) > MAX_GRID_LINES {
                continue;
            }
            for n in first..=last {
                let at = n as f64 * step;
                let (color, faded) = if n % MAJOR_EVERY == 0 { &major } else { &minor };
                if axis == 0 {
                    line((at, low[1]), (at, high[1]), *color, faded);
                } else {
                    line((low[0], at), (high[0], at), *color, faded);
                }
            }
        }
    }
    if display.axes {
        let (x, y) = (colors.axis_x, colors.axis_y);
        line((low[0], 0.0), (high[0], 0.0), x, &fading(x));
        line((0.0, low[1]), (0.0, high[1]), y, &fading(y));
        if let Some(origin) = to_screen(0.0, 0.0) {
            painter.circle_stroke(origin, 4.0, egui::Stroke::new(1.0, colors.text_muted));
            painter.circle_filled(origin, 1.0, colors.text_muted);
        }
    }
}

/// Whether a floating window lies between the viewport of `ui` and the point `p`. The input
/// beside the pointer does not count: a fast move would take the drawing away for a frame.
fn under_window(ui: &Ui, p: Pos2) -> bool {
    let top = ui.ctx().layer_id_at(p);
    top.is_some_and(|top| top != ui.layer_id() && top.order == egui::Order::Middle)
}

/// Paints the crosshair at `pointer`: two lines across `rect` with a small gap at the pointer,
/// in the text color. The pointer itself is hidden while it is over the viewport.
pub fn paint_crosshair(ui: &Ui, rect: Rect, colors: &Colors, pointer: Pos2) {
    let painter = ui.painter_at(rect);
    let stroke = egui::Stroke::new(1.0, faint(colors.text, 100));
    let gap = 5.0;
    painter.line_segment(
        [
            Pos2::new(rect.left(), pointer.y),
            Pos2::new(pointer.x - gap, pointer.y),
        ],
        stroke,
    );
    painter.line_segment(
        [
            Pos2::new(pointer.x + gap, pointer.y),
            Pos2::new(rect.right(), pointer.y),
        ],
        stroke,
    );
    painter.line_segment(
        [
            Pos2::new(pointer.x, rect.top()),
            Pos2::new(pointer.x, pointer.y - gap),
        ],
        stroke,
    );
    painter.line_segment(
        [
            Pos2::new(pointer.x, pointer.y + gap),
            Pos2::new(pointer.x, rect.bottom()),
        ],
        stroke,
    );
    painter.rect_stroke(
        Rect::from_center_size(pointer, egui::vec2(2.0 * gap, 2.0 * gap)),
        0.0,
        stroke,
        egui::StrokeKind::Inside,
    );
    ui.ctx().set_cursor_icon(egui::CursorIcon::None);
}

/// Where `image` lies in the widget at `rect` under the current projection. The renderer works
/// behind the pointer, so the latest image can show an older camera or size: it is moved and
/// scaled to the current one and stays with the overlays, which are painted for the current one.
/// Exact for a parallel view; in a perspective view, exact on the plane through the old target.
/// A turned view shows the image in place: no move or scale of an image is a turn.
#[allow(clippy::cast_possible_truncation, reason = "screen points")]
fn image_rect(
    image: &ViewportImage,
    rect: Rect,
    ppp: f64,
    projection: &ViewProjection,
    tolerance: &Tolerance,
) -> Rect {
    let (old, new) = (&image.camera, projection.frame());
    if old == new && image.size == projection.size() {
        return rect;
    }
    let turned = (old.forward() - new.forward()).norm() > tolerance.angular
        || (old.up() - new.up()).norm() > tolerance.angular;
    let [w, h] = image.size;
    let placed = || {
        let half = f64::from(h) / 2.0;
        let units = half / ViewProjection::new(*old, w, h).pixels_per_unit()?;
        let center = projection.model_to_pixel(&old.target())?;
        let top = projection.model_to_pixel(&(old.target() + old.up() * units))?;
        let scale = (center[1] - top[1]) / half;
        let points = |px: f64| (px / ppp) as f32;
        let placed = Rect::from_center_size(
            rect.min + egui::vec2(points(center[0]), points(center[1])),
            egui::vec2(points(f64::from(w) * scale), points(f64::from(h) * scale)),
        );
        (placed.is_finite() && placed.is_positive()).then_some(placed)
    };
    if turned {
        rect
    } else {
        placed().unwrap_or(rect)
    }
}

/// Names the viewport for accessibility: its label, the selection count and the prompt.
fn announce(
    ui: &Ui,
    response: &Response,
    localize: &dyn Localize,
    name: &str,
    selected: usize,
    prompt: Option<&Prompt>,
) {
    let name = resolve(
        localize,
        messages::VIEWPORT.message_id,
        &[("name", Value::Text(name.to_owned()))],
    );
    let description = describe(localize, selected, prompt);
    response.widget_info(|| WidgetInfo::labeled(egui::accesskit::Role::Canvas, true, &name));
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_description(description);
    });
}

/// The egui events of this frame that concern the viewport, in viewport pixels.
#[allow(
    clippy::too_many_arguments,
    reason = "what one frame's events are read against"
)]
fn collect_events(
    ui: &Ui,
    response: &Response,
    rect: Rect,
    blocked: Option<Rect>,
    ppp: f64,
    time: f64,
    pressed: bool,
    mut pans: impl FnMut(MouseWheelUnit, Vec2, MouseWheelSource) -> bool,
) -> Vec<ViewEvent> {
    // A menu, dialog or popup above the viewport takes the click: the viewport sees a press only
    // where its own layer is the topmost.
    let layer = ui.layer_id();
    let on_top = |p: Pos2| ui.ctx().layer_id_at(p).is_none_or(|top| top == layer);
    let free = |p: Pos2| rect.contains(p) && !blocked.is_some_and(|b| b.contains(p)) && on_top(p);
    let to_px = |p: Pos2| {
        [
            f64::from(p.x - rect.min.x) * ppp,
            f64::from(p.y - rect.min.y) * ppp,
        ]
    };
    let focused = response.has_focus();
    let hovered = response.hovered() || response.contains_pointer();
    let pointer = ui.input(|i| i.pointer.latest_pos());
    // The events are copied out first: asking the context for the layer under a point while the
    // input is borrowed would wait on itself.
    let mut raw = ui.input(|i| i.events.clone());
    // Raw motion comes between the positions of the pointer and says nothing more here.
    raw.retain(|e| !matches!(e, Event::MouseMoved(_)));
    {
        // A fast mouse moves many times in one frame. Only where it stops before the next event
        // counts: each move that is handled costs a pick.
        let next = raw.iter().skip(1).map(Some).chain([None]);
        let passing = |e: &Event| matches!(e, Event::PointerMoved(_));
        raw.iter()
            .zip(next)
            .filter(|(e, next)| !(passing(e) && next.is_some_and(passing)))
            .map(|(e, _)| e)
            .filter_map(|e| match *e {
                Event::PointerMoved(p) if pressed || (rect.contains(p) && !under_window(ui, p)) => {
                    Some(ViewEvent::Moved(to_px(p)))
                }
                Event::PointerMoved(_) => Some(ViewEvent::Left),
                Event::PointerButton {
                    pos,
                    button,
                    pressed: true,
                    modifiers,
                } if free(pos) => Some(ViewEvent::Pressed {
                    at: to_px(pos),
                    button,
                    modifiers,
                    time,
                }),
                Event::PointerButton {
                    pos,
                    button,
                    pressed: false,
                    ..
                } => Some(ViewEvent::Released {
                    at: to_px(pos),
                    button,
                }),
                Event::PointerGone => Some(ViewEvent::Left),
                Event::MouseWheel {
                    unit,
                    delta,
                    source,
                    modifiers,
                    ..
                } if hovered && pointer.is_none_or(free) => {
                    let step = match unit {
                        MouseWheelUnit::Point => 1.0,
                        MouseWheelUnit::Line => POINTS_PER_LINE,
                        MouseWheelUnit::Page => f64::from(rect.height()),
                    };
                    let [x, y] = [f64::from(delta.x) * step, f64::from(delta.y) * step];
                    if !(modifiers.command || modifiers.ctrl) && pans(unit, delta, source) {
                        Some(ViewEvent::Pan {
                            delta: [x * ppp, y * ppp],
                        })
                    } else {
                        Some(ViewEvent::Wheel {
                            at: to_px(pointer.unwrap_or(rect.center())),
                            points: y,
                        })
                    }
                }
                Event::Zoom(factor) if hovered => Some(ViewEvent::Zoom {
                    at: to_px(pointer.unwrap_or(rect.center())),
                    factor: f64::from(factor),
                }),
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } if focused => Some(ViewEvent::Key { key, modifiers }),
                _ => None,
            })
            .collect()
    }
}

/// The accessible description: the selection count, then the prompt text when a command is
/// prompting.
fn describe(localize: &dyn Localize, selected: usize, prompt: Option<&Prompt>) -> String {
    let count = i64::try_from(selected).unwrap_or(i64::MAX);
    let selection = resolve(
        localize,
        messages::VIEWPORT_SELECTION.message_id,
        &[("count", Value::Int(count))],
    );
    match prompt {
        None => selection,
        Some(p) => resolve(
            localize,
            messages::VIEWPORT_STATUS.message_id,
            &[
                ("selection", Value::Text(selection)),
                ("prompt", Value::Text(prompt_text(p, localize))),
            ],
        ),
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to 1..=u16::MAX first"
)]
fn pixel_size(rect: Rect, ppp: f64) -> [u32; 2] {
    let side = |points: f32| {
        let px = (f64::from(points) * ppp).round();
        if px.is_finite() {
            px.clamp(1.0, f64::from(u16::MAX)) as u32
        } else {
            1
        }
    };
    [side(rect.width()), side(rect.height())]
}

fn color(c: Color32, alpha: Option<u8>) -> Color {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    Color::from_srgb8([r, g, b, alpha.unwrap_or(a)])
}

/// The overlay of a rubber band at `scale` pixels per point: a window is a solid outline in
/// the selection color, a crossing a dashed outline in the pre-selection color, each over a
/// faint fill of its color, so the kinds differ in more than color.
#[must_use]
pub fn band_overlay(band: &Band, colors: &Colors, scale: f64) -> Overlay {
    let (x0, x1) = (
        band.start[0].min(band.end[0]),
        band.start[0].max(band.end[0]),
    );
    let (y0, y1) = (
        band.start[1].min(band.end[1]),
        band.start[1].max(band.end[1]),
    );
    let corners = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
    let (token, dashed) = match band.kind() {
        BandKind::Window => (colors.viewport_selection, false),
        BandKind::Crossing => (colors.viewport_preselection, true),
    };
    #[allow(clippy::cast_possible_truncation, reason = "a stroke width")]
    let width_px = scale.clamp(1.0, 8.0) as f32;
    let line = color(token, None);
    let mut primitives = Vec::new();
    if x1 - x0 >= 1.0 && y1 - y0 >= 1.0 {
        primitives.push(OverlayPrimitive::Fill {
            points: corners.iter().map(|c| Anchor::Screen(*c)).collect(),
            color: color(token, Some(BAND_FILL_ALPHA)),
        });
    }
    if dashed {
        for i in 0..4 {
            let (a, b) = (corners[i], corners[(i + 1) % 4]);
            let len = (b[0] - a[0]).hypot(b[1] - a[1]);
            let period = ((DASH + GAP) * scale).max(len / MAX_DASHES).max(1.0);
            let dash = period * DASH / (DASH + GAP);
            let mut s = 0.0;
            while s < len {
                let e = (s + dash).min(len);
                let at = |t: f64| {
                    Anchor::Screen([
                        a[0] + (b[0] - a[0]) * t / len,
                        a[1] + (b[1] - a[1]) * t / len,
                    ])
                };
                primitives.push(OverlayPrimitive::Polyline {
                    points: vec![at(s), at(e)],
                    closed: false,
                    width_px,
                    color: line,
                });
                s += period;
            }
        }
    } else {
        primitives.push(OverlayPrimitive::Polyline {
            points: corners.iter().map(|c| Anchor::Screen(*c)).collect(),
            closed: true,
            width_px,
            color: line,
        });
    }
    Overlay { primitives }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::ThemeId;

    struct Claim;

    impl PointerHandler for Claim {
        fn pointer(&mut self, _: &PointerEvent) -> bool {
            true
        }
    }

    #[test]
    fn escape_ends_a_claimed_press_and_its_release_belongs_to_nobody() {
        let frame = crate::gesture::tests::top();
        let projection = ViewProjection::new(frame, 100, 100);
        let mut widget = ViewportWidget::new();
        let mut claim = Claim;
        let mut handler: Option<&mut dyn PointerHandler> = Some(&mut claim);
        let mut offer = |event: ViewEvent| {
            widget.offer(&mut handler, &projection, Modifiers::NONE, &event, 1.0)
        };
        let button = egui::PointerButton::Primary;
        assert!(offer(ViewEvent::Pressed {
            at: [10.0, 10.0],
            button,
            modifiers: Modifiers::NONE,
            time: 0.0,
        }));
        assert!(offer(ViewEvent::Key {
            key: egui::Key::Escape,
            modifiers: Modifiers::NONE,
        }));
        assert!(!offer(ViewEvent::Released {
            at: [50.0, 50.0],
            button,
        }));
        assert!(widget.claim_cancelled);
        assert!(!widget.holds_product_press());
    }

    #[test]
    fn grid_spacing_steps_in_one_two_five_and_keeps_lines_apart() {
        for ppu in [0.001, 0.37, 1.0, 4.5, 80.0, 1.0e6] {
            let step = grid_spacing(ppu).unwrap();
            assert!(step * ppu >= MIN_GRID_PIXELS * 0.999, "{ppu} {step}");
            assert!(step * ppu < MIN_GRID_PIXELS * 2.6, "{ppu} {step}");
            let decade = 10f64.powf(step.log10().floor());
            let mantissa = (step / decade).round();
            assert!([1.0, 2.0, 5.0].contains(&mantissa), "{step}");
        }
        assert_eq!(grid_spacing(1.0), Some(20.0));
        assert_eq!(grid_spacing(0.0), None);
        assert_eq!(grid_spacing(f64::NAN), None);
    }

    #[test]
    fn window_and_crossing_bands_differ_in_outline_and_color() {
        let colors = ThemeId::Light.theme().colors;
        let lines = |o: &Overlay| {
            o.primitives
                .iter()
                .filter(|p| matches!(p, OverlayPrimitive::Polyline { .. }))
                .count()
        };
        let window = band_overlay(
            &Band {
                start: [10.0, 10.0],
                end: [110.0, 60.0],
            },
            &colors,
            1.0,
        );
        let crossing = band_overlay(
            &Band {
                start: [110.0, 60.0],
                end: [10.0, 10.0],
            },
            &colors,
            1.0,
        );
        assert_eq!(lines(&window), 1, "one closed solid outline");
        assert!(lines(&crossing) > 20, "dashes");
        let fill = |o: &Overlay| match o.primitives.first() {
            Some(OverlayPrimitive::Fill { color, .. }) => *color,
            other => panic!("{other:?}"),
        };
        assert_ne!(fill(&window), fill(&crossing));
        // Huge bands keep a bounded number of dashes; a zero-size band has no fill.
        let huge = band_overlay(
            &Band {
                start: [1e9, 0.0],
                end: [0.0, 1e9],
            },
            &colors,
            1.0,
        );
        assert!(lines(&huge) <= 4 * 257);
        let dot = band_overlay(
            &Band {
                start: [5.0, 5.0],
                end: [5.0, 5.0],
            },
            &colors,
            1.0,
        );
        assert!(
            dot.primitives
                .iter()
                .all(|p| !matches!(p, OverlayPrimitive::Fill { .. }))
        );
    }

    #[test]
    fn a_whole_step_right_after_a_touchpad_one_still_pans() {
        let mut w = ViewportWidget::new();
        let mut pans = |time, y| {
            let step = Vec2::new(0.0, y);
            w.pans(time, MouseWheelUnit::Line, step, MouseWheelSource::Unknown)
        };
        assert!(!pans(1.0, 1.0));
        assert!(pans(2.0, 0.5));
        assert!(pans(2.1, 1.0));
        assert!(!pans(3.0, 1.0));
    }
}
