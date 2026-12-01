//! IFC4 and IFC2X3 files read through the IFC4X3 tables (ADR-0018).
//!
//! The tables of IFC4 and IFC2X3 are generated locally and are not part of a distributed build.
//! Without them the tables of IFC4X3, which extends IFC4, stand in for the file's own: the same
//! entities, attributes, enumerations and rules, read at the positions IFC4X3 declares. The
//! mapping is not exact, so no record is read through it unless it can be shown to have the layout
//! IFC4X3 declares, and every place where it is not exact is reported:
//!
//! - an entity that IFC4X3 does not declare is not mapped ([`ENTITY_UNMAPPED`]);
//! - a record whose number of values differs from the attributes of its IFC4X3 entity is not
//!   mapped ([`ATTRIBUTE_COUNT`]); the one exception is an IFC4 record of one of the entities
//!   listed in [`IFC4_APPENDED`] that lacks optional attributes IFC4X3 appended, which are read as
//!   omitted ([`ATTRIBUTE_APPENDED`]);
//! - a record with a value that is not of the kind IFC4X3 declares at its position, such as an
//!   enumeration item IFC4X3 does not list, is not mapped ([`VALUE_SHAPE`]); a renamed or moved
//!   attribute of the same count shows itself this way.
//!
//! A record that is not mapped reads as if the entity were unknown: the typed views keep it as a
//! generic instance and the checks do not evaluate it. A build that has the file's own tables uses
//! them and does none of this, unless [`IfcFile::set_ifc4x3_fallback`] asks for it.

use std::collections::BTreeMap;

use arc_base::{Cancel, Result};

use crate::model::{IfcFile, Instance, Parameter, Record, Schema};

use super::{Named, SchemaTables, TypeRef};

/// The entity of a record is not declared in IFC4X3.
pub const ENTITY_UNMAPPED: &str = "io.ifc.fallback_entity_unmapped";
/// A record has a different number of values than its entity has attributes in IFC4X3.
pub const ATTRIBUTE_COUNT: &str = "io.ifc.fallback_attribute_count";
/// An IFC4 record lacks optional attributes that IFC4X3 appended; they read as omitted.
pub const ATTRIBUTE_APPENDED: &str = "io.ifc.fallback_attribute_appended";
/// A value is not of the kind IFC4X3 declares at its position.
pub const VALUE_SHAPE: &str = "io.ifc.fallback_value_shape";

/// The IFC4 entities to which IFC4X3 appended optional attributes at the end, found by comparing the
/// IFC4 and IFC4X3 tables (a test does so again wherever the IFC4 tables are generated). A shorter
/// record of any other entity cannot be told from one whose attributes IFC4X3 inserted earlier or
/// in a supertype, so it is not mapped.
pub const IFC4_APPENDED: &[&str] = &[
    "IFCANNOTATION",
    "IFCCARTESIANPOINTLIST2D",
    "IFCCARTESIANPOINTLIST3D",
    "IFCDERIVEDUNIT",
    "IFCRELINTERFERESELEMENTS",
    "IFCVIRTUALELEMENT",
];

/// The most distinct mismatches [`IfcFile::fallback_mismatches`] lists; counts stay exact.
pub const MAX_MISMATCHES: usize = 1_000;

/// Where the tables of a file come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TablesSource {
    /// No tables: the schema is unknown or its tables are not in this build.
    Absent,
    /// The tables of the file's own schema.
    Own,
    /// The tables of IFC4X3, standing in for those of an IFC4 or IFC2X3 file. Results hold for
    /// IFC4X3 and are exact only where [`FallbackMismatch`] lists nothing.
    Ifc4x3Fallback,
}

/// One place where the IFC4X3 tables do not map the file exactly, aggregated per code, entity and
/// attribute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FallbackMismatch {
    /// The stable code: [`ENTITY_UNMAPPED`], [`ATTRIBUTE_COUNT`], [`ATTRIBUTE_APPENDED`] or
    /// [`VALUE_SHAPE`].
    pub code: &'static str,
    /// The entity as written in the file, upper case.
    pub entity: String,
    /// The attribute of IFC4X3 for [`VALUE_SHAPE`], otherwise `None`.
    pub attribute: Option<&'static str>,
    /// The number of values IFC4X3 declares, for the two count codes.
    pub expected: Option<u64>,
    /// The number of values the first record has, for the two count codes.
    pub found: Option<u64>,
    /// The number of records concerned.
    pub instances: u64,
    /// The name of the first instance concerned.
    pub first_instance: u64,
}

/// How one record fares against the IFC4X3 declaration of its entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Assessment {
    Mapped,
    Appended { expected: usize, found: usize },
    Count { expected: usize, found: usize },
    Shape { attribute: &'static str },
}

impl Assessment {
    pub(crate) fn usable(self) -> bool {
        matches!(self, Self::Mapped | Self::Appended { .. })
    }
}

impl SchemaTables {
    /// The tables of IFC4X3, which stand in for IFC4 and IFC2X3; `None` when this build lacks
    /// them.
    #[must_use]
    pub fn ifc4x3() -> Option<&'static Self> {
        Self::of(&Schema::Ifc4x3)
    }

    /// The number of values a record of `entity` holds: the explicit attributes of the entity and
    /// its supertypes, derived re-declarations included.
    #[must_use]
    pub fn attribute_count(&self, entity: u16) -> usize {
        self.supertypes(entity)
            .filter_map(|e| self.entities.get(usize::from(e)))
            .map(|e| e.attributes.len())
            .sum()
    }
}

impl IfcFile {
    /// Makes an IFC4 or IFC2X3 file use the IFC4X3 tables even where the tables of its own schema
    /// are present, as a distributed build reads it. It has no effect on a file of another
    /// schema. Off by default.
    pub fn set_ifc4x3_fallback(&mut self, on: bool) {
        self.tables_forced = on;
    }

    /// Where [`IfcFile::tables`] come from.
    #[must_use]
    pub fn tables_source(&self) -> TablesSource {
        let own = SchemaTables::of(&self.schema);
        let eligible = matches!(self.schema, Schema::Ifc2x3 | Schema::Ifc4);
        if eligible && (self.tables_forced || own.is_none()) && SchemaTables::ifc4x3().is_some() {
            TablesSource::Ifc4x3Fallback
        } else if own.is_some() {
            TablesSource::Own
        } else {
            TablesSource::Absent
        }
    }

    /// The tables a record of `entity` is read through, when it may be read at the positions
    /// they give: the entity is declared, and under the fallback the record has the IFC4X3
    /// layout. `complex` is set for a part of a complex instance, which holds only the attributes
    /// its entity declares.
    pub(crate) fn mapped_entity(
        &self,
        record: &Record,
        complex: bool,
    ) -> Option<(&'static SchemaTables, u16)> {
        let tables = self.tables()?;
        let entity = tables.entity_index(&record.type_name)?;
        if self.tables_source() == TablesSource::Ifc4x3Fallback
            && !assess(tables, &self.schema, entity, record, complex).usable()
        {
            return None;
        }
        Some((tables, entity))
    }

    /// Whether every record of the instance may be read through the tables; always true with the
    /// tables of the file's own schema.
    pub(crate) fn instance_usable(&self, instance: &Instance) -> bool {
        if self.tables_source() != TablesSource::Ifc4x3Fallback {
            return true;
        }
        let complex = instance.records.len() > 1;
        instance
            .records
            .iter()
            .all(|r| self.mapped_entity(r, complex).is_some())
    }

    /// The places where the IFC4X3 tables do not map this file exactly, in order of first
    /// occurrence; empty when the file is read through its own tables. At most
    /// [`MAX_MISMATCHES`] distinct entries are listed, the counts of those are exact.
    ///
    /// # Errors
    ///
    /// `base.cancelled` when cancelled.
    pub fn fallback_mismatches(&self, cancel: &Cancel) -> Result<Vec<FallbackMismatch>> {
        let (TablesSource::Ifc4x3Fallback, Some(tables)) = (self.tables_source(), self.tables())
        else {
            return Ok(Vec::new());
        };
        let mut seen: BTreeMap<(&'static str, String, &'static str), usize> = BTreeMap::new();
        let mut out: Vec<FallbackMismatch> = Vec::new();
        for instance in self.instances() {
            cancel.check()?;
            let complex = instance.records.len() > 1;
            for record in &instance.records {
                let found = to_u64(record.parameters.len());
                let (code, attribute, expected) = match tables.entity_index(&record.type_name) {
                    None => (ENTITY_UNMAPPED, "", None),
                    Some(entity) => match assess(tables, &self.schema, entity, record, complex) {
                        Assessment::Mapped => continue,
                        Assessment::Appended { expected, .. } => {
                            (ATTRIBUTE_APPENDED, "", Some(to_u64(expected)))
                        }
                        Assessment::Count { expected, .. } => {
                            (ATTRIBUTE_COUNT, "", Some(to_u64(expected)))
                        }
                        Assessment::Shape { attribute } => (VALUE_SHAPE, attribute, None),
                    },
                };
                let key = (code, record.type_name.clone(), attribute);
                if let Some(&i) = seen.get(&key) {
                    if let Some(m) = out.get_mut(i) {
                        m.instances = m.instances.saturating_add(1);
                    }
                    continue;
                }
                if out.len() >= MAX_MISMATCHES {
                    continue;
                }
                seen.insert(key, out.len());
                let counted = matches!(code, ATTRIBUTE_COUNT | ATTRIBUTE_APPENDED);
                out.push(FallbackMismatch {
                    code,
                    entity: record.type_name.clone(),
                    attribute: (!attribute.is_empty()).then_some(attribute),
                    expected,
                    found: counted.then_some(found),
                    instances: 1,
                    first_instance: instance.name,
                });
            }
        }
        Ok(out)
    }
}

fn to_u64(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

/// Judges a record of `entity` against the IFC4X3 declaration, without tables of the file's own
/// schema to compare with: by its number of values and by the kind of each value.
pub(crate) fn assess(
    tables: &SchemaTables,
    schema: &Schema,
    entity: u16,
    record: &Record,
    complex: bool,
) -> Assessment {
    let found = record.parameters.len();
    if complex {
        // The parts of a complex instance hold their own attributes only; their kinds are not
        // compared.
        let expected = tables
            .entities
            .get(usize::from(entity))
            .map_or(0, |e| e.attributes.len());
        return if expected == found {
            Assessment::Mapped
        } else {
            Assessment::Count { expected, found }
        };
    }
    let positions = tables.positions(entity);
    let expected = positions.len();
    let appended = found < expected
        && *schema == Schema::Ifc4
        && tables
            .entities
            .get(usize::from(entity))
            .is_some_and(|e| IFC4_APPENDED.iter().any(|n| e.name.eq_ignore_ascii_case(n)))
        && positions.iter().skip(found).all(|p| p.attribute.optional);
    if found != expected && !appended {
        return Assessment::Count { expected, found };
    }
    for (position, parameter) in positions.iter().zip(&record.parameters) {
        let derived = matches!(parameter, Parameter::Derived);
        if derived != position.derived && !matches!(parameter, Parameter::Omitted) {
            return Assessment::Shape {
                attribute: position.attribute.name,
            };
        }
        if !shape_ok(tables, position.attribute.ty, parameter, 0) {
            return Assessment::Shape {
                attribute: position.attribute.name,
            };
        }
    }
    if appended {
        Assessment::Appended { expected, found }
    } else {
        Assessment::Mapped
    }
}

/// Whether a value can be of the declared type: its kind, and for an enumeration its item. Lists
/// are judged by their first item.
fn shape_ok(tables: &SchemaTables, ty: TypeRef, parameter: &Parameter, depth: u32) -> bool {
    if matches!(parameter, Parameter::Omitted | Parameter::Derived) {
        return true;
    }
    let ty = tables.underlying(ty);
    if let Parameter::Typed { value, .. } = parameter
        && !matches!(ty, TypeRef::Named(Named::Select(_)))
    {
        // A measure wrapper where the schema declares the bare type: the layout is the same.
        return shape_ok(tables, ty, value, depth + 1);
    }
    match ty {
        TypeRef::Integer => matches!(parameter, Parameter::Integer(_)),
        TypeRef::Real | TypeRef::Number => {
            matches!(parameter, Parameter::Integer(_) | Parameter::Real(_))
        }
        TypeRef::Boolean => {
            matches!(parameter, Parameter::Enumeration(e) if matches!(e.to_ascii_uppercase().as_str(), "T" | "F"))
        }
        TypeRef::Logical => {
            matches!(parameter, Parameter::Enumeration(e) if matches!(e.to_ascii_uppercase().as_str(), "T" | "F" | "U"))
        }
        TypeRef::String { .. } => matches!(parameter, Parameter::Text(_)),
        TypeRef::Binary { .. } => matches!(parameter, Parameter::Binary(_)),
        TypeRef::Named(Named::Entity(_)) => matches!(parameter, Parameter::Reference(_)),
        TypeRef::Named(Named::Enumeration(i)) => match parameter {
            Parameter::Enumeration(item) => tables
                .enumerations
                .get(usize::from(i))
                .is_some_and(|e| e.contains(item)),
            _ => false,
        },
        TypeRef::Named(Named::Select(_) | Named::Defined(_)) => true,
        TypeRef::Aggregate(aggregate) => match parameter {
            Parameter::List(items) => {
                depth > 8
                    || items
                        .first()
                        .is_none_or(|first| shape_ok(tables, aggregate.element, first, depth + 1))
            }
            _ => false,
        },
    }
}
