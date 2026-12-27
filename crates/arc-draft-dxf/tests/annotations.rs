//! Tables, multi-leaders, their styles and the arc length dimension: what a file written from a drawing
//! brings back, and what the import does with files that say more.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test code"
)]

mod support;

use arc_base::ObjectId;
use arc_doc::{Snapshot, Value};
use arc_draft::dimension::{DIMENSION, Kind};
use arc_draft::leader::{MULTILEADER, multi};
use arc_draft::style::{LEADER_STYLE, TABLE_STYLE, TEXT_STYLE};
use arc_draft::table::{Content, TABLE, Table};
use arc_draft::types::BLOCK;
use arc_draft_dxf::fields::Reader;
use arc_io_dxf::{Drawing, EntityKind, Group, Handle, ObjectKind, PreservedRecord};
use serde_json::json;
use support::{Env, bytes};

/// `value` with the name of each object in place of its identifier.
fn named(s: &Snapshot, value: &Value) -> Value {
    match value {
        Value::Reference(id) => {
            Value::String(arc_draft_dxf::fields::name_of(s, Some(*id)).unwrap_or_default())
        }
        Value::List(items) => Value::List(items.iter().map(|v| named(s, v)).collect()),
        Value::Record(fields) => Value::Record(
            fields
                .iter()
                .map(|v| v.as_ref().map(|v| named(s, v)))
                .collect(),
        ),
        // The matrices and the ratios of the file take the last digit.
        Value::F64(v) => Value::F64((v * 1e9).round() / 1e9),
        other => other.clone(),
    }
}

/// The values of the kind of every object of `key`, sorted.
fn values(s: &Snapshot, key: &str) -> Vec<String> {
    let own = if arc_draft::types::ENTITIES.contains(&key) {
        arc_draft::types::entity::KIND
    } else {
        0
    };
    // An absent description and an empty one are the same.
    let empty = Value::String(String::new());
    let mut out: Vec<String> = s
        .iter_type(key)
        .unwrap()
        .map(|(_, o)| {
            let own = o.values.iter().skip(own);
            format!(
                "{:?}",
                own.map(|v| v.as_ref().filter(|v| **v != empty).map(|v| named(s, v)))
                    .collect::<Vec<_>>()
            )
        })
        .collect();
    out.sort();
    out
}

fn sample(env: &mut Env) -> ObjectId {
    let space = env.space("model", "millimeter");
    let owner = space.to_string();
    let id = |id: ObjectId| id.to_string();
    let style = |env: &mut Env, kind: &str, name: &str, values: serde_json::Value| {
        let id = env.create(
            "core.draft.style.create",
            json!({"kind": kind, "name": name}),
        );
        for (field, value) in values.as_object().unwrap() {
            let ids = json!([id.to_string()]);
            env.run(
                "core.draft.style.modify",
                json!({"objects": ids, "field": field, "value": value}),
            );
        }
        id
    };
    let text = style(env, "text", "Notes", json!({}));
    let leader = style(
        env,
        "leader",
        "Large",
        json!({"text_style": id(text), "text_height": 5.0, "arrow": "dot", "arrow_size": 4.0,
               "landing_length": 6.0, "text_gap": 1.0}),
    );
    let row =
        |height: f64, align: &str, format: &str| json!([id(text), height, align, true, format]);
    let schedule = style(
        env,
        "table",
        "Schedule",
        json!({"cell_margin": 2.0, "title": row(6.0, "center", ""), "header": row(4.0, "center", ""),
               "data": row(3.0, "right", "1")}),
    );
    let point = env.create(
        "core.draft.entity.create",
        json!({"owner": owner, "geometry": {"kind": "point", "position": [0.0, 0.0]}}),
    );
    env.run(
        "core.draft.block.define",
        json!({"name": "Tag", "base_point": [0.0, 0.0], "objects": [id(point)]}),
    );
    let block = env
        .snapshot()
        .iter_type(BLOCK)
        .unwrap()
        .next()
        .unwrap()
        .1
        .id;
    env.create(
        "core.draft.multileader.create",
        json!({"owner": owner, "leaders": [[[0.0, 0.0], [10.0, 10.0]], [[0.0, 20.0]]],
               "position": [30.0, 10.0], "text": "one {x}\ntwo \\ three", "style": id(leader)}),
    );
    env.create(
        "core.draft.multileader.create",
        json!({"owner": owner, "leaders": [[[50.0, 0.0]]], "position": [30.0, -10.0],
               "direction": "left", "content": "block", "block": id(block), "block_scale": 2.0,
               "attachment": "top", "style": id(leader)}),
    );
    env.create(
        "core.draft.table.create",
        json!({"owner": owner, "columns": [20.0, 30.0, 25.0], "position": [100.0, 50.0],
            "rotation": 0.25, "style": id(schedule), "max_height": 40.0, "break_gap": 5.0,
            "rows": [{"kind": "title", "height": 12.0}, {"kind": "header", "height": 8.0},
                {"kind": "data", "height": 7.0}, {"kind": "data", "height": 7.0},
                {"kind": "data", "height": 7.0}, {"kind": "header", "height": 9.0}],
            "cells": [
                {"cell": "A1", "content": {"kind": "text", "text": "x".repeat(600)}},
                {"cell": "A2", "content": {"kind": "text", "text": "two {lines}"}},
                {"cell": "B3", "content": {"kind": "number", "value": 1.25}},
                {"cell": "C3", "content": {"kind": "block", "block": id(block), "scale": 3.0}},
                {"cell": "B4", "content": {"kind": "number", "value": 2.0}},
                {"cell": "B5", "content": {"kind": "formula", "expression": "B3 + B4"}}]}),
    );
    let (_, table) = env
        .snapshot()
        .iter_type(TABLE)
        .unwrap()
        .next()
        .map(|(h, o)| (h, o.id))
        .unwrap();
    for range in ["A1:C1", "A4:A5"] {
        env.run(
            "core.draft.table.merge",
            json!({"table": id(table), "range": range}),
        );
    }
    for (kind, text) in [("arc_length", None), ("angular_arc", Some("a {}"))] {
        env.create(
            "core.draft.dimension.create",
            json!({"owner": owner, "kind": kind, "line_position": [8.0, 8.0], "text_override": text,
                "points": [{"position": [0.0, 0.0]}, {"position": [10.0, 0.0]}, {"position": [0.0, 10.0]}]}),
        );
    }
    space
}

fn imported(d: &Drawing) -> (Env, serde_json::Value) {
    let mut env = Env::new();
    let space = env.space("model", "millimeter");
    let path = env.write("in.dxf", &bytes(d));
    let report = env.import(&path, space).unwrap().value["report"].clone();
    (env, report)
}

#[test]
fn what_a_drawing_writes_comes_back() {
    let mut env = Env::new();
    let space = sample(&mut env);
    let written = env.exported(space);
    let (again, _) = imported(&written);
    let (before, after) = (env.snapshot(), again.snapshot());
    for key in [
        LEADER_STYLE,
        TABLE_STYLE,
        TEXT_STYLE,
        MULTILEADER,
        TABLE,
        DIMENSION,
    ] {
        // The standard styles that a file needs are new, and so are the references to them.
        let found: Vec<String> = values(&after, key)
            .into_iter()
            .filter(|v| !key.ends_with("style") || !v.contains("\"Standard\""))
            .map(|v| v.replace("Some(String(\"Standard\"))", "None"))
            .collect();
        assert_eq!(found, values(&before, key), "{key}");
    }
    // The block that draws the table is no block of the drawing.
    assert_eq!(values(&after, BLOCK).len(), 1);
    // The second file is the first one: nothing piles up.
    let space = after
        .iter_type(arc_draft::types::SPACE)
        .unwrap()
        .next()
        .unwrap()
        .1
        .id;
    let second = again.exported(space);
    assert_eq!(second.objects.len(), written.objects.len());
    assert_eq!(second.blocks.len(), written.blocks.len());
}

#[test]
fn a_dimension_names_a_block_with_its_drawing() {
    let mut env = Env::new();
    let space = env.space("model", "millimeter");
    env.create(
        "core.draft.dimension.create",
        json!({"owner": space.to_string(), "kind": "linear", "line_position": [0.0, 10.0],
            "points": [{"position": [0.0, 0.0]}, {"position": [100.0, 0.0]}]}),
    );
    let d = env.exported(space);
    let EntityKind::Dimension(dimension) = &d.entities[0].kind else {
        panic!("not a dimension");
    };
    let name = dimension.block.as_deref().unwrap();
    let records = d.tables.block_records.as_ref().unwrap();
    assert!(records.entries.iter().any(|r| r.name == name));
    let named = |b: &&arc_io_dxf::model::Block| matches!(&b.begin.kind, EntityKind::Block(k) if k.name == name);
    let block = d.blocks.iter().find(named).unwrap();
    let of = |kind: &str| {
        let kinds = block.entities.iter().map(|e| e.kind.type_name());
        kinds.filter(|k| *k == kind).count()
    };
    assert_eq!((of("SOLID"), of("MTEXT")), (2, 1));
    assert!(of("LINE") >= 3, "a dimension line and two extension lines");
    let text = block.entities.iter().find_map(|e| match &e.kind {
        EntityKind::MText(t) => Some((t.text.as_str(), t.insert)),
        _ => None,
    });
    let (text, at) = text.unwrap();
    assert!(text.starts_with("100"), "{text}");
    assert!((at[0] - 50.0).abs() < 1e-9 && at[1] >= 10.0, "{at:?}");
}

fn record_mut<'a>(d: &'a mut Drawing, kind: &str) -> &'a mut PreservedRecord {
    d.entities
        .iter_mut()
        .find_map(|e| match &mut e.kind {
            EntityKind::Preserved(r) if r.kind == kind => Some(r),
            _ => None,
        })
        .unwrap()
}

#[test]
fn references_of_a_written_table_name_written_records() {
    let mut env = Env::new();
    let space = sample(&mut env);
    let mut d = env.exported(space);
    let styles: Vec<Handle> = d
        .objects
        .iter()
        .filter_map(|o| match &o.kind {
            ObjectKind::Preserved(r) if r.kind == "TABLESTYLE" => r.handle(),
            _ => None,
        })
        .collect();
    let records = d.tables.block_records.as_ref().unwrap();
    let drawn = records.entries.iter().find(|e| e.name == "*T1").unwrap();
    let drawn = drawn.head.handle;
    let block = d
        .blocks
        .iter()
        .find(|b| matches!(&b.begin.kind, EntityKind::Block(begin) if begin.name == "*T1"));
    // The grid, the texts and the block of the cells.
    assert!(block.unwrap().entities.len() > 20);
    let table = record_mut(&mut d, "ACAD_TABLE");
    let handle = |code: i16| {
        table
            .groups
            .iter()
            .find(|g| g.code == code)
            .and_then(Group::as_handle)
    };
    assert!(styles.contains(&handle(342).unwrap()));
    assert_eq!(handle(343), drawn);
}

#[test]
fn a_text_that_another_program_changed_wins() {
    let mut env = Env::new();
    let space = sample(&mut env);
    let mut d = env.exported(space);
    let shown = record_mut(&mut d, "ACAD_TABLE");
    let changed = shown
        .groups
        .iter_mut()
        .find(|g| g.code == 1 && g.as_text().is_some_and(|t| t.starts_with("1.")));
    *changed.unwrap() = Group::text(1, "9");
    for e in &mut d.entities {
        if let EntityKind::Dimension(dim) = &mut e.kind {
            dim.text = Some("changed".to_owned());
        }
    }
    let (after, _) = imported(&d);
    let s = after.snapshot();
    let (_, object) = s.iter_type(TABLE).unwrap().next().unwrap();
    let table = Table::from_values(&object.values);
    assert!(
        matches!(&table.cell(2, 1).unwrap().content, Content::Text { text, .. } if text == "9")
    );
    assert!(matches!(
        table.cell(4, 1).unwrap().content,
        Content::Formula(_)
    ));
    for (_, o) in s.iter_type(DIMENSION).unwrap() {
        let r = Reader::new(s.registry(), DIMENSION, &o.values);
        assert_eq!(r.text("text_override"), Some("changed"));
        assert_ne!(r.enum_code("kind"), Some(Kind::AngularPoints as u32));
    }
}

#[test]
fn sizes_a_multileader_states_itself_become_a_style() {
    let mut env = Env::new();
    let space = sample(&mut env);
    let mut d = env.exported(space);
    let leader = record_mut(&mut d, "MULTILEADER");
    let height = leader.groups.iter_mut().find(|g| g.code == 41).unwrap();
    *height = Group::double(41, 7.5);
    let (after, _) = imported(&d);
    let s = after.snapshot();
    let mut heights: Vec<(String, f64)> = s
        .iter_type(MULTILEADER)
        .unwrap()
        .map(|(_, o)| {
            let Some(Value::Reference(style)) = &o.values[multi::STYLE] else {
                panic!("no style");
            };
            let style = s.get(s.resolve(*style).unwrap()).unwrap();
            let r = Reader::new(s.registry(), LEADER_STYLE, &style.values);
            (
                r.text("name").unwrap().to_owned(),
                r.f64("text_height").unwrap(),
            )
        })
        .collect();
    heights.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        heights,
        [("Large".to_owned(), 5.0), ("Large (2)".to_owned(), 7.5)]
    );
}

#[test]
fn a_record_that_cannot_be_read_is_kept() {
    let mut env = Env::new();
    let space = sample(&mut env);
    let mut d = env.exported(space);
    let rows = record_mut(&mut d, "ACAD_TABLE");
    rows.groups.iter_mut().find(|g| g.code == 91).unwrap().value = arc_io_dxf::Value::Int(7);
    let leader = record_mut(&mut d, "MULTILEADER");
    leader.groups.retain(|g| g.as_text() != Some("LEADER{"));
    let (after, _) = imported(&d);
    let s = after.snapshot();
    assert_eq!(s.iter_type(TABLE).unwrap().count(), 0);
    assert_eq!(s.iter_type(MULTILEADER).unwrap().count(), 1);
    let space = s
        .iter_type(arc_draft::types::SPACE)
        .unwrap()
        .next()
        .unwrap()
        .1
        .id;
    let again = after.exported(space);
    let kinds: Vec<&str> = again.entities.iter().map(|e| e.kind.type_name()).collect();
    assert!(kinds.contains(&"ACAD_TABLE"));
    assert_eq!(kinds.iter().filter(|k| **k == "MULTILEADER").count(), 2);
}
