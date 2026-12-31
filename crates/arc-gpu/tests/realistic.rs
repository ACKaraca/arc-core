//! Realistic light (CORE-GPU-015, subset): the finish of an instance changes what a face shows in
//! [`ShadingMode::Realistic`] and nothing in the other modes.

#![allow(clippy::unwrap_used, clippy::panic, reason = "tests fail by panicking")]
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "helpers of a small image"
)]

mod support;

use arc_base::Color;
use arc_base::math::{Point3, Vector3};
use arc_geom::view::{Projection, ViewFrame};
use arc_gpu::{
    Finish, Light, Look, MeshInstance, MeshItem, RenderItem, RenderSettings, ShadingMode,
};
use support::{cube, ids, setup, top_view};

/// The center of the top of a gray cube of `finish`, seen from above with the sun at `toward`.
fn center(finish: Finish, mode: ShadingMode, toward: [f32; 3], alpha: f32) -> [u8; 4] {
    let (_, mut scene, mut renderer) = setup();
    let geometry = scene.add_geometry(&cube(), &Point3::origin()).unwrap();
    let mut instance = MeshInstance::new(Color::new(0.4, 0.4, 0.4, alpha));
    instance.finish = finish;
    let item = MeshItem {
        geometry,
        origin: Point3::origin(),
        instances: vec![instance],
    };
    scene
        .update(vec![(ids(1)[0], vec![RenderItem::Mesh(item)])])
        .unwrap();
    let settings = RenderSettings {
        mode,
        look: Look {
            light: Light {
                toward,
                ..Light::DEFAULT
            },
            ..Look::DEFAULT
        },
        ..RenderSettings::default()
    };
    renderer
        .render_to_image(
            &mut scene,
            &top_view(Point3::origin(), 2.0),
            64,
            64,
            &settings,
        )
        .unwrap()
        .pixel(32, 32)
        .unwrap()
}

#[test]
fn metal_plaster_smooth_rough_and_glass_differ() {
    let plaster = Finish::DEFAULT;
    let metal = Finish {
        metallic: 1.0,
        roughness: 0.3,
        ..plaster
    };
    let polished = Finish {
        roughness: 0.1,
        ..plaster
    };
    // The sun straight above mirrors into the eye.
    let real = |finish, alpha| center(finish, ShadingMode::Realistic, [0.0, 0.0, 1.0], alpha);
    assert_ne!(real(metal, 1.0), real(plaster, 1.0));
    assert!(real(polished, 1.0)[0] > real(plaster, 1.0)[0]);
    assert!(
        real(plaster, 0.2)[0] < real(plaster, 1.0)[0],
        "glass lets the dark pass"
    );
    let glow = Finish {
        emission: 1.0,
        ..plaster
    };
    assert!(real(glow, 1.0)[0] > real(plaster, 1.0)[0]);
}

#[test]
fn the_other_modes_ignore_the_finish() {
    let odd = Finish {
        roughness: 0.0,
        metallic: 1.0,
        bump: 1.0,
        emission: 1.0,
    };
    for mode in ShadingMode::ALL {
        if mode != ShadingMode::Realistic {
            let toward = Light::DEFAULT.toward;
            assert_eq!(
                center(odd, mode, toward, 1.0),
                center(Finish::DEFAULT, mode, toward, 1.0),
                "{mode:?}"
            );
        }
    }
}

#[test]
fn a_transparent_face_elsewhere_leaves_no_holes_in_the_opaque_ones() {
    let (_, mut scene, mut renderer) = setup();
    let geometry = scene.add_geometry(&cube(), &Point3::origin()).unwrap();
    let item = |x: f64, size: f32, alpha: f32| {
        let mut instance = MeshInstance::new(Color::new(1.0, 1.0, 1.0, alpha));
        instance.transform[0][0] = size;
        instance.transform[1][1] = size;
        vec![RenderItem::Mesh(MeshItem {
            geometry,
            origin: Point3::new(x, 0.0, 0.0),
            instances: vec![instance],
        })]
    };
    let [a, b] = [ids(2)[0], ids(2)[1]];
    scene
        .update(vec![(a, item(0.0, 8.0, 1.0)), (b, item(20.0, 1.0, 0.5))])
        .unwrap();
    let eye = Point3::new(1.0, -5.0, 4.0);
    let projection = Projection::Perspective { vertical_fov: 0.5 };
    let frame =
        ViewFrame::new(eye, Point3::origin(), Vector3::z(), projection, 0.1, 100.0).unwrap();
    for mode in [ShadingMode::Shaded, ShadingMode::Realistic] {
        let settings = RenderSettings {
            mode,
            ..RenderSettings::default()
        };
        let image = renderer
            .render_to_image(&mut scene, &frame, 256, 256, &settings)
            .unwrap();
        let holes = (64..192)
            .flat_map(|y| (64..192).map(move |x| (x, y)))
            .filter(|(x, y)| image.pixel(*x, *y).unwrap()[..3] == [0, 0, 0])
            .count();
        assert_eq!(holes, 0, "{mode:?}");
    }
}
