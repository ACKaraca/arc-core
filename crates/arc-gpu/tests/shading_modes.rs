//! CORE-GPU-014: shading modes. Each mode matches its analytic picture, and switching mode
//! writes no scene buffer.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "tests fail by panicking; pixel arithmetic on small images"
)]

mod support;

use arc_base::Color;
use arc_base::math::{Point3, Vector3};
use arc_geom::view::{Projection, ViewFrame};
use arc_gpu::draft::{DRAFT_FILL, GROUND};
use arc_gpu::{
    Image, Ink, Lighting, LineItem, LinePath, LineStyle, LineWidth, Look, MeshInstance, MeshItem,
    RenderItem, RenderSettings, Scene, ShadingMode, WriteCounters,
};
use support::{ids, linear, setup, square, top_view};

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const YELLOW: [u8; 4] = [255, 255, 0, 255];
const BLACK: [u8; 4] = [0, 0, 0, 255];
const SIZE: u32 = 96;

/// A square of side `2 · scale` centered on `center`, tilted about x by `tilt` degrees.
fn square_at(center: Point3, scale: f32, tilt: f32, color: Color) -> MeshInstance {
    let (s, c) = tilt.to_radians().sin_cos();
    MeshInstance {
        transform: [
            [scale, 0.0, 0.0, center.x as f32],
            [0.0, scale * c, -scale * s, center.y as f32],
            [0.0, scale * s, scale * c, center.z as f32],
        ],
        ..MeshInstance::new(color)
    }
}

/// One model unit per pixel; pixel `(px, py)` has its center at
/// `(px + 0.5 − 48, 48 − py − 0.5)`.
///
/// - A: red square, side 20, at z = 0, pixels 38..=57 on both axes.
/// - B: green square, side 20, at z = −5, behind A, pixels 48..=67 by 38..=57: its left
///   edge (x = 0, the boundary of column 48) runs behind A.
/// - C: white square tilted 60 degrees about x (Lambert 0.5), centered on pixel (18, 18).
fn populate(scene: &mut Scene) {
    let geometry = scene.add_geometry(&square(), &Point3::origin()).unwrap();
    let id = ids(3);
    let item = |instance| {
        vec![RenderItem::Mesh(MeshItem {
            geometry,
            origin: Point3::origin(),
            instances: vec![instance],
        })]
    };
    scene
        .update(vec![
            (
                id[0],
                item(square_at(
                    Point3::origin(),
                    10.0,
                    0.0,
                    Color::new(1.0, 0.0, 0.0, 1.0),
                )),
            ),
            (
                id[1],
                item(square_at(
                    Point3::new(10.0, 0.0, -5.0),
                    10.0,
                    0.0,
                    Color::new(0.0, 1.0, 0.0, 1.0),
                )),
            ),
            (
                id[2],
                item(square_at(
                    Point3::new(-29.5, 29.5, 0.0),
                    10.0,
                    60.0,
                    Color::WHITE,
                )),
            ),
        ])
        .unwrap();
}

/// Whether one of the columns `columns` of row `row` has exactly `color`: a one-pixel edge on
/// a pixel boundary lights the column on either side, depending on the rasterizer.
fn edge_at(image: &Image, columns: [u32; 2], row: u32, color: [u8; 4]) -> bool {
    columns.iter().any(|x| image.pixel(*x, row) == Some(color))
}

#[test]
fn every_mode_matches_its_analytic_picture_and_switching_writes_nothing() {
    let (_, mut scene, mut renderer) = setup();
    populate(&mut scene);
    let frame = top_view(Point3::origin(), f64::from(SIZE));
    let mut settings = RenderSettings {
        edge_color: Color::new(1.0, 1.0, 0.0, 1.0),
        ..RenderSettings::DEFAULT
    };
    renderer
        .render_to_image(&mut scene, &frame, SIZE, SIZE, &settings)
        .unwrap();
    for mode in ShadingMode::ALL {
        settings.mode = mode;
        let image = renderer
            .render_to_image(&mut scene, &frame, SIZE, SIZE, &settings)
            .unwrap();
        assert_eq!(
            scene.last_frame_writes(),
            WriteCounters::default(),
            "{mode:?}: switching mode writes no scene buffer"
        );
        check(mode, &image, &settings);
    }
}

/// The analytic picture of `mode`.
#[allow(clippy::cognitive_complexity)] // One arm per mode.
fn check(mode: ShadingMode, image: &Image, settings: &RenderSettings) {
    let at = |x, y| image.pixel(x, y).unwrap();
    // A's left edge is the boundary of column 38; B's hidden edge that of column 48; B's
    // right edge that of column 68.
    let a_edge = edge_at(image, [37, 38], 44, RED);
    let b_hidden_edge = edge_at(image, [47, 48], 44, GREEN);
    let b_right_edge = edge_at(image, [67, 68], 44, GREEN);
    let tilted = linear(at(18, 18)[0]);
    match mode {
        ShadingMode::Shaded | ShadingMode::ConsistentColors => {
            assert_eq!(at(43, 44), RED, "{mode:?}: A's face");
            assert_eq!(at(52, 44), RED, "{mode:?}: A hides B");
            assert_eq!(at(62, 44), GREEN, "{mode:?}: B beside A");
            assert_eq!(at(37, 44), BLACK, "{mode:?}: no edges");
            let expected = if mode == ShadingMode::Shaded {
                0.25 + 0.75 * 0.5
            } else {
                1.0
            };
            assert!((tilted - expected).abs() < 0.01, "{mode:?}: {tilted}");
        }
        ShadingMode::ShadedWithEdges => {
            assert_eq!(at(43, 44), RED);
            assert!(edge_at(image, [37, 38], 44, YELLOW), "A's edge");
            assert!(edge_at(image, [67, 68], 44, YELLOW), "B's visible edge");
            assert!(!edge_at(image, [47, 48], 44, YELLOW), "B's edge behind A");
            // The diagonal of A's two coplanar triangles is not a feature edge.
            for (x, y) in [(47, 47), (48, 47), (48, 48), (47, 48), (49, 46)] {
                assert_eq!(at(x, y), RED, "diagonal at ({x}, {y})");
            }
            assert!((tilted - 0.625).abs() < 0.01);
        }
        ShadingMode::Wireframe => {
            assert_eq!(at(43, 44), BLACK, "no faces");
            assert!(a_edge && b_right_edge);
            assert!(b_hidden_edge, "no hidden-line removal");
        }
        ShadingMode::HiddenLine => {
            assert_eq!(at(43, 44), BLACK, "faces only hide");
            assert!(a_edge && b_right_edge);
            assert!(!b_hidden_edge, "B's edge behind A is hidden");
            assert!(
                !edge_at(image, [47, 48], 44, GREEN) && at(47, 44)[1] == 0,
                "no trace of B behind A"
            );
        }
        ShadingMode::Realistic => {
            let [r, g, _, _] = at(43, 44);
            assert!(r > 100 && r > 2 * g, "A's face keeps its hue");
            assert_eq!(at(37, 44), BLACK, "no edges");
        }
        ShadingMode::XRay => {
            let opacity = f64::from(settings.xray_opacity);
            let red = linear(at(43, 44)[0]);
            assert!((red - opacity).abs() < 0.01, "{red}");
            assert!(b_hidden_edge, "edges are visible through faces");
            assert!(a_edge && b_right_edge);
        }
    }
}

#[test]
fn edges_are_uploaded_once_with_the_geometry() {
    let (_, mut scene, _) = setup();
    scene
        .add_geometry(&support::cube(), &Point3::origin())
        .unwrap();
    // 12 triangles (36 indices) and the cube's 12 feature edges (24 indices).
    assert_eq!(scene.pending_writes().index, (36 + 24) * 4);
}

/// Renders squares of side 20 around the origin, one object each in the order given, and a wide
/// line of 80 % gray above them, and returns the pixels at the center and on the line.
fn center_and_line(instances: &[MeshInstance], settings: &RenderSettings) -> [[u8; 4]; 2] {
    let (_, mut scene, mut renderer) = setup();
    let geometry = scene.add_geometry(&square(), &Point3::origin()).unwrap();
    let id = ids(instances.len() + 1);
    let mut updates: Vec<_> = instances
        .iter()
        .zip(&id)
        .map(|(instance, id)| {
            let mesh = MeshItem {
                geometry,
                origin: Point3::origin(),
                instances: vec![*instance],
            };
            (*id, vec![RenderItem::Mesh(mesh)])
        })
        .collect();
    let line = LineItem {
        origin: Point3::origin(),
        paths: vec![LinePath {
            points: vec![[-20.0, 25.0, 0.0], [20.0, 25.0, 0.0]],
            closed: false,
        }],
        style: LineStyle::round(LineWidth::Screen(6.0)),
        color: Color::new(0.8, 0.8, 0.8, 1.0),
    };
    updates.push((*id.last().unwrap(), vec![RenderItem::Lines(line)]));
    scene.update(updates).unwrap();
    let frame = top_view(Point3::origin(), f64::from(SIZE));
    let image = renderer
        .render_to_image(&mut scene, &frame, SIZE, SIZE, settings)
        .unwrap();
    [
        image.pixel(48, 48).unwrap(),
        image.pixel(48, 48 - 25).unwrap(),
    ]
}

#[test]
fn soft_light_keeps_a_tilted_face_lighter_than_the_headlight() {
    let gray = Color::new(0.5, 0.5, 0.5, 1.0);
    let tilted = [square_at(Point3::origin(), 10.0, 75.0, gray)];
    let [head, _] = center_and_line(&tilted, &RenderSettings::DEFAULT);
    let soft = RenderSettings {
        lighting: Lighting::Soft,
        ..RenderSettings::DEFAULT
    };
    let [soft, _] = center_and_line(&tilted, &soft);
    let facing = [square_at(Point3::origin(), 10.0, 0.0, gray)];
    let [full, _] = center_and_line(&facing, &RenderSettings::DEFAULT);
    assert!(head[0] < soft[0] && soft[0] < full[0], "{head:?} {soft:?}");
}

#[test]
fn ink_on_light_turns_drawings_over_and_leaves_the_faces_of_the_model() {
    let white = square_at(Point3::origin(), 10.0, 0.0, Color::WHITE);
    let mut fill = white;
    fill.flags = DRAFT_FILL;
    let light = RenderSettings {
        ink: Ink::OnLight,
        ..RenderSettings::DEFAULT
    };
    let [face, line] = center_and_line(&[white], &light);
    assert_eq!(face, [255; 4]);
    assert!(line[0] < 90, "a light line is dark on light: {line:?}");
    let [filled, _] = center_and_line(&[fill], &light);
    assert_eq!(filled, BLACK);
    let [filled, line] = center_and_line(&[fill], &RenderSettings::DEFAULT);
    assert!(filled[0] == 255 && line[0] > 200, "{filled:?} {line:?}");
}

#[test]
fn a_face_in_the_plane_of_the_ground_shows_over_it() {
    let red = square_at(Point3::origin(), 10.0, 0.0, Color::new(1.0, 0.0, 0.0, 1.0));
    let mut ground = square_at(Point3::origin(), 20.0, 0.0, Color::new(0.0, 1.0, 0.0, 1.0));
    ground.flags = GROUND;
    for order in [[ground, red], [red, ground]] {
        let [center, _] = center_and_line(&order, &RenderSettings::DEFAULT);
        assert_eq!(center, RED);
    }
}

/// Red pixels of a field of ten by ten squares, side by side, each of side `2 · scale`.
fn red_of_a_field(scale: f32, mode: ShadingMode) -> usize {
    let (_, mut scene, mut renderer) = setup();
    let geometry = scene.add_geometry(&square(), &Point3::origin()).unwrap();
    let step = f64::from(scale) * 2.0;
    let instances = (0..100)
        .map(|i| {
            let at = Point3::new(f64::from(i % 10) * step, f64::from(i / 10) * step, 0.0);
            square_at(at, scale, 0.0, Color::new(1.0, 0.0, 0.0, 1.0))
        })
        .collect();
    let mesh = MeshItem {
        geometry,
        origin: Point3::origin(),
        instances,
    };
    scene
        .update(vec![(ids(1)[0], vec![RenderItem::Mesh(mesh)])])
        .unwrap();
    let settings = RenderSettings {
        mode,
        ..RenderSettings::DEFAULT
    };
    let frame = top_view(Point3::origin(), f64::from(SIZE));
    let image = renderer
        .render_to_image(&mut scene, &frame, SIZE, SIZE, &settings)
        .unwrap();
    (0..SIZE * SIZE)
        .filter(|i| image.pixel(i % SIZE, i / SIZE) == Some(RED))
        .count()
}

#[test]
fn edges_closer_than_the_pixels_leave_a_lit_face_its_color() {
    let lit = ShadingMode::ShadedWithEdges;
    // Sides of 1.4 pixels: edges on every pixel would hide the whole field of 14 by 14.
    assert!(red_of_a_field(0.7, lit) > 150);
    // Sides of 4 pixels keep their edges.
    assert!(red_of_a_field(2.0, lit) < 1400);
    // Edges alone are all a wireframe has.
    assert!(red_of_a_field(0.7, ShadingMode::Wireframe) > 0);
}

/// The three squares of [`populate`] in `mode` with `look`, edges yellow.
fn with_look(mode: ShadingMode, look: Look) -> Image {
    let (_, mut scene, mut renderer) = setup();
    populate(&mut scene);
    let settings = RenderSettings {
        mode,
        look,
        edge_color: Color::new(1.0, 1.0, 0.0, 1.0),
        ..RenderSettings::DEFAULT
    };
    let frame = top_view(Point3::origin(), f64::from(SIZE));
    renderer
        .render_to_image(&mut scene, &frame, SIZE, SIZE, &settings)
        .unwrap()
}

#[test]
fn a_look_adds_edges_to_the_modes_that_have_none() {
    let look = Look {
        edges: true,
        ..Look::DEFAULT
    };
    for mode in [ShadingMode::Shaded, ShadingMode::ConsistentColors] {
        let image = with_look(mode, look);
        assert!(edge_at(&image, [37, 38], 44, YELLOW), "{mode:?}");
        assert_eq!(image.pixel(43, 44), Some(RED), "{mode:?}");
    }
}

#[test]
fn a_look_lets_the_faces_of_colored_modes_show_what_is_behind() {
    let look = |face_opacity| Look {
        face_opacity,
        ..Look::DEFAULT
    };
    for mode in [
        ShadingMode::Shaded,
        ShadingMode::ShadedWithEdges,
        ShadingMode::ConsistentColors,
    ] {
        let half = with_look(mode, look(0.5)).pixel(52, 44).unwrap();
        assert!(half[0] > 100 && half[1] > 100, "{mode:?}: {half:?}");
        let none = with_look(mode, look(0.0)).pixel(52, 44).unwrap();
        assert_eq!(none, BLACK, "{mode:?}: no face is left");
    }
    let hidden_line = with_look(ShadingMode::HiddenLine, look(0.5));
    assert!(
        !edge_at(&hidden_line, [47, 48], 44, GREEN),
        "faces that only hide keep hiding"
    );
}

#[test]
fn contours_follow_what_is_in_front_in_their_width() {
    let look = |contour_px| Look {
        contour_px,
        ..Look::DEFAULT
    };
    let yellow = |image: &Image, y| {
        (0..SIZE)
            .filter(|x| image.pixel(*x, y) == Some(YELLOW))
            .collect::<Vec<_>>()
    };
    // Row 44 crosses A's left edge (column 38), A's right edge in front of B (57) and B's right
    // edge (67); B's left edge is behind A.
    let thin = with_look(ShadingMode::Shaded, look(1.0));
    assert_eq!(yellow(&thin, 44), [38, 57, 67]);
    let thick = with_look(ShadingMode::Shaded, look(5.0));
    assert_eq!(
        yellow(&thick, 44),
        [36, 37, 38, 39, 40, 55, 56, 57, 58, 59, 65, 66, 67, 68, 69]
    );
    let none = with_look(ShadingMode::Wireframe, look(5.0));
    assert!(yellow(&none, 44).is_empty(), "a mode without faces");
}

#[test]
fn contours_leave_out_the_creases_of_a_solid() {
    let (_, mut scene, mut renderer) = setup();
    let cube = scene
        .add_geometry(&support::cube(), &Point3::origin())
        .unwrap();
    let ground = scene.add_geometry(&square(), &Point3::origin()).unwrap();
    let id = ids(2);
    let item = |geometry, instance| {
        vec![RenderItem::Mesh(MeshItem {
            geometry,
            origin: Point3::origin(),
            instances: vec![instance],
        })]
    };
    let below = Point3::new(0.0, 0.0, -0.5);
    scene
        .update(vec![
            (
                id[0],
                item(cube, square_at(Point3::origin(), 1.0, 0.0, Color::WHITE)),
            ),
            (
                id[1],
                item(ground, square_at(below, 9.0, 0.0, Color::WHITE)),
            ),
        ])
        .unwrap();
    let settings = RenderSettings {
        look: Look {
            contour_px: 1.0,
            ..Look::DEFAULT
        },
        edge_color: Color::new(1.0, 0.0, 0.0, 1.0),
        ..RenderSettings::DEFAULT
    };
    for projection in [
        Projection::Orthographic { height: 2.5 },
        Projection::Perspective { vertical_fov: 0.35 },
    ] {
        let frame = ViewFrame::new(
            Point3::new(4.0, 4.0, 4.0),
            Point3::origin(),
            Vector3::z(),
            projection,
            0.1,
            100.0,
        )
        .unwrap();
        let image = renderer
            .render_to_image(&mut scene, &frame, SIZE, SIZE, &settings)
            .unwrap();
        // The corner nearest to the eye, its edge down to the ground and the corner there are on
        // the middle columns: creases only. The top corner at the back stands before the ground.
        let marked: Vec<u32> = (0..SIZE)
            .filter(|y| (45..=50).any(|x| image.pixel(x, *y) == Some(RED)))
            .collect();
        assert!(!marked.is_empty(), "{projection:?}: the top at the back");
        assert!(marked.iter().all(|y| *y < 32), "{projection:?}: {marked:?}");
    }
}
