//! Layouts and sheet viewports through import and export: settings, sheet entities, the mapping
//! of the view, clips, frozen layers, names, undo, and the files whose sheets are not imported.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::float_cmp,
    reason = "test code"
)]

mod support;

use arc_base::ObjectId;
use arc_base::math::Point2;
use arc_doc::Value as DocValue;
use arc_draft::layout::{LAYOUT, VIEWPORT, settings, viewport};
use arc_draft::types::{BLOCK_REF, SPACE, entity, table};
use arc_io_dxf::model::{
    BlockRecord, Head, Insert, Layout, LwPolyline, LwVertex, Table, TableEntry, Viewport,
};
use arc_io_dxf::{Drawing, Entity, EntityKind, Group, Handle, Object, ObjectKind, ReadOptions};
use serde_json::{Value, json};
use support::{Env, block, bytes, drawing, layer_entry, line, with_handle};

fn record(name: &str, handle: u64, units: i16) -> TableEntry<BlockRecord> {
    TableEntry {
        head: Head {
            handle: Some(Handle(handle)),
            ..Head::default()
        },
        name: name.to_owned(),
        flags: units,
        ..TableEntry::default()
    }
}

fn on_sheet(mut e: Entity, handle: u64, owner: u64) -> Entity {
    e = with_handle(e, handle);
    e.head.owner = Some(Handle(owner));
    e.props.paper_space = true;
    e
}

fn layout(name: &str, tab: i16, handle: u64, record: u64, settings: Vec<Group>) -> Object {
    let mut o = Object::new(ObjectKind::Layout(Layout {
        plot_settings: settings,
        name: name.to_owned(),
        flags: 1,
        tab_order: tab,
        block_record: Some(Handle(record)),
        viewport: None,
    }));
    o.head.handle = Some(Handle(handle));
    o
}

/// An A3 sheet turned a quarter on its paper, plotted 1:1 by a named printer.
fn a3() -> Vec<Group> {
    vec![
        Group::text(1, "Office"),
        Group::text(2, "Plotter 7"),
        Group::text(4, "A3"),
        Group::double(40, 5.0),
        Group::double(41, 6.0),
        Group::double(42, 7.0),
        Group::double(43, 8.0),
        Group::double(44, 297.0),
        Group::double(45, 420.0),
        Group::double(46, 1.0),
        Group::double(47, 2.0),
        Group::double(142, 1.0),
        Group::double(143, 1.0),
        Group::int(70, 688),
        Group::int(72, 1),
        Group::int(73, 1),
        Group::int(74, 5),
        Group::text(7, "mono.ctb"),
    ]
}

fn view(id: i16, center: [f64; 3], size: [f64; 2]) -> Viewport {
    Viewport {
        center,
        width: size[0],
        height: size[1],
        status: Some(id),
        id: Some(id),
        view_center: Some([0.0, 0.0]),
        view_direction: Some([0.0, 0.0, 1.0]),
        view_target: Some([0.0; 3]),
        view_height: Some(size[1]),
        flags: Some(0x8000),
        ..Viewport::default()
    }
}

/// A drawing in meters with two sheets. The active one has a 1:50 viewport with a frozen layer
/// and a clip boundary, a line and a title block; the other a turned, locked viewport.
fn fixture() -> Drawing {
    let mut d = drawing(vec![line([0.0; 3], [10.0, 0.0, 0.0])], Some(6));
    let mut walls = layer_entry("WALLS", 1);
    walls.head.handle = Some(Handle(0x11));
    d.tables.layers = Some(Table {
        entries: vec![layer_entry("0", 7), walls],
        ..Table::default()
    });
    d.tables.block_records = Some(Table {
        entries: vec![
            record("*Model_Space", 0x20, 0),
            record("*Paper_Space", 0x21, 0),
            record("*Paper_Space0", 0x22, 0),
            record("TITLE", 0x23, 6),
        ],
        ..Table::default()
    });
    let mut clipped = Entity::new(EntityKind::Viewport(Viewport {
        view_center: Some([4.0, 3.0]),
        view_height: Some(10.0),
        flags: Some(0x8000 | 0x1_0000),
        frozen_layers: vec![Handle(0x11)],
        ..view(2, [200.0, 150.0, 0.0], [300.0, 200.0])
    }));
    clipped.extras.push(Group::text(340, "33"));
    let clip = Entity::new(EntityKind::LwPolyline(LwPolyline {
        flags: 1,
        vertices: [[100.0, 100.0], [300.0, 100.0], [200.0, 200.0]]
            .map(|location| LwVertex {
                location,
                ..LwVertex::default()
            })
            .to_vec(),
        ..LwPolyline::default()
    }));
    let title = Entity::new(EntityKind::Insert(Insert {
        block: "TITLE".to_owned(),
        insert: [5.0, 5.0, 0.0],
        ..Insert::default()
    }));
    let sheet = |id| {
        Entity::new(EntityKind::Viewport(view(
            id,
            [210.0, 148.5, 0.0],
            [420.0, 297.0],
        )))
    };
    d.entities.extend([
        on_sheet(sheet(1), 0x31, 0x21),
        on_sheet(clipped, 0x32, 0x21),
        on_sheet(clip, 0x33, 0x21),
        on_sheet(line([0.0; 3], [420.0, 0.0, 0.0]), 0x34, 0x21),
        on_sheet(title, 0x35, 0x21),
    ]);
    let turned = Entity::new(EntityKind::Viewport(Viewport {
        view_center: Some([1.0, 2.0]),
        view_target: Some([100.0, 200.0, 0.0]),
        view_height: Some(1.0),
        twist: Some(90.0),
        flags: Some(0x8000 | 0x4000),
        ..view(2, [50.0, 60.0, 0.0], [40.0, 20.0])
    }));
    d.blocks = vec![
        block("*Model_Space", Vec::new()),
        block("*Paper_Space", Vec::new()),
        block(
            "*Paper_Space0",
            vec![on_sheet(sheet(1), 0x41, 0x22), on_sheet(turned, 0x42, 0x22)],
        ),
        block("TITLE", vec![line([0.0; 3], [100.0, 0.0, 0.0])]),
    ];
    d.objects = vec![
        layout("Section", 2, 0x51, 0x22, a3()),
        layout("Plan", 1, 0x50, 0x21, a3()),
        layout("Model", 0, 0x52, 0x20, Vec::new()),
    ];
    d
}

fn import(env: &mut Env, d: &Drawing, unit: &str) -> (ObjectId, Value) {
    let path = env.write("in.dxf", &bytes(d));
    let space = env.space("model", unit);
    let result = env.import(&path, space).unwrap().value;
    (space, result)
}

fn export(env: &mut Env, space: ObjectId, name: &str, keep: bool) -> (Drawing, Value) {
    let path = env.path(name);
    let mut params = json!({"path": path.to_str().unwrap(), "space": space.to_string()});
    if keep {
        params["keep_sources"] = json!({"document": "in.dxf"});
    }
    let report = env.run("core.draft.export.dxf", params)["report"].clone();
    let written = std::fs::read(&path).unwrap();
    let read = arc_io_dxf::read(&written, &mut ReadOptions::default()).unwrap();
    (read.drawing, report)
}

type Stored = (ObjectId, Option<ObjectId>, Vec<Option<DocValue>>);

/// The objects of type `key` in creation order: identifier, owner and values.
fn objects(env: &Env, key: &str) -> Vec<Stored> {
    let snapshot = env.snapshot();
    let mut out: Vec<Stored> = snapshot
        .iter_type(key)
        .unwrap()
        .map(|(_, o)| (o.id, o.header.owner, o.values.clone()))
        .collect();
    out.sort_by_key(|o| o.0);
    out
}

fn real(values: &[Option<DocValue>], at: usize) -> f64 {
    match &values[at] {
        Some(DocValue::F64(v)) => *v,
        other => panic!("{other:?}"),
    }
}

fn point(values: &[Option<DocValue>], at: usize) -> Point2 {
    match &values[at] {
        Some(DocValue::Point2(p)) => *p,
        other => panic!("{other:?}"),
    }
}

fn near(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-9, "{a} is not {b}");
}

/// The names of the layout spaces, in creation order.
fn layout_names(env: &Env) -> Vec<String> {
    objects(env, SPACE)
        .iter()
        .filter(|(.., v)| v[table::SPACE_KIND] == Some(DocValue::Enum(1)))
        .map(|(.., v)| match &v[table::NAME] {
            Some(DocValue::String(s)) => s.clone(),
            other => panic!("{other:?}"),
        })
        .collect()
}

fn reasons(report: &Value) -> Vec<&str> {
    report["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["reason"].as_str().unwrap())
        .collect()
}

#[test]
fn sheets_become_layouts_with_their_settings_views_and_entities() {
    let mut env = Env::new();
    let (space, result) = import(&mut env, &fixture(), "millimeter");
    assert_eq!(result["layouts"], 2);
    assert_eq!(result["viewports"], 2);
    // The model line, the line and block of the sheet, the line of the block.
    assert_eq!(result["entities"], 4);
    assert!(!reasons(&result["report"]).contains(&"draft.dxf.paper_space_skipped"));
    // Tab order, not file order.
    assert_eq!(layout_names(&env), ["Plan", "Section"]);

    let sheets = objects(&env, LAYOUT);
    let v = &sheets[0].2;
    assert_eq!(real(v, settings::PAPER_WIDTH), 297.0);
    assert_eq!(real(v, settings::PAPER_HEIGHT), 420.0);
    assert_eq!(v[settings::ORIENTATION], Some(DocValue::Enum(1)));
    // The paper's bottom margin is at the left of the turned sheet.
    assert_eq!(real(v, settings::MARGIN_LEFT), 6.0);
    assert_eq!(real(v, settings::MARGIN_TOP), 5.0);
    assert_eq!(
        v[settings::PLOT_STYLE_TABLE],
        Some(DocValue::String("mono.ctb".to_owned()))
    );

    let views = objects(&env, VIEWPORT);
    let v = &views[0].2;
    assert_eq!(views[0].1, sheets[0].1);
    assert_eq!(v[viewport::MODEL], Some(DocValue::Reference(space)));
    // 200 mm of paper show 10 m of the model.
    near(real(v, viewport::SCALE), 0.02);
    near(point(v, viewport::VIEW_CENTER).x, 4000.0);
    assert!(v[viewport::CLIP].is_some());
    let overrides = arc_draft::layout::overrides_of(v);
    assert_eq!(overrides.frozen.len(), 1);

    // The turned view: its center maps to the center of the viewport, and the model's x axis
    // points up the sheet.
    let view = arc_draft::layout::view(&env.snapshot(), views[1].0).unwrap();
    let at = view.transform * Point2::new(102_000.0, 199_000.0);
    near(at.x, 50.0);
    near(at.y, 60.0);
    let right = view.transform * Point2::new(103_000.0, 199_000.0);
    near(right.x, 50.0);
    near(right.y, 80.0);
    assert_eq!(views[1].2[viewport::LOCKED], Some(DocValue::Bool(true)));

    // A block in meters is shown on the sheet at its raw size.
    let title = &objects(&env, BLOCK_REF)[0];
    assert_eq!(title.1, sheets[0].1);
    match &title.2[entity::REF_SCALE] {
        Some(DocValue::Vector3(s)) => near(s.x, 0.001),
        other => panic!("{other:?}"),
    }
}

#[test]
fn sheets_survive_export_and_import() {
    let mut env = Env::new();
    let (space, _) = import(&mut env, &fixture(), "meter");
    let (written, report) = export(&mut env, space, "out.dxf", true);
    assert_eq!(reasons(&report), Vec::<&str>::new());

    let sheets: Vec<(&Object, &Layout)> = written
        .objects
        .iter()
        .filter_map(|o| match &o.kind {
            ObjectKind::Layout(l) => Some((o, l)),
            _ => None,
        })
        .collect();
    let names: Vec<_> = sheets.iter().map(|(_, l)| l.name.as_str()).collect();
    assert_eq!(names, ["Model", "Plan", "Section"]);
    let (object, plan) = sheets[1];
    assert_eq!(object.head.handle, Some(Handle(0x50)));
    assert_eq!(plan.block_record, Some(Handle(0x21)));
    // The settings the document has no field for come back with the ones it has.
    let mut expected = a3();
    for g in &mut expected {
        if g.code == 70 {
            *g = Group::int(70, 672);
        }
    }
    assert_eq!(plan.plot_settings[..expected.len()], expected[..]);

    let on_paper: Vec<&Entity> = written
        .entities
        .iter()
        .filter(|e| e.props.paper_space)
        .collect();
    let kinds: Vec<_> = on_paper.iter().map(|e| e.kind.type_name()).collect();
    assert_eq!(
        kinds,
        ["VIEWPORT", "VIEWPORT", "LWPOLYLINE", "LINE", "INSERT"]
    );
    let EntityKind::Viewport(v) = &on_paper[1].kind else {
        panic!("a viewport");
    };
    assert_eq!(on_paper[1].head.handle, Some(Handle(0x32)));
    near(v.view_height.unwrap(), 10.0);
    assert_eq!(v.frozen_layers, [Handle(0x11)]);
    let clip = on_paper[1].extras.iter().find(|g| g.code == 340).unwrap();
    assert_eq!(clip.as_handle(), on_paper[2].head.handle);
    let EntityKind::Insert(title) = &on_paper[4].kind else {
        panic!("a block reference");
    };
    near(title.x_scale.unwrap_or(1.0), 1.0);

    // The second import creates the same content.
    let mut again = Env::new();
    let path = again.write("in.dxf", &std::fs::read(env.path("out.dxf")).unwrap());
    let space = again.space("model", "meter");
    let result = again.import(&path, space).unwrap().value;
    assert_eq!(result["entities"], 4);
    assert_eq!(layout_names(&again), layout_names(&env));
    let content = |env: &Env, key: &str, skip: &[usize]| -> Vec<Vec<Option<DocValue>>> {
        objects(env, key)
            .into_iter()
            .map(|(.., mut v)| {
                skip.iter().for_each(|i| v[*i] = None);
                v
            })
            .collect()
    };
    assert_eq!(content(&again, LAYOUT, &[]), content(&env, LAYOUT, &[]));
    let ids = [
        viewport::MODEL,
        viewport::LAYER_OVERRIDES,
        viewport::VIEW_CENTER,
    ];
    assert_eq!(
        content(&again, VIEWPORT, &ids),
        content(&env, VIEWPORT, &ids)
    );
    for (a, b) in objects(&again, VIEWPORT)
        .iter()
        .zip(objects(&env, VIEWPORT))
    {
        let (a, b) = (
            point(&a.2, viewport::VIEW_CENTER),
            point(&b.2, viewport::VIEW_CENTER),
        );
        near(a.x, b.x);
        near(a.y, b.y);
    }
}

#[test]
fn undo_removes_the_sheets_and_redo_restores_them() {
    let mut env = Env::new();
    let (space, _) = import(&mut env, &fixture(), "meter");
    let before = export(&mut env, space, "before.dxf", false).0;
    env.document.undo().wait().unwrap();
    for key in [LAYOUT, VIEWPORT, BLOCK_REF] {
        assert!(objects(&env, key).is_empty(), "{key}");
    }
    assert!(layout_names(&env).is_empty());
    env.document.redo().wait().unwrap();
    assert_eq!(export(&mut env, space, "after.dxf", false).0, before);
}

#[test]
fn a_layout_made_here_is_written_and_read_back() {
    let mut env = Env::new();
    let space = env.space("model", "meter");
    env.create("core.draft.layer.create", json!({"name": "0"}));
    for name in ["Model", "A/B", "a_b"] {
        let made = env.run(
            "core.draft.layout.create",
            json!({"name": name, "unit": "inch", "paper_width": 11.0, "paper_height": 8.5}),
        );
        env.create(
            "core.draft.viewport.create",
            json!({
                "layout": made["space"], "model": space.to_string(), "center": [5.5, 4.25],
                "width": 10.0, "height": 8.0, "view_center": [3.0, 4.0], "scale": 0.01
            }),
        );
    }
    let (written, report) = export(&mut env, space, "out.dxf", false);
    assert_eq!(
        reasons(&report),
        ["draft.dxf.name_adjusted"; 3],
        "each name is reserved, taken or holds a character the format refuses"
    );
    let frame = written.tables.layers.as_ref().unwrap().entries.iter();
    assert_eq!(
        frame.filter(|l| l.data.plot == Some(false)).count(),
        1,
        "viewport frames are on a layer that is not plotted"
    );
    let mut again = Env::new();
    let (_, result) = import(&mut again, &written, "meter");
    assert_eq!(result["layouts"], 3);
    assert_eq!(layout_names(&again), ["A_B", "Model (2)", "a_b (2)"]);
    let v = &objects(&again, LAYOUT)[0].2;
    near(real(v, settings::PAPER_WIDTH), 11.0);
    let v = &objects(&again, VIEWPORT)[0].2;
    near(real(v, viewport::SCALE), 0.01);
    near(point(v, viewport::VIEW_CENTER).y, 4.0);
}

#[test]
fn a_layout_of_another_model_space_is_not_written() {
    let mut env = Env::new();
    let (_, _) = import(&mut env, &fixture(), "meter");
    let other = env.space("other", "meter");
    let (written, report) = export(&mut env, other, "out.dxf", false);
    assert_eq!(reasons(&report), ["draft.dxf.export_unmapped"; 2]);
    assert!(written.entities.is_empty());
}

#[test]
fn views_without_a_counterpart_and_unclaimed_sheets_are_reported() {
    let mut d = fixture();
    // The active sheet loses its layout object; the viewport of the other looks from the side.
    d.objects
        .retain(|o| !matches!(&o.kind, ObjectKind::Layout(l) if l.name == "Plan"));
    for e in &mut d.blocks[2].entities {
        if let EntityKind::Viewport(v) = &mut e.kind {
            v.view_direction = Some([1.0, 0.0, 0.0]);
        }
    }
    let mut env = Env::new();
    let (_, result) = import(&mut env, &d, "meter");
    assert_eq!(layout_names(&env), ["Section"]);
    assert_eq!(result["viewports"], 0);
    let found = reasons(&result["report"]);
    let count = |reason| found.iter().filter(|r| **r == reason).count();
    assert_eq!(count("draft.dxf.paper_space_skipped"), 5);
    assert_eq!(count("draft.dxf.entity_unmapped"), 1);
}

#[test]
fn invalid_settings_are_replaced_and_reported() {
    let mut d = fixture();
    for o in &mut d.objects {
        if let ObjectKind::Layout(l) = &mut o.kind {
            l.plot_settings = vec![
                Group::double(40, 1e9),
                Group::double(44, -1.0),
                Group::int(73, 9),
                Group::int(74, 4),
            ];
        }
    }
    let mut env = Env::new();
    let (_, result) = import(&mut env, &d, "meter");
    assert_eq!(result["layouts"], 2);
    let v = &objects(&env, LAYOUT)[0].2;
    assert_eq!(arc_draft::layout::sheet_size(v), (297.0, 210.0));
    assert_eq!(real(v, settings::MARGIN_LEFT), 0.0);
}

#[test]
fn a_sheet_never_set_up_makes_no_layout() {
    let mut env = Env::new();
    let (space, _) = import(&mut env, &drawing(Vec::new(), Some(6)), "meter");
    let written = export(&mut env, space, "out.dxf", false).0;
    let mut again = Env::new();
    let (_, result) = import(&mut again, &written, "meter");
    assert_eq!(result["layouts"], 0);
    assert!(layout_names(&again).is_empty());
}
