//! Raster images and wipeouts: the clip boundary counts pixels from the top edge, and an image keeps
//! its file through its definition.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test code"
)]

mod support;

use arc_base::math::Point2;
use arc_doc::Value;
use arc_draft::image::{IMAGE, Placed, field};
use arc_draft::types::WIPEOUT;
use arc_io_dxf::model::{Dictionary, DictionaryEntry, Image};
use arc_io_dxf::{Drawing, Entity, EntityKind, Group, Handle, Object, ObjectKind, PreservedRecord};
use support::{Env, bytes, drawing, with_handle};

fn dictionary(handle: u64, owner: u64, entries: &[(&str, u64)]) -> Object {
    let entries = entries.iter().map(|(name, handle)| DictionaryEntry {
        name: (*name).to_owned(),
        handle: Handle(*handle),
        hard_owner: true,
    });
    let mut o = Object::new(ObjectKind::Dictionary(Dictionary {
        entries: entries.collect(),
        ..Dictionary::default()
    }));
    o.head.handle = Some(Handle(handle));
    o.head.owner = Some(Handle(owner));
    o
}

fn record(kind: &str, handle: &str, groups: Vec<Group>) -> Object {
    let mut all = vec![Group::text(5, handle), Group::text(330, "A1")];
    all.extend(groups);
    Object::new(ObjectKind::Preserved(PreservedRecord {
        kind: kind.to_owned(),
        groups: all,
    }))
}

/// An image of 40 x 20 pixels, 80 x 40 large, with its lower left corner at (10, 5). The clip is a
/// triangle over its top left corner. The frames are off.
fn file() -> Drawing {
    let image = Image {
        insert: [10.0, 5.0, 0.0],
        u_vector: [2.0, 0.0, 0.0],
        v_vector: [0.0, 2.0, 0.0],
        size: [40.0, 20.0],
        definition: Some(Handle(0xA2)),
        display: Some(15),
        clipping: Some(1),
        brightness: Some(60),
        contrast: Some(40),
        fade: Some(10),
        reactor: Some(Handle(0xA3)),
        clip_type: Some(2),
        clip_vertices: vec![[-0.5, -0.5], [9.5, -0.5], [-0.5, 4.5], [-0.5, -0.5]],
        ..Image::default()
    };
    let wipeout = Image {
        u_vector: [10.0, 0.0, 0.0],
        v_vector: [0.0, 10.0, 0.0],
        size: [1.0, 1.0],
        clip_type: Some(2),
        clip_vertices: vec![[-0.5, -0.5], [0.5, -0.5], [-0.5, 0.5], [-0.5, -0.5]],
        ..Image::default()
    };
    let mut d = drawing(
        vec![
            with_handle(Entity::new(EntityKind::Image(image)), 0xB0),
            with_handle(Entity::new(EntityKind::Wipeout(wipeout)), 0xB1),
        ],
        Some(4),
    );
    d.objects = vec![
        dictionary(
            0xC,
            0,
            &[("ACAD_IMAGE_DICT", 0xA1), ("ACAD_IMAGE_VARS", 0xA4)],
        ),
        dictionary(0xA1, 0xC, &[("plan", 0xA2)]),
        record("IMAGEDEF", "A2", vec![Group::text(1, "scans\\plan.png")]),
        record("IMAGEDEF_REACTOR", "A3", vec![]),
        record("RASTERVARIABLES", "A4", vec![Group::int(70, 0)]),
    ];
    d
}

fn sorted(mut points: Vec<[i64; 2]>) -> Vec<[i64; 2]> {
    points.sort_unstable();
    points
}

#[expect(clippy::cast_possible_truncation, reason = "small whole numbers")]
fn rounded(p: Point2) -> [i64; 2] {
    [p.x.round() as i64, p.y.round() as i64]
}

fn check(env: &Env) {
    let snapshot = env.snapshot();
    let mut images = snapshot.iter_type(IMAGE).unwrap();
    let (_, object) = images.next().unwrap();
    assert!(images.next().is_none());
    let placed = Placed::from_values(&object.values).unwrap();
    assert_eq!(placed.path, "scans\\plan.png");
    assert_eq!(rounded(placed.position), [10, 5]);
    assert_eq!(rounded(Point2::from(placed.width)), [80, 0]);
    assert_eq!(rounded(Point2::from(placed.height)), [0, 40]);
    let vertices = placed.boundary.vertices();
    assert_eq!(
        sorted(vertices.iter().map(|v| rounded(v.point)).collect()),
        [[10, 35], [10, 45], [30, 45]]
    );
    let adjust = placed.adjust;
    assert_eq!(
        (adjust.brightness, adjust.contrast, adjust.fade),
        (60, 40, 10)
    );
    assert!(adjust.transparent);
    let value = |index: usize| object.values[index].clone();
    assert_eq!(value(field::FRAME), Some(Value::Bool(false)));
    assert_eq!(value(field::PIXEL_WIDTH), Some(Value::I64(40)));
    assert_eq!(value(field::PIXEL_HEIGHT), Some(Value::I64(20)));

    let (_, wipeout) = snapshot.iter_type(WIPEOUT).unwrap().next().unwrap();
    let Some(Value::Geometry(bytes)) = &wipeout.values[arc_draft::types::entity::KIND] else {
        panic!("no boundary");
    };
    let shape: arc_geom::Polyline2 =
        arc_geom::encoding::GeomCodec::decode(&bytes.0, &arc_base::Limits::DEFAULT).unwrap();
    assert_eq!(
        sorted(shape.vertices().iter().map(|v| rounded(v.point)).collect()),
        [[0, 0], [0, 10], [10, 10]]
    );
}

#[test]
fn an_image_and_a_wipeout_come_back_as_they_were() {
    let mut env = Env::new();
    let space = env.space("model", "millimeter");
    let path = env.write("in.dxf", &bytes(&file()));
    env.import(&path, space).unwrap();
    check(&env);

    let written = env.exported(space);
    let count = |kind: &str| {
        let kinds = written.objects.iter().map(|o| o.kind.type_name());
        kinds.filter(|k| *k == kind).count()
    };
    for kind in ["IMAGEDEF", "IMAGEDEF_REACTOR", "RASTERVARIABLES"] {
        assert_eq!(count(kind), 1, "{kind}");
        assert!(written.classes.iter().any(|c| c.dxf_name == kind));
    }
    // The reactor names the image, and the image names the definition.
    let image = &written.entities[0];
    let EntityKind::Image(data) = &image.kind else {
        panic!("{image:?}");
    };
    let holds = |kind: &str, handle: Option<Handle>, code: i16, value: Option<Handle>| {
        written.objects.iter().any(|o| match &o.kind {
            ObjectKind::Preserved(r) => {
                r.kind == kind
                    && r.handle() == handle
                    && r.groups
                        .iter()
                        .any(|g| g.code == code && g.as_handle() == value)
            }
            _ => false,
        })
    };
    assert!(holds("IMAGEDEF", data.definition, 330, data.reactor));
    assert!(holds(
        "IMAGEDEF_REACTOR",
        data.reactor,
        330,
        image.head.handle
    ));

    let mut again = Env::new();
    let space = again.space("model", "millimeter");
    let path = again.write("out.dxf", &bytes(&written));
    again.import(&path, space).unwrap();
    check(&again);
}

#[test]
fn an_image_without_its_definition_is_reported() {
    let mut d = file();
    d.objects.clear();
    let plan = arc_draft_dxf::plan(&d, &arc_draft_dxf::ImportOptions::default());
    let kinds = plan.report.items.iter().map(|i| i.record_kind.as_deref());
    assert!(kinds.into_iter().any(|k| k == Some("IMAGE")));
}
