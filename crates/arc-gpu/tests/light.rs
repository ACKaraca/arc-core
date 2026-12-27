//! The light of a view (CORE-GPU-015, subset): cast shadows, sun and sky, darker corners and
//! fading with depth.

#![allow(clippy::unwrap_used, clippy::panic, reason = "tests fail by panicking")]
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "pixel positions of a small image"
)]

mod support;

use arc_base::math::{Point3, Vector3};
use arc_base::{Color, ObjectId};
use arc_geom::view::{Projection, ViewFrame};
use arc_gpu::{
    Corners, DisplayOverrides, Fade, FrameExtras, Image, Light, Look, MeshInstance, MeshItem,
    OverrideStyle, RenderItem, RenderSettings, Renderer, Scene, Section, SectionPlane, ShadingMode,
    SunLight,
};
use support::{cube, ids, linear, setup, top_view};

const SIZE: u32 = 96;

/// A unit cube on a floor 8 units wide, both white, around `center`.
fn cube_on_floor(scene: &mut Scene, center: Point3) -> [ObjectId; 2] {
    let geometry = scene.add_geometry(&cube(), &Point3::origin()).unwrap();
    let mut floor = MeshInstance::new(Color::WHITE);
    floor.transform[0][0] = 8.0;
    floor.transform[1][1] = 8.0;
    floor.transform[2][2] = 0.1;
    let item = |origin, instance| {
        vec![RenderItem::Mesh(MeshItem {
            geometry,
            origin,
            instances: vec![instance],
        })]
    };
    let [a, b] = [ids(2)[0], ids(2)[1]];
    scene
        .update(vec![
            (a, item(center, MeshInstance::new(Color::WHITE))),
            (b, item(center - Vector3::new(0.0, 0.0, 0.55), floor)),
        ])
        .unwrap();
    [a, b]
}

fn shadows() -> Light {
    Light {
        toward: [-1.0, 0.0, 1.0],
        shadows: 1.0,
        ..Light::DEFAULT
    }
}

fn draw(
    (scene, renderer): (&mut Scene, &mut Renderer),
    frame: &ViewFrame,
    light: Light,
    extras: &FrameExtras<'_>,
) -> Image {
    let settings = RenderSettings {
        look: Look {
            light,
            ..Look::DEFAULT
        },
        ..RenderSettings::default()
    };
    renderer
        .render_with(scene, frame, SIZE, SIZE, &settings, extras)
        .unwrap()
}

/// The light at `(x, y)` in model units from the center of a view 6 units high from above.
fn at(image: &Image, x: f64, y: f64) -> f64 {
    let pixel = |v: f64| {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a place in a small image"
        )]
        let p = (48.0 + v * 16.0) as u32;
        p
    };
    linear(image.pixel(pixel(x), pixel(-y)).unwrap()[0])
}

#[test]
fn a_solid_casts_its_shadow_away_from_the_sun_also_far_from_the_origin() {
    for center in [Point3::origin(), Point3::new(4.5e5, 4.4e6, 120.0)] {
        let (_, mut scene, mut renderer) = setup();
        cube_on_floor(&mut scene, center);
        let frame = top_view(center, 6.0);
        let extras = FrameExtras::default();
        let image = draw((&mut scene, &mut renderer), &frame, shadows(), &extras);
        // The sun stands 45 degrees high in the west: the shadow is one unit long to the east.
        let (lit, dark) = (at(&image, -1.5, 0.0), at(&image, 1.0, 0.0));
        assert!((lit - 1.0).abs() < 0.02, "{lit}");
        assert!((dark - 0.45).abs() < 0.02, "{dark}");
        for (x, y) in [(1.7, 0.0), (1.0, 0.7), (1.0, -0.7), (0.0, 0.0), (0.0, 0.7)] {
            assert!(at(&image, x, y) > 0.97, "{center:?}: {x} {y}");
        }
        // Without shadows nothing changes.
        let plain = draw((&mut scene, &mut renderer), &frame, Light::DEFAULT, &extras);
        assert!(at(&plain, 1.0, 0.0) > 0.98);
    }
}

#[test]
fn shadows_follow_the_sun_the_scene_the_section_and_the_overrides_but_not_the_camera() {
    let (_, mut scene, mut renderer) = setup();
    let [solid, _] = cube_on_floor(&mut scene, Point3::origin());
    let frame = top_view(Point3::origin(), 6.0);
    let none = FrameExtras::default();
    let mut look = |light, extras: &FrameExtras<'_>, frame: &ViewFrame| {
        draw((&mut scene, &mut renderer), frame, light, extras)
    };
    assert!(at(&look(shadows(), &none, &frame), 1.0, 0.0) < 0.5);
    // Another place of the camera, the same shadow.
    let moved = top_view(Point3::new(1.0, 0.0, 0.0), 6.0);
    let image = look(shadows(), &none, &moved);
    assert!(at(&image, 0.0, 0.0) < 0.5 && at(&image, 1.0, 0.0) > 0.97);
    // The sun in the east.
    let east = Light {
        toward: [1.0, 0.0, 1.0],
        ..shadows()
    };
    let image = look(east, &none, &frame);
    assert!(at(&image, -1.0, 0.0) < 0.5 && at(&image, 1.0, 0.0) > 0.97);
    // What a section takes away, and what is hidden or seen through, casts none.
    let section = Section {
        planes: vec![SectionPlane {
            point: Point3::new(0.0, 0.0, -0.45),
            normal: Vector3::new(0.0, 0.0, 1.0),
        }],
        ..Section::default()
    };
    let cut = FrameExtras {
        section: Some(&section),
        ..none
    };
    assert!(at(&look(shadows(), &cut, &frame), 1.0, 0.0) > 0.97);
    for style in [
        OverrideStyle::hidden(),
        OverrideStyle::ghost(),
        OverrideStyle::transparent(0.5),
    ] {
        let overrides = DisplayOverrides {
            objects: vec![(solid, style)],
            ..DisplayOverrides::default()
        };
        let extras = FrameExtras {
            overrides: Some(&overrides),
            ..none
        };
        assert!(
            at(&look(shadows(), &extras, &frame), 1.0, 0.0) > 0.97,
            "{style:?}"
        );
    }
    assert!(at(&look(shadows(), &none, &frame), 1.0, 0.0) < 0.5);
    scene.update(vec![(solid, Vec::new())]).unwrap();
    let image = draw((&mut scene, &mut renderer), &frame, shadows(), &none);
    assert!(at(&image, 1.0, 0.0) > 0.97);
}

#[test]
fn sun_and_sky_have_strengths_of_their_own() {
    let (_, mut scene, mut renderer) = setup();
    cube_on_floor(&mut scene, Point3::origin());
    let frame = top_view(Point3::origin(), 6.0);
    let mut light = |sun, sky| {
        let light = Light {
            sunlight: Some(SunLight { sun, sky }),
            ..shadows()
        };
        let image = draw(
            (&mut scene, &mut renderer),
            &frame,
            light,
            &FrameExtras::default(),
        );
        (at(&image, -1.5, 0.0), at(&image, 1.0, 0.0))
    };
    let (lit, dark) = light(1.0, 1.0);
    assert!(lit > dark + 0.3, "{lit} {dark}");
    let (lit, sky_only) = light(0.0, 1.0);
    assert!((lit - sky_only).abs() < 0.02 && (sky_only - dark).abs() < 0.02);
    let (lit, dark) = light(1.0, 0.0);
    assert!(lit > 0.4 && dark < 0.01, "{lit} {dark}");
}

#[test]
fn corners_are_darker_than_open_places() {
    let (_, mut scene, mut renderer) = setup();
    cube_on_floor(&mut scene, Point3::origin());
    let light = Light {
        corners: Corners {
            strength: 1.0,
            radius: 0.5,
        },
        ..Light::DEFAULT
    };
    // The floor beside the cube seen at a slant, with and without perspective.
    for projection in [
        Projection::Orthographic { height: 6.0 },
        Projection::Perspective { vertical_fov: 0.6 },
    ] {
        let frame = ViewFrame::new(
            Point3::new(0.0, -7.0, 7.0),
            Point3::origin(),
            Vector3::z(),
            projection,
            0.1,
            100.0,
        )
        .unwrap();
        let extras = FrameExtras::default();
        let plain = draw((&mut scene, &mut renderer), &frame, Light::DEFAULT, &extras);
        let dark = draw((&mut scene, &mut renderer), &frame, light, &extras);
        // The mean of a few pixels, as the pattern differs from pixel to pixel.
        let mean = |image: &Image, rows: std::ops::Range<u32>| {
            let cells = rows.flat_map(|y| (44..52).map(move |x| (x, y)));
            let light: Vec<f64> = cells
                .map(|(x, y)| linear(image.pixel(x, y).unwrap()[0]))
                .collect();
            let count = u32::try_from(light.len()).unwrap();
            light.iter().sum::<f64>() / f64::from(count)
        };
        // Rows of the floor at the foot of the cube, not where the dark ends: there a part of a
        // pixel decides, which differs between adapters. And rows far down the floor.
        let foot = mean(&dark, 59..62) / mean(&plain, 59..62);
        let open = mean(&dark, 78..84) / mean(&plain, 78..84);
        assert!(foot < 0.92, "{projection:?}: {foot}");
        assert!(open > 0.97, "{projection:?}: {open}");
    }
}

#[test]
fn far_parts_fade_to_the_background_between_start_and_end() {
    let (_, mut scene, mut renderer) = setup();
    cube_on_floor(&mut scene, Point3::origin());
    let frame = top_view(Point3::origin(), 6.0);
    let mut fade = |fade| {
        let light = Light {
            fade,
            ..Light::DEFAULT
        };
        let image = draw(
            (&mut scene, &mut renderer),
            &frame,
            light,
            &FrameExtras::default(),
        );
        (at(&image, 0.0, 0.0), at(&image, 2.0, 0.0))
    };
    let half = Fade {
        start: 0.0,
        end: 1.0,
        strength: 0.0,
    };
    let (top, floor) = fade(half);
    assert!(top > 0.97 && floor > 0.97);
    // The bounds are those of the spheres around both, so the parts lie near the middle.
    let (top, floor) = fade(Fade {
        strength: 1.0,
        ..half
    });
    assert!(top > floor + 0.05, "{top} {floor}");
    let (top, floor) = fade(Fade {
        start: 0.0,
        end: 0.1,
        strength: 0.6,
    });
    assert!((top - 0.4).abs() < 0.02 && (floor - 0.4).abs() < 0.02);
}

#[test]
fn a_light_out_of_range_is_refused_and_a_wireframe_ignores_it() {
    let (_, mut scene, mut renderer) = setup();
    cube_on_floor(&mut scene, Point3::origin());
    let frame = top_view(Point3::origin(), 6.0);
    let mut render = |mode, light| {
        let settings = RenderSettings {
            mode,
            look: Look {
                light,
                ..Look::DEFAULT
            },
            ..RenderSettings::default()
        };
        renderer.render_to_image(&mut scene, &frame, SIZE, SIZE, &settings)
    };
    for bad in [
        Light {
            toward: [0.0; 3],
            ..Light::DEFAULT
        },
        Light {
            shadows: 1.5,
            ..Light::DEFAULT
        },
        Light {
            corners: Corners {
                strength: 1.0,
                radius: 0.0,
            },
            ..Light::DEFAULT
        },
    ] {
        let error = render(ShadingMode::Shaded, bad).unwrap_err();
        assert_eq!(error.code(), "gpu.settings.invalid");
    }
    assert_eq!(
        render(ShadingMode::Wireframe, shadows()).unwrap(),
        render(ShadingMode::Wireframe, Light::DEFAULT).unwrap()
    );
}
