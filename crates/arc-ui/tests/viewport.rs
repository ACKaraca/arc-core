//! The viewport widget through a headless egui context (CORE-UI-005, CORE-UI-029, CORE-UI-027
//! for the viewport): a click on an object rendered by the `arc-gpu` adapter gives its
//! selection intent, two viewports behave identically with independent or linked cameras, and
//! the accessibility tree names the viewport and describes its selection and prompt.

#![cfg(feature = "viewport")]
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::too_many_lines,
    reason = "tests"
)]

use arc_base::error::Value;
use arc_base::id::Identifier;
use arc_base::math::{Point3, Vector3};
use arc_base::{Color, Limits, ObjectId, Tolerance};
use arc_command::prompt::{Accept, PointDims, Prompt};
use arc_geom::view::{Projection, ViewFrame};
use arc_gpu::{
    Gpu, GpuSettings, ItemKey, MeshInstance, MeshItem, PickHit, PickRegion, RenderItem,
    RenderSettings, Renderer, Scene, SceneLimits,
};
use arc_mesh::TriMesh;
use arc_ui::egui::{self, accesskit};
use arc_ui::{
    Intent, Localize, ScenePicker, ScrollDevice, ThemeId, UiScale, ViewLink, ViewPicker,
    ViewportCommands, ViewportImage, ViewportInput, ViewportOutput, ViewportWidget, object_list,
};

struct English;
impl Localize for English {
    fn message(&self, id: &str, args: &[(&str, Value)]) -> Option<String> {
        let arg = |name: &str| {
            args.iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| match v {
                    Value::Text(t) => t.clone(),
                    Value::Int(n) => n.to_string(),
                    other => format!("{other:?}"),
                })
                .unwrap_or_default()
        };
        Some(match id {
            "ui-viewport" => format!("{} viewport", arg("name")),
            "ui-viewport-selection" => format!("{} objects selected", arg("count")),
            "ui-viewport-status" => format!("{}. {}", arg("selection"), arg("prompt")),
            "demo-pick-point" => "Pick the first point".to_owned(),
            _ => return None,
        })
    }
}

fn top(height: f64) -> ViewFrame {
    ViewFrame::new(
        Point3::new(0.0, 0.0, 50.0),
        Point3::origin(),
        Vector3::y(),
        Projection::Orthographic { height },
        1.0,
        1000.0,
    )
    .unwrap()
}

fn pass<R>(
    ctx: &egui::Context,
    events: Vec<egui::Event>,
    mut ui_fn: impl FnMut(&mut egui::Ui) -> R,
) -> (Vec<accesskit::Node>, R) {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(400.0, 300.0),
        )),
        events,
        ..Default::default()
    };
    let mut result = None;
    let mut full = ctx.run_ui(input, |ui| result = Some(ui_fn(ui)));
    full.textures_delta.clear();
    let nodes = full
        .platform_output
        .accesskit_update
        .map(|u| u.nodes.into_iter().map(|(_, n)| n).collect())
        .unwrap_or_default();
    (nodes, result.unwrap())
}

fn button(at: egui::Pos2, pressed: bool, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers,
    }
}

fn click(at: egui::Pos2) -> Vec<egui::Event> {
    vec![
        egui::Event::PointerMoved(at),
        button(at, true, egui::Modifiers::NONE),
        button(at, false, egui::Modifiers::NONE),
    ]
}

fn select(ids: &[ObjectId], gesture: &str) -> Intent {
    Intent::new("core.select.set")
        .with("objects", object_list(ids))
        .with("mode", "replace")
        .with("gesture", gesture)
}

/// The square of side 2 in the xy plane, centered on the origin and facing +z.
fn square() -> TriMesh {
    let p = |x, y| Point3::new(x, y, 0.0);
    TriMesh::new(
        vec![p(-1.0, -1.0), p(1.0, -1.0), p(1.0, 1.0), p(-1.0, 1.0)],
        vec![[0, 1, 2], [0, 2, 3]],
        &Limits::DEFAULT,
    )
    .unwrap()
}

/// The position in egui points of model point `p` inside a viewport shown at `out`.
fn screen(out: &ViewportOutput, frame: &ViewFrame, p: Point3) -> egui::Pos2 {
    let rect = out.response.rect;
    let ndc = frame
        .project(&p, f64::from(out.size[0]) / f64::from(out.size[1]))
        .unwrap();
    egui::pos2(
        rect.min.x + ((ndc.x + 1.0) / 2.0) as f32 * rect.width(),
        rect.min.y + ((1.0 - ndc.y) / 2.0) as f32 * rect.height(),
    )
}

#[test]
fn clicking_an_object_rendered_by_the_adapter_gives_its_selection_intent() {
    let gpu = Gpu::new(&GpuSettings::default()).unwrap_or_else(|e| {
        panic!(
            "no usable graphics adapter ({}); on Linux install the software Vulkan driver",
            e.code()
        )
    });
    let mut scene = Scene::new(&gpu, SceneLimits::DEFAULT).unwrap();
    let mut renderer = Renderer::new(&gpu);
    let settings = RenderSettings::default();
    let geometry = scene.add_geometry(&square(), &Point3::origin()).unwrap();
    let (a, b) = (ObjectId::from_u128(1), ObjectId::from_u128(2));
    let at = |x: f32, y: f32| MeshInstance {
        transform: [[8.0, 0.0, 0.0, x], [0.0, 8.0, 0.0, y], [0.0, 0.0, 8.0, 0.0]],
        ..MeshInstance::new(Color::WHITE)
    };
    let item = |x, y| {
        vec![RenderItem::Mesh(MeshItem {
            geometry,
            origin: Point3::origin(),
            instances: vec![at(x, y)],
        })]
    };
    scene
        .update(vec![(a, item(20.0, 10.0)), (b, item(-30.0, -15.0))])
        .unwrap();

    let frame = top(100.0);
    let colors = ThemeId::Light.theme().colors;
    let commands = ViewportCommands::default();
    let tolerance = Tolerance::DEFAULT;
    let ctx = egui::Context::default();
    let mut widget = ViewportWidget::new();
    let mut show = |events: Vec<egui::Event>,
                    renderer: &mut Renderer,
                    scene: &mut Scene,
                    texture: Option<egui::TextureId>| {
        pass(&ctx, events, |ui| {
            let mut picker = ScenePicker {
                renderer: &mut *renderer,
                scene: &mut *scene,
                settings: &settings,
            };
            widget.show(
                ui,
                ViewportInput {
                    image: texture.map(|texture| ViewportImage {
                        texture,
                        camera: frame,
                        size: [400, 300],
                    }),
                    frame: &frame,
                    prompt: None,
                    selected: 0,
                    picker: &mut picker,
                    commands: &commands,
                    localize: &English,
                    colors: &colors,
                    scale: UiScale::NORMAL,
                    tolerance: &tolerance,
                    name: "Top",
                    time: 0.0,
                    product: None,
                },
            )
        })
        .1
    };
    // The first frame reports the size; the caller renders at it and registers the texture.
    let first = show(vec![], &mut renderer, &mut scene, None);
    let [w, h] = first.size;
    let image = renderer
        .render_to_image(&mut scene, &frame, w, h, &settings)
        .unwrap();
    let handle = ctx.load_texture(
        "viewport",
        egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &image.rgba8),
        egui::TextureOptions::LINEAR,
    );
    let id = handle.id();
    // The pixel under object a is drawn (white) in the frame the widget shows.
    let pa = screen(&first, &frame, Point3::new(20.0, 10.0, 0.0));
    let px = image
        .pixel(
            ((pa.x - first.response.rect.min.x) as u32).min(w - 1),
            ((pa.y - first.response.rect.min.y) as u32).min(h - 1),
        )
        .unwrap();
    assert!(px[0] > 128, "object drawn under the click point: {px:?}");

    let out = show(click(pa), &mut renderer, &mut scene, Some(id));
    assert_eq!(out.intent, Some(select(&[a], "click")));
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    // Hovering b pre-selects it without an intent.
    let pb = screen(&first, &frame, Point3::new(-30.0, -15.0, 0.0));
    let out = show(
        vec![egui::Event::PointerMoved(pb)],
        &mut renderer,
        &mut scene,
        Some(id),
    );
    assert_eq!((out.hover, out.intent), (Some(b), None));
    // Right to left over both is a crossing selection of both; the band is an overlay.
    let (from, to) = (pa + egui::vec2(40.0, -40.0), pb + egui::vec2(0.0, 10.0));
    let mid = from + (to - from) / 2.0;
    let out = show(
        vec![
            egui::Event::PointerMoved(from),
            button(from, true, egui::Modifiers::NONE),
            egui::Event::PointerMoved(mid),
        ],
        &mut renderer,
        &mut scene,
        Some(id),
    );
    assert!(!out.overlay.primitives.is_empty());
    let out = show(
        vec![
            egui::Event::PointerMoved(to),
            button(to, false, egui::Modifiers::NONE),
        ],
        &mut renderer,
        &mut scene,
        Some(id),
    );
    assert_eq!(out.intent, Some(select(&[a, b], "crossing")));
    assert!(out.overlay.primitives.is_empty());
    drop(handle);
}

/// Object 1 covers pixels 10..30 in both directions of every viewport.
struct Fake;
impl ViewPicker for Fake {
    fn pick(
        &mut self,
        _: &ViewFrame,
        _: u32,
        _: u32,
        r: &PickRegion,
    ) -> arc_base::Result<Vec<PickHit>> {
        let overlap = r.x < 30 && r.x + r.width > 10 && r.y < 30 && r.y + r.height > 10;
        Ok(if overlap {
            vec![PickHit {
                key: ItemKey {
                    object: ObjectId::from_u128(1),
                    sub: 0,
                },
                element: 0,
            }]
        } else {
            Vec::new()
        })
    }
    fn bounds(&mut self) -> Option<(Point3, f64)> {
        None
    }
}

struct Two {
    widgets: [ViewportWidget; 3],
    frames: [ViewFrame; 3],
    /// Whether a floating window lies over the first viewport.
    covered: bool,
}

impl Two {
    /// Shows three viewports side by side; returns their outputs and applies their cameras.
    fn show(&mut self, ctx: &egui::Context, events: Vec<egui::Event>) -> Vec<ViewportOutput> {
        let colors = ThemeId::Dark.theme().colors;
        let commands = ViewportCommands::default();
        let tolerance = Tolerance::DEFAULT;
        let frames = self.frames;
        let covered = self.covered;
        let outs = pass(ctx, events, |ui| {
            if covered {
                egui::Window::new("Figures")
                    .fixed_pos(egui::Pos2::ZERO)
                    .show(ui.ctx(), |ui| ui.allocate_space(egui::vec2(100.0, 100.0)));
            }
            let mut outs = Vec::new();
            ui.columns(3, |cols| {
                for ((col, widget), frame) in cols.iter_mut().zip(&mut self.widgets).zip(&frames) {
                    outs.push(widget.show(
                        col,
                        ViewportInput {
                            image: None,
                            frame,
                            prompt: None,
                            selected: 0,
                            picker: &mut Fake,
                            commands: &commands,
                            localize: &English,
                            colors: &colors,
                            scale: UiScale::NORMAL,
                            tolerance: &tolerance,
                            name: "Side",
                            time: 0.0,
                            product: None,
                        },
                    ));
                }
            });
            outs
        })
        .1;
        for (frame, out) in self.frames.iter_mut().zip(&outs) {
            if let Some(c) = out.camera {
                *frame = c;
            }
        }
        outs
    }
}

#[test]
fn several_viewports_select_identically_with_independent_or_linked_cameras() {
    let link = ViewLink::new();
    let mut views = Two {
        widgets: [
            ViewportWidget::linked(link.clone()),
            ViewportWidget::linked(link),
            ViewportWidget::new(),
        ],
        frames: [top(100.0), top(100.0), top(100.0)],
        covered: false,
    };
    let ctx = egui::Context::default();
    let outs = views.show(&ctx, vec![]);
    let origins: Vec<egui::Pos2> = outs.iter().map(|o| o.response.rect.min).collect();
    // The same click in each viewport gives the same intent.
    for (i, origin) in origins.iter().enumerate() {
        views.show(&ctx, vec![]);
        let outs = views.show(&ctx, click(*origin + egui::vec2(20.0, 20.0)));
        for (j, out) in outs.iter().enumerate() {
            let want = (i == j).then(|| select(&[ObjectId::from_u128(1)], "click"));
            assert_eq!(out.intent, want, "viewport {j} after a click in {i}");
        }
        // Cycling state is per viewport: a click on empty space selects nothing.
        let outs = views.show(&ctx, click(*origin + egui::vec2(60.0, 60.0)));
        assert!(outs.iter().all(|o| o.intent.is_none()));
    }
    // The wheel over the unlinked viewport moves only its camera.
    let wheel = |at: egui::Pos2| {
        vec![
            egui::Event::PointerMoved(at),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, 100.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    };
    let outs = views.show(&ctx, wheel(origins[2] + egui::vec2(40.0, 40.0)));
    assert!(outs[2].camera.is_some());
    assert!(outs[0].camera.is_none() && outs[1].camera.is_none());
    assert_eq!(views.frames[0], top(100.0));
    // The wheel over a linked viewport moves it; the other linked one, drawn after it,
    // follows in the same frame, and the unlinked one keeps its camera.
    let unlinked = views.frames[2];
    let outs = views.show(&ctx, wheel(origins[0] + egui::vec2(40.0, 40.0)));
    assert!(outs[0].camera.is_some());
    assert_eq!(outs[1].camera, outs[0].camera);
    let outs = views.show(&ctx, vec![]);
    assert!(outs.iter().all(|o| o.camera.is_none()));
    // Moving the second one: the first, drawn before it, follows on its next frame.
    let outs = views.show(&ctx, wheel(origins[1] + egui::vec2(40.0, 40.0)));
    assert!(outs[0].camera.is_none() && outs[1].camera.is_some());
    let outs = views.show(&ctx, vec![]);
    assert_eq!(outs[0].camera, Some(views.frames[1]));
    assert_eq!(views.frames[0], views.frames[1]);
    assert_eq!(views.frames[2], unlinked);
}

#[test]
fn a25_a_viewport_wider_than_the_renderer_draws_asks_for_a_smaller_image() {
    let ctx = egui::Context::default();
    let colors = ThemeId::HighContrastLight.theme().colors;
    let commands = ViewportCommands::default();
    let tolerance = Tolerance::DEFAULT;
    let frame = top(100.0);
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(10_000.0, 400.0),
        )),
        ..Default::default()
    };
    let mut widget = ViewportWidget::new();
    let mut size = None;
    let mut full = ctx.run_ui(input, |ui| {
        let out = widget.show(
            ui,
            ViewportInput {
                image: None,
                frame: &frame,
                prompt: None,
                selected: 0,
                picker: &mut Fake,
                commands: &commands,
                localize: &English,
                colors: &colors,
                scale: UiScale::NORMAL,
                tolerance: &tolerance,
                name: "Top",
                time: 0.0,
                product: None,
            },
        );
        size = Some((out.size, out.pixels_per_point, out.response.rect));
    });
    full.textures_delta.clear();
    let (size, ppp, rect) = size.unwrap();
    assert_eq!(size[0], 8192);
    // Both sides shrink by the same factor, so the picture stretches back without distortion.
    let expected = (f64::from(rect.height()) * ppp).round();
    assert!((f64::from(size[1]) - expected).abs() < 0.5, "{size:?}");
    assert!(ppp < 1.0);
}

/// Where the widget paints an image drawn for `drawn` at `size` while its camera is `now`, and
/// what it returned.
fn painted_image(
    drawn: ViewFrame,
    size: [u32; 2],
    now: &ViewFrame,
) -> (egui::Rect, ViewportOutput) {
    let texture = egui::TextureId::User(7);
    let ctx = egui::Context::default();
    let colors = ThemeId::Dark.theme().colors;
    let mut out = None;
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(400.0, 300.0),
        )),
        ..Default::default()
    };
    let mut full = ctx.run_ui(input, |ui| {
        out = Some(ViewportWidget::new().show(
            ui,
            ViewportInput {
                image: Some(ViewportImage {
                    texture,
                    camera: drawn,
                    size,
                }),
                frame: now,
                prompt: None,
                selected: 0,
                picker: &mut Fake,
                commands: &ViewportCommands::default(),
                localize: &English,
                colors: &colors,
                scale: UiScale::NORMAL,
                tolerance: &Tolerance::DEFAULT,
                name: "Top",
                time: 0.0,
                product: None,
            },
        ));
    });
    full.textures_delta.clear();
    let at = full
        .shapes
        .iter()
        .find(|s| s.shape.texture_id() == texture)
        .unwrap()
        .shape
        .visual_bounding_rect();
    (at, out.unwrap())
}

#[test]
fn an_image_of_an_older_camera_stays_with_the_overlays() {
    // Far from the origin, as in a drawing with site coordinates.
    let view = |x: f64, y: f64, projection| {
        let target = Point3::new(500_000.0 + x, 4_000_000.0 + y, 0.0);
        ViewFrame::new(
            target + Vector3::new(0.0, 0.0, 50.0),
            target,
            Vector3::y(),
            projection,
            1.0,
            1000.0,
        )
        .unwrap()
    };
    let flat = |height| Projection::Orthographic { height };
    let deep = Projection::Perspective { vertical_fov: 0.8 };
    let old = view(0.0, 0.0, flat(100.0));
    let size = painted_image(old, [1, 1], &old).1.size;
    let half = [size[0] / 2, size[1]];
    for (what, drawn, size, now) in [
        ("panned", old, size, view(30.0, -12.0, flat(100.0))),
        ("zoomed", old, size, view(4.0, 7.0, flat(40.0))),
        ("resized", old, half, old),
        (
            "panned in perspective",
            view(0.0, 0.0, deep),
            size,
            view(9.0, 5.0, deep),
        ),
    ] {
        let (image, out) = painted_image(drawn, size, &now);
        for (x, y) in [(0.0, 0.0), (20.0, 10.0), (-15.0, 18.0)] {
            let p = Point3::new(500_000.0 + x, 4_000_000.0 + y, 0.0);
            let ndc = drawn
                .project(&p, f64::from(size[0]) / f64::from(size[1]))
                .unwrap();
            let in_image = image.min
                + egui::vec2(
                    ((ndc.x + 1.0) / 2.0) as f32 * image.width(),
                    ((1.0 - ndc.y) / 2.0) as f32 * image.height(),
                );
            let overlay = screen(&out, &now, p);
            assert!(
                in_image.distance(overlay) < 1.0,
                "{what}: {in_image} in the image, {overlay} in the overlays"
            );
        }
    }
    // At rest the image fills the widget exactly.
    let (image, out) = painted_image(old, size, &old);
    assert_eq!(image, out.response.rect);
}

#[test]
fn the_viewport_exposes_its_name_role_selection_and_prompt() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let colors = ThemeId::HighContrastLight.theme().colors;
    let commands = ViewportCommands::default();
    let tolerance = Tolerance::DEFAULT;
    let frame = top(100.0);
    let prompt = Prompt::new(
        "start",
        "demo-pick-point",
        Accept::Point {
            dims: PointDims::Two,
        },
    );
    let mut widget = ViewportWidget::new();
    let mut node = |prompt: Option<&Prompt>, selected: usize| {
        let (nodes, _) = pass(&ctx, vec![], |ui| {
            widget.show(
                ui,
                ViewportInput {
                    image: None,
                    frame: &frame,
                    prompt,
                    selected,
                    picker: &mut Fake,
                    commands: &commands,
                    localize: &English,
                    colors: &colors,
                    scale: UiScale::NORMAL,
                    tolerance: &tolerance,
                    name: "Top",
                    time: 0.0,
                    product: None,
                },
            )
        });
        nodes
            .into_iter()
            .find(|n| n.role() == accesskit::Role::Canvas)
            .expect("viewport node")
    };
    let idle = node(None, 2);
    assert_eq!(idle.label(), Some("Top viewport"));
    assert_eq!(idle.description(), Some("2 objects selected"));
    let prompting = node(Some(&prompt), 0);
    assert_eq!(
        prompting.description(),
        Some("0 objects selected. Pick the first point")
    );
}

#[test]
fn the_pointer_over_a_window_highlights_nothing_under_it() {
    let mut views = Two {
        widgets: [
            ViewportWidget::new(),
            ViewportWidget::new(),
            ViewportWidget::new(),
        ],
        frames: [top(100.0), top(100.0), top(100.0)],
        covered: false,
    };
    let ctx = egui::Context::default();
    let on = views.show(&ctx, vec![])[0].response.rect.min + egui::vec2(20.0, 20.0);
    let mut moved = |covered, by| {
        views.covered = covered;
        views.show(&ctx, vec![]);
        let to = on + egui::vec2(by, 0.0);
        let events = vec![egui::Event::PointerMoved(to)];
        views.show(&ctx, events)[0].hover
    };
    assert_eq!(moved(false, 0.0), Some(ObjectId::from_u128(1)));
    assert_eq!(moved(true, 1.0), None);
    assert_eq!(moved(false, 2.0), Some(ObjectId::from_u128(1)));
}

#[test]
fn a_touchpad_scroll_pans_both_ways_and_a_wheel_zooms() {
    let link = ViewLink::new();
    let mut views = Two {
        widgets: [
            ViewportWidget::linked(link.clone()),
            ViewportWidget::linked(link),
            ViewportWidget::new(),
        ],
        frames: [top(100.0), top(100.0), top(100.0)],
        covered: false,
    };
    let ctx = egui::Context::default();
    let origin = views.show(&ctx, vec![])[2].response.rect.min;
    let mut scroll = |unit, x: f32, y: f32, modifiers, device| {
        views.widgets[2].scroll = device;
        views.frames[2] = top(100.0);
        views.show(&ctx, vec![]);
        views.show(
            &ctx,
            vec![
                egui::Event::PointerMoved(origin + egui::vec2(40.0, 40.0)),
                egui::Event::MouseWheel {
                    unit,
                    delta: egui::vec2(x, y),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers,
                },
            ],
        );
        let after = views.frames[2];
        let zoomed = after.projection() != top(100.0).projection();
        let moved = after.target() - top(100.0).target();
        (zoomed, moved.x, moved.y)
    };
    use egui::{Modifiers as M, MouseWheelUnit::Line, MouseWheelUnit::Point};
    // A wheel notch zooms.
    assert!(scroll(Line, 0.0, 1.0, M::NONE, ScrollDevice::Auto).0);
    // Points, a fraction of a notch and sideways scrolls pan: the content follows the fingers.
    for (unit, x, y) in [(Point, 30.0, 20.0), (Line, 0.5, 0.25)] {
        let (zoomed, dx, dy) = scroll(unit, x, y, M::NONE, ScrollDevice::Auto);
        assert!(!zoomed && dx < 0.0 && dy > 0.0, "{dx} {dy}");
    }
    // With Ctrl it zooms, and the setting overrides what the event suggests.
    assert!(scroll(Point, 0.0, 20.0, M::COMMAND, ScrollDevice::Auto).0);
    assert!(scroll(Point, 0.0, 20.0, M::NONE, ScrollDevice::Mouse).0);
    assert!(!scroll(Line, 0.0, 1.0, M::NONE, ScrollDevice::Touchpad).0);
}
