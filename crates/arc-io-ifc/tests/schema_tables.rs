//! The generated schema tables (ADR-0018). The IFC4X3 tables are stored in the repository; those of
//! IFC2X3 and IFC4 exist only where `cargo xtask ifc-schema` was run. With `ARC_IFC_SCHEMA_DIR` set
//! all are required, otherwise the checks that need the other two are skipped.
//!
//! With `ARC_IFC_SCHEMA_DUMP=<file>` the tables are written as JSON for
//! `tools/ifc-oracle/schema_diff.py`.

// Test helpers report skips on the terminal and stop on malformed tables.
#![allow(clippy::print_stderr, clippy::unwrap_used)]

use arc_io_ifc::Schema;
use arc_io_ifc::schema::{AggregateKind, Bound, Inverse, Named, SchemaTables, TypeRef};
use serde_json::{Value, json};

const SCHEMAS: [(Schema, &str); 3] = [
    (Schema::Ifc2x3, "IFC2X3"),
    (Schema::Ifc4, "IFC4"),
    (Schema::Ifc4x3, "IFC4X3"),
];

/// The tables of the schemas that are present. Those of IFC4X3 are stored in the repository and
/// must be; the IFC2X3 and IFC4 tables are generated locally, and without them the tests that need
/// them skip (with `ARC_IFC_SCHEMA_DIR` set they are required).
fn tables() -> Vec<(&'static str, &'static SchemaTables)> {
    let found: Vec<_> = SCHEMAS
        .iter()
        .filter_map(|(s, key)| SchemaTables::of(s).map(|t| (*key, t)))
        .collect();
    assert!(
        found.iter().any(|(k, _)| *k == "IFC4X3"),
        "the IFC4X3 tables are part of the repository"
    );
    if found.len() < SCHEMAS.len() {
        assert!(
            std::env::var_os("ARC_IFC_SCHEMA_DIR").is_none(),
            "ARC_IFC_SCHEMA_DIR is set but the tables are not generated: run cargo xtask ifc-schema"
        );
        eprintln!("note: IFC2X3 or IFC4 tables not generated (cargo xtask ifc-schema)");
    }
    found
}

fn of<'a>(all: &[(&str, &'a SchemaTables)], key: &str) -> Option<&'a SchemaTables> {
    all.iter().find(|(k, _)| *k == key).map(|(_, t)| *t)
}

#[test]
fn tables_are_sorted_and_consistent() {
    for (key, t) in tables() {
        let upper = |n: &str| n.to_ascii_uppercase();
        assert!(
            t.entities
                .windows(2)
                .all(|w| upper(w[0].name) < upper(w[1].name)),
            "{key}"
        );
        assert!(
            t.enumerations
                .windows(2)
                .all(|w| upper(w[0].name) < upper(w[1].name))
        );
        for (i, e) in t.entities.iter().enumerate() {
            let i = u16::try_from(i).unwrap();
            assert_eq!(t.entity_index(&upper(e.name)), Some(i));
            assert_eq!(t.find(&e.name.to_ascii_lowercase()), Some(Named::Entity(i)));
            for &sub in e.one_of {
                assert_eq!(
                    t.entities[usize::from(sub)].supertype,
                    Some(i),
                    "{key} {}",
                    e.name
                );
            }
        }
    }
}

#[test]
fn known_entities_resolve() {
    let all = tables();
    let ifc4x3 = of(&all, "IFC4X3").unwrap();
    assert_eq!(ifc4x3.name, "IFC4X3_ADD2");
    assert!(ifc4x3.entity("IfcDoorStyle").is_none());
    assert!(ifc4x3.entity("IfcAlignment").is_some());
    let wall = ifc4x3.entity_index("IFCWALL").unwrap();
    assert!(ifc4x3.is_subtype_of(wall, ifc4x3.entity_index("IfcRoot").unwrap()));
    assert!(ifc4x3.enumeration("IfcWallTypeEnum").is_some());
    let Some(ifc4) = of(&all, "IFC4") else { return };
    assert_eq!(ifc4.name, "IFC4");
    let wall = ifc4.entity_index("IFCWALL").unwrap();
    let root = ifc4.entity_index("IfcRoot").unwrap();
    assert!(ifc4.is_subtype_of(wall, root));
    let positions = ifc4.positions(wall);
    let names: Vec<_> = positions.iter().map(|p| p.attribute.name).collect();
    assert_eq!(names[0], "GlobalId");
    assert_eq!(names.last(), Some(&"PredefinedType"));
    assert_eq!(names.len(), 9);
    // IfcSIUnit re-declares the dimensions of IfcNamedUnit as derived.
    let si = ifc4.entity_index("IfcSIUnit").unwrap();
    let derived: Vec<_> = ifc4
        .positions(si)
        .iter()
        .map(|p| (p.attribute.name, p.derived))
        .collect();
    assert_eq!(derived[0], ("Dimensions", true));
    assert!(
        ifc4.enumeration("IfcWallTypeEnum")
            .unwrap()
            .contains("partitioning")
    );
    assert!(ifc4.function("IfcCorrectDimensions").is_some());
    assert!(ifc4.rule("IfcSingleProjectInstance").is_some());
    assert!(ifc4.entity("IfcDoorStyle").is_some());
}

fn bound(b: Bound) -> Value {
    match b {
        Bound::Value(v) => json!(v),
        Bound::Unbounded => Value::Null,
        Bound::Expression(e) => json!(e),
    }
}

fn type_name(t: &SchemaTables, ty: TypeRef) -> Value {
    let name = |n| match n {
        Named::Entity(i) => t.entities[usize::from(i)].name,
        Named::Defined(i) => t.defined_types[usize::from(i)].name,
        Named::Enumeration(i) => t.enumerations[usize::from(i)].name,
        Named::Select(i) => t.selects[usize::from(i)].name,
    };
    match ty {
        TypeRef::Named(n) => json!(name(n)),
        TypeRef::Aggregate(a) => json!({
            "kind": format!("{:?}", a.kind).to_ascii_uppercase(),
            "lower": bound(a.lower), "upper": bound(a.upper),
            "unique": a.unique, "optional": a.optional,
            "element": type_name(t, a.element),
        }),
        other => json!(format!("{other:?}").to_ascii_uppercase()),
    }
}

fn inverse(t: &SchemaTables, i: &Inverse) -> Value {
    let (kind, lower, upper) = match i.aggregate {
        Some(a) => (
            if a.kind == AggregateKind::Bag {
                "BAG"
            } else {
                "SET"
            },
            bound(a.lower),
            bound(a.upper),
        ),
        None => ("", json!(1), json!(1)),
    };
    json!({"name": i.name, "entity": t.entities[usize::from(i.entity)].name,
           "attribute": i.attribute, "kind": kind, "lower": lower, "upper": upper})
}

/// The tables as JSON in the shape `tools/ifc-oracle/schema_diff.py` reads, with the record
/// positions, inverse attributes, enumerations and selects added.
fn dump(t: &SchemaTables) -> Value {
    let mut entities = serde_json::Map::new();
    for (i, e) in t.entities.iter().enumerate() {
        let positions = t.positions(u16::try_from(i).unwrap());
        entities.insert(e.name.to_owned(), json!({
            "supertype": e.supertype.map(|s| t.entities[usize::from(s)].name),
            "abstract": e.is_abstract,
            "attributes": e.attributes.iter().map(|a| json!({
                "name": a.name, "optional": a.optional, "type": type_name(t, a.ty)})).collect::<Vec<_>>(),
            "positions": positions.iter().map(|p| json!([p.attribute.name, p.derived])).collect::<Vec<_>>(),
            "inverses": e.inverses.iter().map(|i| inverse(t, i)).collect::<Vec<_>>(),
        }));
    }
    let enumerations: serde_json::Map<_, _> = t
        .enumerations
        .iter()
        .map(|e| (e.name.to_owned(), json!(e.items)))
        .collect();
    let selects: serde_json::Map<_, _> = t
        .selects
        .iter()
        .map(|s| {
            let members: Vec<_> = s
                .members
                .iter()
                .map(|&m| type_name(t, TypeRef::Named(m)))
                .collect();
            (s.name.to_owned(), json!(members))
        })
        .collect();
    json!({"name": t.name, "entities": entities, "enumerations": enumerations, "selects": selects})
}

#[test]
fn dump_for_the_oracle() {
    let Some(path) = std::env::var_os("ARC_IFC_SCHEMA_DUMP") else {
        return;
    };
    let all = tables();
    let out: serde_json::Map<_, _> = all
        .iter()
        .map(|(k, t)| ((*k).to_owned(), dump(t)))
        .collect();
    std::fs::write(path, serde_json::to_string_pretty(&out).unwrap()).unwrap();
}

/// The IFC4 entities to which IFC4X3 appended optional attributes at the end are exactly those the
/// fallback maps with fewer values (`schema::fallback::IFC4_APPENDED`). Needs the IFC4 tables.
#[test]
fn the_entities_ifc4x3_appends_to_are_the_listed_ones() {
    let (Some(ifc4), Some(ifc4x3)) = (
        SchemaTables::of(&Schema::Ifc4),
        SchemaTables::of(&Schema::Ifc4x3),
    ) else {
        eprintln!("skipped: IFC4 tables not generated (cargo xtask ifc-schema)");
        return;
    };
    let names = |t: &SchemaTables, e: u16| -> Vec<(String, bool)> {
        t.positions(e)
            .iter()
            .map(|p| (p.attribute.name.to_ascii_uppercase(), p.attribute.optional))
            .collect()
    };
    let mut appended: Vec<String> = Vec::new();
    for (i, entity) in ifc4.entities.iter().enumerate() {
        let (Ok(i), Some(j)) = (u16::try_from(i), ifc4x3.entity_index(entity.name)) else {
            continue;
        };
        let (a, b) = (names(ifc4, i), names(ifc4x3, j));
        if a.len() < b.len()
            && a.iter().zip(&b).all(|(x, y)| x.0 == y.0)
            && b[a.len()..].iter().all(|x| x.1)
        {
            appended.push(entity.name.to_ascii_uppercase());
        }
    }
    // `IfcObjectPlacement` is abstract and has no record of its own; its subtypes are not appended
    // (`IfcGridPlacement` gained an attribute in front, which the fallback does not map).
    appended.retain(|n| n != "IFCOBJECTPLACEMENT");
    let mut listed: Vec<String> = arc_io_ifc::schema::fallback::IFC4_APPENDED
        .iter()
        .map(|n| (*n).to_owned())
        .collect();
    appended.sort();
    listed.sort();
    assert_eq!(appended, listed);
}
