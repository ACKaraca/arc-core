//! External drawing references of a file: a block that names another drawing becomes a link and placed
//! references, and is written back as such a block.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test code"
)]

mod support;

use arc_command::{CommandSpec, Context, Permission, UndoBehavior};
use arc_doc::link::{self, LINK_TYPE};
use arc_draft::types::EXTERNAL_REF;
use arc_draft_dxf::{ImportOptions, apply, plan};
use arc_io_dxf::model::{BlockBegin, Insert};
use arc_io_dxf::{Drawing, Entity, EntityKind, ReadOptions};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;
use support::{Env, block, bytes, circle, drawing};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Params {
    path: String,
    space: String,
}

fn import(ctx: &mut Context<'_>, p: Params) -> arc_base::Result<()> {
    let data = std::fs::read(&p.path).unwrap();
    let drawing = arc_io_dxf::read(&data, &mut ReadOptions::default())?.drawing;
    let options = ImportOptions {
        external_references: true,
        ..ImportOptions::default()
    };
    let plan = plan(&drawing, &options);
    let applied = apply(ctx, p.space.parse().unwrap(), &plan)?;
    assert_eq!((applied.externals, applied.blocks), (2, 0));
    Ok(())
}

fn external(name: &str, path: &str, flags: i16) -> arc_io_dxf::model::Block {
    // Content that a file keeps for such a block is that of the other drawing.
    let mut external = block(name, vec![circle([0.0; 3], 1.0)]);
    external.begin.kind = EntityKind::Block(BlockBegin {
        name: name.to_owned(),
        flags,
        xref_path: Some(path.to_owned()),
        ..BlockBegin::default()
    });
    external
}

fn file() -> Drawing {
    let mut d = drawing(
        vec![Entity::new(EntityKind::Insert(Insert {
            block: "SITE".to_owned(),
            insert: [10.0, 5.0, 0.0],
            x_scale: Some(2.0),
            y_scale: Some(2.0),
            z_scale: Some(2.0),
            rotation: Some(90.0),
            ..Insert::default()
        }))],
        Some(4),
    );
    d.blocks.push(external("SITE", "plans\\site.dxf", 4));
    d.blocks.push(external("GRID", "grid.dxf", 12));
    d
}

#[test]
fn a_block_of_another_drawing_is_a_link_and_is_written_back() {
    let mut env = Env::new();
    env.commands
        .register(
            CommandSpec::new("test.dxf.import", "test-import", "test-import", import)
                .with_undo(UndoBehavior::Undoable)
                .with_permissions([Permission::Edit]),
        )
        .unwrap();
    let space = env.space("model", "millimeter");
    let path = env.write("host.dxf", &bytes(&file()));
    env.run(
        "test.dxf.import",
        json!({"path": path, "space": space.to_string()}),
    );

    let snapshot = env.snapshot();
    let links: Vec<_> = snapshot
        .iter_type(LINK_TYPE)
        .unwrap()
        .map(|(_, object)| link::info(&snapshot, object.id).unwrap())
        .map(|i| (i.name.unwrap(), i.path, i.overlay, i.document))
        .collect();
    let any = link::any_document();
    assert_eq!(links.len(), 2);
    assert!(links.contains(&("SITE".into(), "plans\\site.dxf".into(), false, any)));
    assert!(links.contains(&("GRID".into(), "grid.dxf".into(), true, any)));
    assert_eq!(snapshot.iter_type(EXTERNAL_REF).unwrap().count(), 1);

    let written = env.exported(space);
    let find = |name: &str| {
        let block = written.blocks.iter().find_map(|b| match &b.begin.kind {
            EntityKind::Block(begin) if begin.name == name => Some((begin.clone(), b)),
            _ => None,
        });
        let (begin, block) = block.unwrap();
        assert!(block.entities.is_empty());
        (begin.flags, begin.xref_path.unwrap())
    };
    assert_eq!(find("SITE"), (4, "plans\\site.dxf".to_owned()));
    assert_eq!(find("GRID"), (12, "grid.dxf".to_owned()));
    let EntityKind::Insert(insert) = &written.entities[0].kind else {
        panic!("{:?}", written.entities);
    };
    assert_eq!(insert.block, "SITE");
    assert_eq!(insert.insert.map(f64::round), [10.0, 5.0, 0.0]);
    assert_eq!(insert.x_scale, Some(2.0));
    assert!((insert.rotation.unwrap() - 90.0).abs() < 1e-9);
}

#[test]
fn an_import_that_does_not_ask_for_them_reports_external_references() {
    let plan = plan(&file(), &ImportOptions::default());
    assert!(
        plan.report
            .items
            .iter()
            .any(|i| i.record_kind.as_deref() == Some("XREF"))
    );
}
