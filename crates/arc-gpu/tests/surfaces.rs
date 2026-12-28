//! An image that covers the faces of a mesh runs level along each face and up it, however the face
//! is turned, repeats, and takes the light of the face.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "tests fail by panicking; pixel arithmetic on small images"
)]

mod support;

use std::sync::Arc;

use arc_base::Color;
use arc_base::bitmap::Bitmap;
use arc_base::math::{Point3, Vector3};
use arc_geom::view::{Projection, ViewFrame};
use arc_gpu::{ImageItem, MeshInstance, MeshItem, RenderItem};
use arc_mesh::TriMesh;
use support::{ids, render, setup};

/// A wall of 4 by 2 through the origin that runs toward `angle`, seen from its right.
fn wall(angle: f64) -> (TriMesh, ViewFrame) {
    let along = Vector3::new(angle.cos(), angle.sin(), 0.0);
    let out = Vector3::new(angle.sin(), -angle.cos(), 0.0);
    let at = |u: f64, v: f64| Point3::origin() + along * u + Vector3::z() * v;
    let mesh = TriMesh::new(
        vec![at(0.0, 0.0), at(4.0, 0.0), at(4.0, 2.0), at(0.0, 2.0)],
        vec![[0, 1, 2], [0, 2, 3]],
        &arc_base::Limits::DEFAULT,
    )
    .unwrap();
    let target = at(2.0, 1.0);
    let frame = ViewFrame::new(
        target + out * 5.0,
        target,
        Vector3::z(),
        Projection::Orthographic { height: 4.0 },
        0.1,
        100.0,
    )
    .unwrap();
    (mesh, frame)
}

#[test]
fn an_image_covers_faces_level_and_upright_and_repeats() {
    // Red over blue on the left, green over white on the right.
    let pixels = Arc::new(
        Bitmap::new(
            2,
            2,
            vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
            ],
        )
        .unwrap(),
    );
    for angle in [0.0, 0.7, 2.5] {
        let (mesh, frame) = wall(angle);
        let (_, mut scene, mut renderer) = setup();
        let geometry = scene.add_geometry(&mesh, &Point3::origin()).unwrap();
        let item = ImageItem {
            mesh: MeshItem {
                origin: Point3::origin(),
                geometry,
                instances: vec![MeshInstance::new(Color::new(0.5, 0.5, 0.5, 1.0))],
            },
            pixels: Arc::clone(&pixels),
            // One image is 2 wide and 2 high, its lower edge on the lower edge of the wall.
            place: [[0.5, 0.0, 0.0], [0.0, -0.5, 1.0]],
        };
        scene
            .update(vec![(ids(1)[0], vec![RenderItem::Surface(item)])])
            .unwrap();
        // 64 pixels per unit; the wall is seen from x 0 to 256 and y 64 to 192.
        let image = render(&mut renderer, &mut scene, &frame, 256);
        let strong = |x: u32, y: u32| image.pixel(x, y).unwrap().map(|v| v > 128);
        for repeat in [0, 128] {
            let what = format!("angle {angle}, repeat {repeat}");
            assert_eq!(
                strong(repeat + 32, 96),
                [true, false, false, true],
                "{what}"
            );
            assert_eq!(
                strong(repeat + 96, 96),
                [false, true, false, true],
                "{what}"
            );
            assert_eq!(
                strong(repeat + 32, 160),
                [false, false, true, true],
                "{what}"
            );
            assert_eq!(strong(repeat + 96, 160), [true, true, true, true], "{what}");
        }
    }
}
