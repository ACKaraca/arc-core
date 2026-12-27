//! One object as records: what is read makes the same object again, a change writes only the values
//! that differ, and records the drafting model has no object for are refused.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test code"
)]

mod support;

use arc_base::{ObjectId, Result};
use arc_command::{CommandSpec, Context, Permission};
use arc_draft_dxf::object::{ObjectReader, change_object, create_object};
use arc_io_dxf::{Group, PreservedRecord, Value as GroupValue, ValueKind, value_kind};
use serde::Deserialize;
use serde_json::{Value, json};
use support::Env;

type Records = Vec<(String, Vec<(i16, Value)>)>;

/// Makes an object from the records, in `owner`, or changes `id`.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Params {
    owner: Option<String>,
    id: Option<String>,
    records: Records,
}

fn group((code, value): (i16, Value)) -> Group {
    let value = match value_kind(code).unwrap() {
        ValueKind::Text => GroupValue::Text(value.as_str().unwrap().to_owned()),
        ValueKind::Double => GroupValue::Double(value.as_f64().unwrap()),
        ValueKind::Bool => GroupValue::Bool(value.as_bool().unwrap()),
        ValueKind::Bytes => panic!("no binary data in this test"),
        _ => GroupValue::Int(value.as_i64().unwrap()),
    };
    Group { code, value }
}

fn json_of(group: &Group) -> Value {
    match &group.value {
        GroupValue::Text(text) => json!([group.code, text]),
        GroupValue::Double(n) => json!([group.code, n]),
        GroupValue::Int(n) => json!([group.code, n]),
        GroupValue::Bool(yes) => json!([group.code, yes]),
        GroupValue::Bytes(_) => panic!("no binary data in this test"),
    }
}

fn write(ctx: &mut Context<'_>, p: Params) -> Result<Value> {
    let records: Vec<PreservedRecord> = p
        .records
        .into_iter()
        .map(|(kind, groups)| PreservedRecord {
            kind,
            groups: groups.into_iter().map(group).collect(),
        })
        .collect();
    let id = match p.id {
        Some(id) => {
            let id = id.parse().unwrap();
            change_object(ctx, id, &records)?;
            id
        }
        None => create_object(ctx, p.owner.unwrap().parse().unwrap(), &records)?,
    };
    Ok(json!({"id": id.to_string()}))
}

fn env() -> (Env, String) {
    let mut env = Env::new();
    let spec = CommandSpec::new("core.test.write", "test-label", "test-description", write)
        .with_permissions([Permission::Edit]);
    env.commands.register(spec).unwrap();
    let space = env.space("Model", "millimeter");
    (env, space.to_string())
}

fn read(env: &Env, id: ObjectId) -> Vec<PreservedRecord> {
    let snapshot = env.snapshot();
    let mut reader = ObjectReader::new(&snapshot);
    reader.read(id, None, true).unwrap()
}

fn records(found: &[PreservedRecord]) -> Value {
    let one =
        |r: &PreservedRecord| json!([r.kind, r.groups.iter().map(json_of).collect::<Vec<_>>()]);
    found.iter().map(one).collect()
}

fn make(env: &mut Env, owner: &str, records: Value) -> ObjectId {
    env.create(
        "core.test.write",
        json!({"owner": owner, "records": records}),
    )
}

/// Replaces the value of the first group `code` of record `at`.
fn with(mut records: Value, at: usize, code: i16, value: Value) -> Value {
    let groups = records[at][1].as_array_mut().unwrap();
    let group = groups.iter_mut().find(|g| g[0] == code).unwrap();
    group[1] = value;
    records
}

#[test]
#[expect(clippy::too_many_lines, reason = "one record of each kind of object")]
fn what_is_read_makes_the_same_object_again() {
    let (mut env, space) = env();
    let space = space.as_str();
    let mut made = vec![
        make(
            &mut env,
            space,
            json!([[
                "LINE",
                [
                    [8, "Walls"],
                    [62, 1],
                    [48, 2.5],
                    [10, 1.0],
                    [20, 2.0],
                    [11, 5.0],
                    [21, 2.0],
                    [1001, "APP"],
                    [1070, 7]
                ]
            ]]),
        ),
        make(
            &mut env,
            space,
            json!([[
                "CIRCLE",
                [[8, "0"], [10, 1.0], [20, 2.0], [30, 3.0], [40, 5.0]]
            ]]),
        ),
        make(
            &mut env,
            space,
            json!([[
                "ARC",
                [
                    [8, "0"],
                    [10, 1.0],
                    [20, 2.0],
                    [40, 5.0],
                    [50, 10.0],
                    [51, 95.0]
                ]
            ]]),
        ),
        make(
            &mut env,
            space,
            json!([[
                "TEXT",
                [
                    [8, "0"],
                    [10, 1.0],
                    [20, 2.0],
                    [40, 2.5],
                    [1, "Oda 1"],
                    [50, 30.0],
                    [7, "Notes"]
                ]
            ]]),
        ),
        make(
            &mut env,
            space,
            json!([[
                "LWPOLYLINE",
                [
                    [8, "0"],
                    [100, "AcDbPolyline"],
                    [90, 3],
                    [70, 1],
                    [10, 0.0],
                    [20, 0.0],
                    [10, 4.0],
                    [20, 0.0],
                    [42, 0.5],
                    [10, 4.0],
                    [20, 3.0]
                ]
            ]]),
        ),
        make(
            &mut env,
            space,
            json!([
                ["POLYLINE", [[8, "0"], [66, 1], [70, 1]]],
                ["VERTEX", [[8, "0"], [10, 0.0], [20, 0.0]]],
                ["VERTEX", [[8, "0"], [10, 4.0], [20, 0.0]]],
                ["VERTEX", [[8, "0"], [10, 4.0], [20, 4.0]]],
                ["SEQEND", []],
            ]),
        ),
    ];
    made.push(env.create(
        "core.draft.dimension.create",
        json!({"owner": space, "kind": "linear", "line_position": [8.0, 8.0],
            "points": [{"position": [0.0, 0.0]}, {"position": [10.0, 0.0]}]}),
    ));
    for id in made {
        let first = read(&env, id);
        assert!(!first.is_empty());
        let again = make(&mut env, space, records(&first));
        assert_eq!(read(&env, again), first);
    }
    let layers = env
        .snapshot()
        .iter_type("core.draft.layer")
        .unwrap()
        .count();
    assert_eq!(layers, 2, "Walls is created once");
}

#[test]
fn a_change_writes_only_the_values_that_differ() {
    let (mut env, space) = env();
    let id = make(
        &mut env,
        &space,
        json!([[
            "LINE",
            [[8, "A"], [10, 1.0], [20, 2.0], [11, 5.0], [21, 2.0]]
        ]]),
    );
    env.run(
        "core.draft.dimension.create",
        json!({"owner": space, "kind": "linear", "line_position": [0.0, 5.0], "points": [
            {"object": id.to_string(), "key": "start"}, {"object": id.to_string(), "key": "end"}]}),
    );
    let snapshot = env.snapshot();
    let (_, dimension) = snapshot
        .iter_type("core.draft.dimension")
        .unwrap()
        .next()
        .unwrap();
    let dimension = dimension.id;

    // The text changes; the points keep following the line.
    let changed = with(records(&read(&env, dimension)), 0, 8, json!("Dims"));
    env.run(
        "core.test.write",
        json!({"id": dimension.to_string(), "records": changed}),
    );
    let old = snapshot.get(snapshot.resolve(dimension).unwrap()).unwrap();
    let now = env.snapshot();
    let new = now.get(now.resolve(dimension).unwrap()).unwrap();
    let differ = old.values.iter().zip(&new.values).filter(|(a, b)| a != b);
    assert_eq!(differ.count(), 1, "only the layer");

    let changed = with(records(&read(&env, id)), 0, 11, json!(9.0));
    env.run(
        "core.test.write",
        json!({"id": id.to_string(), "records": changed}),
    );
    let line = &read(&env, id)[0];
    assert!(line.groups.contains(&Group::double(11, 9.0)));
}

#[test]
fn the_layer_of_every_kind_changes_alone() {
    let (mut env, space) = env();
    let made = [
        env.create(
            "core.draft.multileader.create",
            json!({"owner": space, "leaders": [[[0.0, 0.0], [10.0, 10.0]]], "position": [30.0, 10.0], "text": "one"}),
        ),
        env.create(
            "core.draft.table.create",
            json!({"owner": space, "columns": [20.0, 30.0], "position": [100.0, 50.0], "rotation": 0.25,
                "rows": [{"kind": "title", "height": 12.0}, {"kind": "data", "height": 7.0}],
                "cells": [{"cell": "A1", "content": {"kind": "text", "text": "Doors"}}]}),
        ),
        env.create(
            "core.draft.image.create",
            json!({"owner": space, "path": "plan.png", "position": [0.0, 0.0],
                "pixels": [40, 20], "width": [40.0, 0.0], "height": [0.0, 20.0]}),
        ),
    ];
    for id in made {
        let before = env.snapshot();
        let records = with(records(&read(&env, id)), 0, 8, json!("New"));
        env.run(
            "core.test.write",
            json!({"id": id.to_string(), "records": records}),
        );
        let after = env.snapshot();
        let old = before.get(before.resolve(id).unwrap()).unwrap();
        let new = after.get(after.resolve(id).unwrap()).unwrap();
        let differ = old.values.iter().zip(&new.values).filter(|(a, b)| a != b);
        assert_eq!(differ.count(), 1);
    }
}

#[test]
fn an_attribute_is_changed_through_the_records_of_its_reference() {
    let (mut env, space) = env();
    let line = make(
        &mut env,
        &space,
        json!([[
            "LINE",
            [[8, "0"], [10, 0.0], [20, 0.0], [11, 5.0], [21, 0.0]]
        ]]),
    );
    env.run(
        "core.draft.block.define",
        json!({"name": "Door", "objects": [line.to_string()],
            "attributes": [{"tag": "NO", "default": "1", "position": [1.0, 1.0], "height": 2.0}]}),
    );
    let id = make(
        &mut env,
        &space,
        json!([
            [
                "INSERT",
                [
                    [8, "0"],
                    [66, 1],
                    [2, "door"],
                    [10, 5.0],
                    [20, 5.0],
                    [50, 90.0]
                ]
            ],
            [
                "ATTRIB",
                [
                    [8, "0"],
                    [10, 4.0],
                    [20, 6.0],
                    [40, 2.0],
                    [1, "D1"],
                    [2, "NO"]
                ]
            ],
            ["SEQEND", []],
        ]),
    );
    let found = read(&env, id);
    assert_eq!(found.len(), 3);
    assert_eq!(
        found[0].groups.iter().find(|g| g.code == 2),
        Some(&Group::text(2, "Door"))
    );
    let changed = with(records(&found), 1, 1, json!("D2"));
    env.run(
        "core.test.write",
        json!({"id": id.to_string(), "records": changed}),
    );
    assert!(read(&env, id)[1].groups.contains(&Group::text(1, "D2")));
}

#[test]
fn what_has_no_object_is_refused_and_changes_nothing() {
    let (mut env, space) = env();
    let id = make(
        &mut env,
        &space,
        json!([[
            "LINE",
            [[8, "0"], [10, 1.0], [20, 2.0], [11, 5.0], [21, 2.0]]
        ]]),
    );
    let before = env.snapshot().len();
    let mut code = |params: Value| env.invoke("core.test.write", params).unwrap_err().code();
    for (params, expected) in [
        (
            json!({"owner": space, "records": [["INSERT", [[2, "None"], [10, 0.0], [20, 0.0]]]]}),
            "draft.dxf.object_block_unknown",
        ),
        (
            json!({"owner": space, "records": [["BODY", [[8, "New"]]]]}),
            "draft.dxf.object_unsupported",
        ),
        (
            json!({"owner": space, "records": []}),
            "io.dxf.structure_invalid",
        ),
        (
            json!({"owner": space, "records": [["LINE", []], ["VERTEX", []]]}),
            "io.dxf.structure_invalid",
        ),
        (
            json!({"id": id.to_string(), "records": [["CIRCLE", [[10, 0.0], [20, 0.0], [40, 1.0]]]]}),
            "draft.dxf.object_unsupported",
        ),
    ] {
        assert_eq!(code(params.clone()), expected, "{params}");
    }
    assert_eq!(env.snapshot().len(), before);
}
