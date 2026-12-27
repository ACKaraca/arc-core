//! CORE-GPU-008: lines and dots that lie on a mesh are not hidden by its faces, and the depth of
//! a line continues to the corners of its quad.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "tests fail by panicking; pixel arithmetic on small images"
)]

mod support;

use arc_base::math::{Point3, Vector3};
use arc_base::{Color, Limits};
use arc_geom::view::{Projection, ViewFrame};
use arc_gpu::{
    Image, LineItem, LinePath, LineStyle, LineWidth, MeshInstance, MeshItem, RenderItem,
};
use arc_mesh::TriMesh;
use support::{ids, render, setup};

const SIZE: u32 = 256;
const SIDES: u32 = 24;
const BLUE: Color = Color::new(0.0, 0.0, 1.0, 1.0);

/// The ring vertex `i` of the cylinder of radius 1 at height `z`.
fn rim(i: u32, z: f64) -> Point3 {
    let angle = std::f64::consts::TAU * f64::from(i % SIDES) / f64::from(SIDES);
    Point3::new(angle.cos(), angle.sin(), z)
}

/// The closed cylinder between z = -1 and z = 1.
fn cylinder() -> TriMesh {
    let mut positions: Vec<Point3> = (0..SIDES).map(|i| rim(i, -1.0)).collect();
    positions.extend((0..SIDES).map(|i| rim(i, 1.0)));
    let mut triangles = Vec::new();
    for i in 0..SIDES {
        let j = (i + 1) % SIDES;
        triangles.push([i, j, SIDES + j]);
        triangles.push([i, SIDES + j, SIDES + i]);
        if i > 0 && j > 0 {
            triangles.push([0, j, i]);
            triangles.push([SIDES, SIDES + i, SIDES + j]);
        }
    }
    TriMesh::new(positions, triangles, &Limits::DEFAULT).unwrap()
}

fn view(eye: Point3, projection: Projection) -> ViewFrame {
    ViewFrame::new(eye, Point3::origin(), Vector3::z(), projection, 0.1, 100.0).unwrap()
}

/// Draws white `paths`, over the blue faces of `mesh` when there is one.
fn draw(
    frame: &ViewFrame,
    mesh: Option<&TriMesh>,
    paths: &[Vec<Point3>],
    style: LineStyle,
) -> Image {
    let (_, mut scene, mut renderer) = setup();
    let mut items = vec![RenderItem::Lines(LineItem {
        origin: Point3::origin(),
        paths: paths
            .iter()
            .map(|points| LinePath {
                points: points
                    .iter()
                    .map(|p| [p.x as f32, p.y as f32, p.z as f32])
                    .collect(),
                closed: false,
            })
            .collect(),
        style,
        color: Color::WHITE,
    })];
    if let Some(mesh) = mesh {
        let geometry = scene.add_geometry(mesh, &Point3::origin()).unwrap();
        items.push(RenderItem::Mesh(MeshItem {
            geometry,
            origin: Point3::origin(),
            instances: vec![MeshInstance::new(BLUE)],
        }));
    }
    scene.update(vec![(ids(1)[0], items)]).unwrap();
    render(&mut renderer, &mut scene, frame, SIZE)
}

/// How many pixels the lines have, and how many of those have no line pixel left within `reach`
/// pixels under the faces. The faces are pure blue, so the red channel is the lines alone. A face
/// seen almost edge on may cut one side of a line on it; that leaves no gap in the line.
fn gaps(free: &Image, covered: &Image, reach: u32) -> (usize, usize) {
    let drawn = |image: &Image, x: u32, y: u32| image.pixel(x, y).is_some_and(|p| p[0] > 90);
    let lines: Vec<(u32, u32)> = (0..SIZE)
        .flat_map(|y| (0..SIZE).map(move |x| (x, y)))
        .filter(|(x, y)| drawn(free, *x, *y))
        .collect();
    let gap = |(x, y): &&(u32, u32)| {
        !(y.saturating_sub(reach)..=y + reach)
            .any(|v| (x.saturating_sub(reach)..=x + reach).any(|u| drawn(covered, u, v)))
    };
    (lines.len(), lines.iter().filter(gap).count())
}

fn on_faces(width: f32) -> LineStyle {
    LineStyle {
        on_faces: true,
        ..LineStyle::round(LineWidth::Screen(width))
    }
}

#[test]
fn the_edges_of_a_cylinder_are_drawn_over_its_faces_without_gaps() {
    let mesh = cylinder();
    let eye = Point3::new(4.0, 1.0, 4.0);
    for projection in [
        Projection::Perspective { vertical_fov: 0.6 },
        Projection::Orthographic { height: 3.6 },
    ] {
        let frame = view(eye, projection);
        // A side faces the eye when the eye (or its direction) is in front of it.
        let reach = match projection {
            Projection::Perspective { .. } => 1.0,
            Projection::Orthographic { .. } => 0.0,
        };
        let faces_eye = |i: u32| {
            let middle = (rim(i, 0.0).coords + rim(i + 1, 0.0).coords) / 2.0;
            middle.normalize().dot(&(eye.coords - middle * reach)) > 0.0
        };
        let mut seen: Vec<Vec<Point3>> = Vec::new();
        let mut unseen: Vec<Vec<Point3>> = Vec::new();
        for i in 0..SIDES {
            seen.push(vec![rim(i, 1.0), rim(i + 1, 1.0)]);
            if faces_eye(i) {
                seen.push(vec![rim(i, -1.0), rim(i + 1, -1.0)]);
            }
            match (faces_eye(i), faces_eye(i + SIDES - 1)) {
                (true, true) => seen.push(vec![rim(i, -1.0), rim(i, 1.0)]),
                // Below the top edge, which the line comes close to.
                (false, false) => unseen.push(vec![rim(i, -0.9), rim(i, 0.5)]),
                _ => {}
            }
        }
        for width in [1.0, 2.0] {
            let style = on_faces(width);
            let free = draw(&frame, None, &seen, style);
            let (drawn, lost) = gaps(&free, &draw(&frame, Some(&mesh), &seen, style), 1);
            assert!(drawn > 1000, "{drawn} line pixels");
            assert_eq!(lost, 0, "{projection:?}, width {width}: of {drawn} pixels");
        }

        // The allowance does not show the far side.
        let style = on_faces(1.0);
        let free = draw(&frame, None, &unseen, style);
        let (drawn, lost) = gaps(&free, &draw(&frame, Some(&mesh), &unseen, style), 0);
        assert!(drawn > 100, "{drawn} pixels of the far side");
        assert_eq!(lost, drawn, "{projection:?}: the far side shows");
    }
}

/// A plane that rises toward the eye of `top_view` at 45 degrees: z = y.
fn slope() -> TriMesh {
    let p = |x: f64, y: f64| Point3::new(x, y, y);
    TriMesh::new(
        vec![p(-3.0, -3.0), p(3.0, -3.0), p(3.0, 3.0), p(-3.0, 3.0)],
        vec![[0, 1, 2], [0, 2, 3]],
        &Limits::DEFAULT,
    )
    .unwrap()
}

#[test]
fn the_depth_of_a_line_continues_to_the_corners_of_its_quad() {
    // A wide line just above the slope, without the allowance: only a depth that follows the
    // slope keeps both ends in front.
    let frame = support::top_view(Point3::origin(), 4.0);
    let line = [vec![
        Point3::new(0.0, -0.8, -0.77),
        Point3::new(0.0, 0.8, 0.83),
    ]];
    let style = LineStyle::round(LineWidth::Screen(16.0));
    let free = draw(&frame, None, &line, style);
    let (drawn, lost) = gaps(&free, &draw(&frame, Some(&slope()), &line, style), 0);
    assert!(drawn > 1000, "{drawn} line pixels");
    assert_eq!(lost, 0, "of {drawn} pixels");
}

#[test]
fn a_dot_on_a_slope_is_whole_only_with_the_allowance() {
    let frame = support::top_view(Point3::origin(), 4.0);
    let dot = [vec![Point3::new(0.5, 0.5, 0.5)]];
    let style = on_faces(8.0);
    let free = draw(&frame, None, &dot, style);
    let lost = |style| gaps(&free, &draw(&frame, Some(&slope()), &dot, style), 0).1;
    assert_eq!(lost(style), 0);
    assert!(lost(LineStyle::round(style.width)) > 10);
}
