//! One object of a drawing as DXF records, for programs that read and change objects by group code.
//!
//! The records are those the export writes for the object and the import reads for it, so a program
//! sees the same groups as in a file. Lengths are those of the container of the object. Handles of
//! other records, and the owner, are left out: they exist only in a file.

use std::collections::BTreeMap;

use arc_base::{Error, Limits, ObjectId, Result};
use arc_command::Context;
use arc_doc::link::LINK_TYPE;
use arc_doc::{FieldPath, Snapshot, Value};
use arc_draft::array::ARRAY;
use arc_draft::attribute::of_block;
use arc_draft::style::{DIM_STYLE, TEXT_STYLE};
use arc_draft::types::{BLOCK, ENTITIES, LAYER, LINETYPE, SpaceUnit};
use arc_io_dxf::{Drawing, Entity, EntityKind, Handle, PreservedRecord};

use crate::apply::Applier;
use crate::error::codes;
use crate::export::{Exporter, block_names, extended_of, invalid, named};
use crate::fields::Reader;
use crate::map_tables::{default_dim_style, default_layer, default_text_style};
use crate::mapper::Mapper;
use crate::plan::{
    Appearance, AttributeSpec, BlockSpec, Container, EntitySpec, ExternalSpec, ImportOptions,
    InsertSpec, LinetypeSpec, Op, Shape,
};
use crate::records;

fn unsupported(kind: &str) -> Error {
    Error::new(codes::OBJECT_UNSUPPORTED).with_arg("kind", kind)
}

/// Reads objects of one snapshot as records.
pub struct ObjectReader<'a> {
    exporter: Exporter<'a>,
}

impl<'a> ObjectReader<'a> {
    /// A reader of the objects of `snapshot`.
    #[must_use]
    pub fn new(snapshot: &'a Snapshot) -> Self {
        Self {
            exporter: Exporter::new(snapshot, &Limits::DEFAULT, false),
        }
    }

    /// The records of the object `id`: its own, then those of its attributes. `handle` is written in the
    /// first one. Extended data is read only when `xdata` says so, because that costs time proportional
    /// to the foreign rows of the document. Empty for an object that has no single record, such as an
    /// associative array, or that is not drawn.
    ///
    /// # Errors
    ///
    /// The errors of the document for an object that is not live, and `draft.dxf.document_invalid` for a
    /// stored object that does not have the shape of its type.
    pub fn read(
        &mut self,
        id: ObjectId,
        handle: Option<Handle>,
        xdata: bool,
    ) -> Result<Vec<PreservedRecord>> {
        let Some(mut entity) = self.entity(id)? else {
            return Ok(Vec::new());
        };
        if xdata {
            entity.xdata = extended_of(self.exporter.snapshot, id);
        }
        let mut records = arc_io_dxf::entity_records(&entity)?;
        for (at, record) in records.iter_mut().enumerate() {
            let end = record.groups.iter().position(|g| g.code == 1001);
            let end = end.unwrap_or(record.groups.len());
            let tail = record.groups.split_off(end);
            record
                .groups
                .retain(|g| g.code != 5 && !records::is_handle_code(g.code));
            if let Some(handle) = handle.filter(|_| at == 0) {
                let group = arc_io_dxf::Group::text(5, handle.to_hex());
                record.groups.insert(0, group);
            }
            record.groups.extend(tail);
        }
        Ok(records)
    }

    fn entity(&mut self, id: ObjectId) -> Result<Option<Entity>> {
        let snapshot = self.exporter.snapshot;
        let at = snapshot.resolve(id)?;
        let Some(key) = snapshot.type_key(at).map(arc_doc::TypeKey::as_str) else {
            return Ok(None);
        };
        if key == ARRAY || !ENTITIES.contains(&key) {
            return Ok(None);
        }
        let object = snapshot.get(at)?;
        let reader = Reader::new(snapshot.registry(), key, &object.values);
        self.exporter.entity(key, &reader, Handle::default(), id)
    }
}

/// Gives the mapper the names of the layers and styles of the document.
fn known(mapper: &mut Mapper<'_>, snapshot: &Snapshot) {
    for (_, name) in named(snapshot, LAYER) {
        mapper.layers.add(&name, default_layer(&name));
    }
    for (_, name) in named(snapshot, TEXT_STYLE) {
        mapper.text_styles.add(&name, default_text_style(&name));
    }
    for (_, name) in named(snapshot, DIM_STYLE) {
        mapper.dim_styles.add(&name, default_dim_style(&name));
    }
    for (_, name) in named(snapshot, LINETYPE) {
        let spec = LinetypeSpec {
            name: name.clone(),
            description: String::new(),
            elements: Vec::new(),
            xdata: Vec::new(),
            source: None,
        };
        mapper.linetypes.add(&name, spec);
    }
}

/// The block that a reference in `entity` names, for the mapper.
fn known_block(mapper: &mut Mapper<'_>, snapshot: &Snapshot, entity: &Entity) -> Result<()> {
    let EntityKind::Insert(insert) = &entity.kind else {
        return Ok(());
    };
    let found = block_names(snapshot)
        .into_iter()
        .find(|(_, name)| name.to_lowercase() == insert.block.to_lowercase());
    let Some((id, name)) = found else {
        return Err(Error::new(codes::OBJECT_BLOCK_UNKNOWN).with_arg("name", insert.block.as_str()));
    };
    let handle = snapshot.resolve(id)?;
    let external = snapshot.type_key(handle).map(arc_doc::TypeKey::as_str) == Some(LINK_TYPE);
    let object = snapshot.get(handle)?;
    let reader = Reader::new(snapshot.registry(), BLOCK, &object.values);
    let mut spec = BlockSpec {
        name: name.clone(),
        base: arc_base::math::Point2::origin(),
        unit: SpaceUnit::Unitless,
        attributes: Vec::new(),
        external: external.then(|| ExternalSpec {
            path: String::new(),
            overlay: false,
        }),
        xdata: Vec::new(),
        source: None,
    };
    if !external {
        if let Some(Value::Point2(base)) = reader.get("base_point") {
            spec.base = *base;
        }
        spec.attributes = of_block(&object.values)
            .into_iter()
            .map(|a| AttributeSpec {
                tag: a.tag,
                prompt: None,
                default: None,
                constant: a.constant,
                invisible: a.invisible,
                preset: a.preset,
                position: a.position,
                height: a.format.height,
                rotation: a.format.rotation,
                width_factor: 1.0,
                oblique: 0.0,
                align: (a.format.halign, a.format.valign),
                style: None,
            })
            .collect();
    }
    mapper.blocks.add(&name, spec);
    Ok(())
}

/// What the records of one object say.
struct Read {
    /// The layers and styles that the document does not have.
    definitions: Vec<Op>,
    appearance: Appearance,
    /// `None` when the import has no shape for the record.
    shape: Option<EntitySpec>,
}

fn read(snapshot: &Snapshot, records: &[PreservedRecord]) -> Result<Read> {
    let mut entity = arc_io_dxf::entity_from_records(records, &Limits::DEFAULT)?;
    entity.head = arc_io_dxf::model::Head::default();
    if let EntityKind::Preserved(record) = &entity.kind
        && let Some(parts) = record.entity_parts()
    {
        entity.props = parts.props;
    }
    let (drawing, options) = (Drawing::default(), ImportOptions::default());
    let mut mapper = Mapper::new(&drawing, &options);
    known(&mut mapper, snapshot);
    known_block(&mut mapper, snapshot, &entity)?;
    let before = [
        mapper.layers.items.len(),
        mapper.text_styles.items.len(),
        mapper.dim_styles.items.len(),
    ];
    let appearance = mapper.appearance(&entity, 1.0, &[]);
    mapper.add_entity(&entity, &Container::Space, 1.0);
    if mapper.entities.len() > 1 {
        return Err(unsupported("MINSERT"));
    }
    let shape = mapper.entities.pop().map(|(_, spec)| spec);
    let mut definitions = Vec::new();
    let new = mapper.layers.items.into_iter().skip(before[0]);
    definitions.extend(new.map(Op::Layer));
    let new = mapper.text_styles.items.into_iter().skip(before[1]);
    definitions.extend(new.map(Op::TextStyle));
    let new = mapper.dim_styles.items.into_iter().skip(before[2]);
    definitions.extend(new.map(Op::DimStyle));
    Ok(Read {
        definitions,
        appearance,
        shape,
    })
}

/// The applier for `owner`, with the definitions that `read` adds created.
fn applier<'c, 'a>(
    ctx: &'c mut Context<'a>,
    owner: ObjectId,
    read: &Read,
) -> Result<Applier<'c, 'a>> {
    let snapshot = ctx.txn()?.snapshot().clone();
    let mut applier = Applier::new(ctx, snapshot, owner, "", "");
    if let Some(Shape::Insert(InsertSpec { block, .. })) = read.shape.as_ref().map(|s| &s.shape) {
        for (id, name) in block_names(&applier.snapshot) {
            if name != *block {
                continue;
            }
            let at = applier.snapshot.resolve(id)?;
            let key = applier.snapshot.type_key(at).map(arc_doc::TypeKey::as_str);
            let ids = if key == Some(LINK_TYPE) {
                &mut applier.ids.externals
            } else {
                &mut applier.ids.blocks
            };
            ids.insert(name.to_lowercase(), id);
        }
    }
    for op in &read.definitions {
        applier.op(op, &BTreeMap::new())?;
    }
    Ok(applier)
}

/// Creates the object that `records` describe in the space or block `owner`, in front of the others. A
/// layer or style the document does not have is created, as an import does.
///
/// # Errors
///
/// `draft.dxf.object_unsupported` for a record the drafting model has no object for,
/// `draft.dxf.object_block_unknown` for a reference to a block the document does not have, the errors of
/// [`arc_io_dxf::entity_from_records`] and those of the transaction.
pub fn create_object(
    ctx: &mut Context<'_>,
    owner: ObjectId,
    records: &[PreservedRecord],
) -> Result<ObjectId> {
    let snapshot = ctx.txn()?.snapshot().clone();
    let read = read(&snapshot, records)?;
    let Some(spec) = &read.shape else {
        return Err(unsupported(records.first().map_or("", |r| &r.kind)));
    };
    let mut applier = applier(ctx, owner, &read)?;
    applier.entity(&Container::Space, spec)?;
    let created = applier.applied.created.last().map(|c| c.id);
    created.ok_or_else(|| invalid("object"))
}

/// Changes the object `id` to what `records` say. Only the values that the records change are written, so
/// what the groups cannot express, such as the objects a hatch follows, stays as it is. Extended data is
/// replaced when the records have any.
///
/// # Errors
///
/// `draft.dxf.object_unsupported` when the records describe another type of object or change what the
/// drafting model does not read from them; otherwise as [`create_object`].
pub fn change_object(
    ctx: &mut Context<'_>,
    id: ObjectId,
    records: &[PreservedRecord],
) -> Result<()> {
    let snapshot = ctx.txn()?.snapshot().clone();
    let old = ObjectReader::new(&snapshot).read(id, None, false)?;
    let kind = records.first().map_or("", |r| &r.kind);
    if old.first().map(|r| r.kind.as_str()) != Some(kind) {
        return Err(unsupported(kind));
    }
    let (was, mut now) = (read(&snapshot, &old)?, read(&snapshot, records)?);
    // An object without a layer or style reads as if it had the standard one, which may not exist.
    now.definitions.retain(|op| !was.definitions.contains(op));
    let object = snapshot.get(snapshot.resolve(id)?)?;
    let owner = object.header.owner.ok_or_else(|| invalid("owner"))?;
    let key = snapshot.type_key(snapshot.resolve(id)?);
    let key = key.ok_or_else(|| invalid("type"))?.as_str().to_owned();
    let mut applier = applier(ctx, owner, &now)?;
    let changes = {
        let mut values = |read: &Read| -> Result<_> {
            let mut builder = match &read.shape {
                Some(spec) => {
                    let (found, builder) = applier.shape(&spec.shape)?;
                    if found != key {
                        return Err(unsupported(kind));
                    }
                    builder
                }
                // Only the common values can change.
                None if own_groups(&old) == own_groups(records) => applier.builder(&key),
                None => return Err(unsupported(kind)),
            };
            let look = read.shape.as_ref().map(|s| &s.appearance);
            applier.common(&mut builder, look.unwrap_or(&read.appearance))?;
            Ok(builder)
        };
        let (was, now) = (values(&was)?, values(&now)?);
        now.changes(&was)
    };
    for (name, value) in changes {
        applier.ctx.txn()?.modify(id, FieldPath::new(name), value)?;
    }
    if let Some(spec) = now.shape.filter(|spec| !spec.xdata.is_empty()) {
        applier.extended(id, &spec.xdata, None)?;
    }
    Ok(())
}

/// The groups after the common ones.
fn own_groups(records: &[PreservedRecord]) -> Vec<arc_io_dxf::Group> {
    let own = |r: &PreservedRecord| r.entity_parts().map(|parts| parts.body);
    records.iter().filter_map(own).flatten().collect()
}
