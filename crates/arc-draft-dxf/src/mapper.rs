//! The import mapper: walks a drawing and fills the plan. The tables, entities, text and hatch
//! mappings are in the sibling modules; this one holds the shared state and the orchestration.

use std::collections::{BTreeMap, BTreeSet};

use arc_draft::types::SpaceUnit;
use arc_draft::validate::DEFAULT_MAX_NESTING;
use arc_io_dxf::loss::{Argument, LossReport, Reason};
use arc_io_dxf::model::{HeaderVariable, XData};
use arc_io_dxf::{Drawing, Entity, EntityKind, Group, Handle, PreservedRecord, Value};

use crate::annotation_styles::FileStyles;
use crate::arc_data::ArcData;
use crate::depth::too_deep;
use crate::error::reasons;
use crate::header;
use crate::images::FileImages;
use crate::plan::{
    Appearance, BlockSpec, Container, DimStyleSpec, EntitySpec, FOREIGN_APPID, FOREIGN_CLASS,
    FOREIGN_DICTIONARY, FOREIGN_ENTITY, FOREIGN_HEADER, FOREIGN_OBJECT, ForeignSpec, ImportOptions,
    LayerSpec, LayoutSpec, LeaderStyleSpec, LinetypeSpec, MAX_FOREIGN_RECORDS,
    MAX_HEADER_VARIABLES, NamedSource, Op, Plan, Shape, TableStyleSpec, TextStyleSpec,
    ViewportSpec, encode_record,
};
use crate::records;
use crate::report::Reporter;
use crate::units;

/// Definitions of one kind, found by case-insensitive name (DXF names do not distinguish case).
#[derive(Debug)]
pub(crate) struct Defs<T> {
    pub(crate) items: Vec<T>,
    index: BTreeMap<String, usize>,
}

impl<T> Default for Defs<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            index: BTreeMap::new(),
        }
    }
}

impl<T> Defs<T> {
    pub(crate) fn find(&self, name: &str) -> Option<&T> {
        self.index
            .get(&name.to_lowercase())
            .and_then(|i| self.items.get(*i))
    }

    /// Adds `item` under `name` unless a definition of that name exists; whether it was added.
    pub(crate) fn add(&mut self, name: &str, item: T) -> bool {
        let key = name.to_lowercase();
        if self.index.contains_key(&key) {
            return false;
        }
        self.index.insert(key, self.items.len());
        self.items.push(item);
        true
    }
}

/// The result of mapping the shape of an entity: the shape and the z coordinates it dropped.
pub(crate) struct Built {
    pub(crate) shape: crate::plan::Shape,
    pub(crate) z: Vec<f64>,
}

impl Built {
    pub(crate) fn with_z(shape: crate::plan::Shape, z: Vec<f64>) -> Option<Self> {
        Some(Self { shape, z })
    }
}

pub(crate) struct Mapper<'a> {
    pub(crate) d: &'a Drawing,
    pub(crate) o: &'a ImportOptions,
    pub(crate) rep: Reporter,
    pub(crate) source_unit: i64,
    pub(crate) factor: f64,
    pub(crate) layers: Defs<LayerSpec>,
    pub(crate) linetypes: Defs<LinetypeSpec>,
    pub(crate) text_styles: Defs<TextStyleSpec>,
    pub(crate) dim_styles: Defs<DimStyleSpec>,
    pub(crate) blocks: Defs<BlockSpec>,
    pub(crate) leader_styles: Defs<LeaderStyleSpec>,
    pub(crate) table_styles: Defs<TableStyleSpec>,
    pub(crate) styles: FileStyles,
    pub(crate) style_by_handle: BTreeMap<u64, String>,
    pub(crate) layouts: Vec<LayoutSpec>,
    pub(crate) viewports: Vec<(Container, ViewportSpec)>,
    /// The positions among the file's objects of the LAYOUT objects that became layouts.
    pub(crate) mapped_layouts: BTreeSet<usize>,
    pub(crate) entities: Vec<(Container, EntitySpec)>,
    pub(crate) foreign: Vec<ForeignSpec>,
    pub(crate) edges: BTreeMap<String, BTreeSet<String>>,
    pub(crate) standard_linetypes: Vec<NamedSource>,
    /// The image definitions of the file and what the mapped images replace.
    pub(crate) images: FileImages,
    /// Rows of extended data kept on created objects (they share the row budget with `foreign`).
    pub(crate) extended_rows: u64,
    /// Encoded bytes of the extended data kept, over all objects.
    pub(crate) extended_bytes: u64,
}

/// The header variables the import consumes itself; every other one is kept as a foreign row.
const CONSUMED_HEADER: &[&str] = &["$INSUNITS"];

/// The node of a block definition in the reference graph, numbered from 1 in order of first use;
/// names are case insensitive, as the definitions are.
fn block_node(ids: &mut BTreeMap<String, usize>, name: &str) -> usize {
    let next = ids.len() + 1;
    *ids.entry(name.to_lowercase()).or_insert(next)
}

pub(crate) fn hex(handle: Option<Handle>) -> Option<String> {
    handle.map(Handle::to_hex)
}

pub(crate) fn extra_f64(extras: &[Group], code: i16) -> Option<f64> {
    extras
        .iter()
        .find(|g| g.code == code)
        .and_then(|g| match g.value {
            Value::Double(v) => Some(v),
            _ => None,
        })
}

pub(crate) fn extra_int(extras: &[Group], code: i16) -> Option<i64> {
    extras
        .iter()
        .find(|g| g.code == code)
        .and_then(|g| match g.value {
            Value::Int(v) => Some(v),
            Value::Bool(b) => Some(i64::from(b)),
            _ => None,
        })
}

impl<'a> Mapper<'a> {
    pub(crate) fn new(d: &'a Drawing, o: &'a ImportOptions) -> Self {
        Self {
            d,
            o,
            rep: Reporter::new(),
            source_unit: 0,
            factor: 1.0,
            layers: Defs::default(),
            linetypes: Defs::default(),
            text_styles: Defs::default(),
            dim_styles: Defs::default(),
            blocks: Defs::default(),
            leader_styles: Defs::default(),
            table_styles: Defs::default(),
            styles: FileStyles::of(d),
            style_by_handle: BTreeMap::new(),
            layouts: Vec::new(),
            viewports: Vec::new(),
            mapped_layouts: BTreeSet::new(),
            entities: Vec::new(),
            foreign: Vec::new(),
            edges: BTreeMap::new(),
            standard_linetypes: Vec::new(),
            images: FileImages::of(d),
            extended_rows: 0,
            extended_bytes: 0,
        }
    }

    /// Whether one more row fits the rows the import keeps (`MAX_FOREIGN_RECORDS` and the record
    /// bound of the limits, counting the extended data rows as well).
    pub(crate) fn room(&self) -> bool {
        let rows = u64::try_from(self.foreign.len()).unwrap_or(u64::MAX);
        let rows = rows.saturating_add(self.extended_rows);
        rows < u64::try_from(MAX_FOREIGN_RECORDS).unwrap_or(u64::MAX)
            && rows < self.o.limits.record_count
    }

    /// The extended data of a source record as the groups the object keeps. Over the per-object
    /// bound (`string_bytes` of the limits), over the total bound (`input_bytes`) or over the row
    /// bound, the data is not kept and reported (`draft.dxf.xdata_omitted`).
    pub(crate) fn extended(
        &mut self,
        xdata: &[XData],
        kind: &str,
        source: Option<Handle>,
    ) -> Vec<Group> {
        // The export writes the values of Arc again from the object.
        let kept = xdata.iter().filter(|x| x.app != crate::arc_data::APP);
        let kept: Vec<XData> = kept.cloned().collect();
        if kept.is_empty() {
            return Vec::new();
        }
        let groups = records::xdata_groups(&kept);
        if !records::xdata_well_formed(&groups, false) {
            self.rep
                .note(reasons::XDATA_OMITTED, kind, hex(source), &[]);
            return Vec::new();
        }
        let size = u64::try_from(
            encode_record(&PreservedRecord {
                kind: records::XDATA.to_owned(),
                groups: groups.clone(),
            })
            .len(),
        )
        .unwrap_or(u64::MAX);
        let total = self.extended_bytes.saturating_add(size);
        if size > self.o.limits.string_bytes || total > self.o.limits.input_bytes || !self.room() {
            self.note(reasons::XDATA_OMITTED, kind, source);
            return Vec::new();
        }
        self.extended_bytes = total;
        self.extended_rows += 1;
        groups
    }

    pub(crate) fn note(&mut self, reason: Reason, kind: &str, source: Option<Handle>) {
        self.rep.note(reason, kind, hex(source), &[]);
    }

    pub(crate) fn note_what(&mut self, reason: Reason, e: &Entity, what: &str) {
        self.rep.note(
            reason,
            e.kind.type_name(),
            hex(e.source_id()),
            &[("what", Argument::Text(what.to_owned()))],
        );
    }

    pub(crate) fn run(&mut self) {
        self.setup_units();
        self.map_tables();
        self.map_annotation_styles();
        self.map_blocks();
        self.map_model_space();
        self.map_layouts();
        self.limit_depth();
        self.skip_rest();
    }

    /// Drops the block references that would make a chain deeper than the drafting model allows
    /// (see [`crate::depth`]), notes each dropped reference and takes it back out of the mapped
    /// count.
    fn limit_depth(&mut self) {
        let limit = usize::try_from(DEFAULT_MAX_NESTING).unwrap_or(usize::MAX);
        let mut ids: BTreeMap<String, usize> = BTreeMap::new();
        let mut positions = Vec::new();
        let mut edges = Vec::new();
        for (at, (container, spec)) in self.entities.iter().enumerate() {
            let Shape::Insert(insert) = &spec.shape else {
                continue;
            };
            let from = match container {
                // Nothing refers to a space or a layout, so they are one root.
                Container::Space | Container::Layout(_) => 0,
                Container::Block(name) => block_node(&mut ids, name),
            };
            positions.push(at);
            edges.push((from, block_node(&mut ids, &insert.block)));
        }
        let flags = too_deep(ids.len() + 1, &edges, limit);
        let mut drop_at = vec![false; self.entities.len()];
        for (at, flag) in positions.into_iter().zip(flags) {
            if let Some(slot) = drop_at.get_mut(at) {
                *slot = flag;
            }
        }
        if !drop_at.contains(&true) {
            return;
        }
        let limit_arg = i64::from(DEFAULT_MAX_NESTING);
        for (at, (container, spec)) in std::mem::take(&mut self.entities).into_iter().enumerate() {
            match &spec.shape {
                Shape::Insert(insert) if drop_at.get(at) == Some(&true) => {
                    self.rep.note(
                        reasons::REFERENCE_DEPTH_EXCEEDED,
                        "INSERT",
                        hex(spec.source),
                        &[
                            ("block", Argument::Text(insert.block.clone())),
                            ("limit", Argument::Int(limit_arg)),
                        ],
                    );
                    self.rep.unmap(1);
                }
                _ => self.entities.push((container, spec)),
            }
        }
    }

    fn setup_units(&mut self) {
        let code = self
            .d
            .header_variable("$INSUNITS")
            .and_then(|g| {
                g.iter().find_map(|g| {
                    if let Value::Int(v) = g.value {
                        Some(v)
                    } else {
                        None
                    }
                })
            })
            .unwrap_or(0);
        self.source_unit = code;
        let target = self.o.target_unit;
        let known = units::meters_of_code(code).is_some();
        if known && target != SpaceUnit::Unitless {
            self.factor = units::factor(code, target);
            if (self.factor - 1.0).abs() > f64::EPSILON {
                self.rep.note(
                    reasons::UNITS_CONVERTED,
                    "",
                    None,
                    &[
                        ("from", Argument::Int(code)),
                        ("factor", Argument::Text(format!("{:?}", self.factor))),
                    ],
                );
            }
        } else {
            self.rep.note(
                reasons::UNITS_UNITLESS,
                "",
                None,
                &[("from", Argument::Int(code))],
            );
        }
    }

    pub(crate) fn file_unit(&self) -> SpaceUnit {
        units::unit_of_code(self.source_unit).unwrap_or(SpaceUnit::Unitless)
    }

    /// The names of the entities of block `name` and of the model space, in file order.
    fn map_model_space(&mut self) {
        let d = self.d;
        let model_block = d
            .blocks
            .iter()
            .find(|b| matches!(&b.begin.kind, EntityKind::Block(begin) if begin.name.eq_ignore_ascii_case("*Model_Space")));
        let from_block = model_block
            .map(|b| b.entities.as_slice())
            .unwrap_or_default();
        for e in from_block.iter().chain(d.entities.iter()) {
            // The paper space of the ENTITIES section is mapped with the layouts.
            if !e.props.paper_space {
                let f = self.factor;
                self.add_entity(e, &Container::Space, f);
            }
        }
        for e in from_block.iter().filter(|e| e.props.paper_space) {
            self.note(
                reasons::PAPER_SPACE_SKIPPED,
                e.kind.type_name(),
                e.source_id(),
            );
        }
    }

    /// Maps `e` and stores it in `container`; `f` scales its lengths.
    pub(crate) fn add_entity(&mut self, e: &Entity, container: &Container, f: f64) {
        if let EntityKind::Preserved(record) = &e.kind {
            if !self.add_annotation(record, container, f) {
                self.keep(record, FOREIGN_ENTITY, container);
            }
            return;
        }
        if let EntityKind::Insert(i) = &e.kind {
            self.add_insert(e, i, container, f);
            return;
        }
        if let Some(built) = self.map_shape(e, f) {
            self.add_built(e, built, container, f);
        }
    }

    /// Maps a record of a type that only the drafting model types; whether it did.
    fn add_annotation(&mut self, record: &PreservedRecord, container: &Container, f: f64) -> bool {
        let leader = record.kind == crate::multileaders::RECORD;
        if !leader && record.kind != crate::tables::RECORD {
            return false;
        }
        let Some(mut parts) = record.entity_parts() else {
            return false;
        };
        let arc = ArcData::take(&mut parts.xdata);
        let entity = Entity {
            head: parts.head.clone(),
            props: parts.props.clone(),
            kind: EntityKind::Preserved(record.clone()),
            extras: Vec::new(),
            xdata: std::mem::take(&mut parts.xdata),
        };
        let built = if leader {
            self.multileader(&entity, &parts, &arc, f)
        } else {
            self.table(&entity, &parts, &arc, f)
        };
        built.is_some_and(|built| {
            self.add_built(&entity, built, container, f);
            true
        })
    }

    fn add_built(&mut self, e: &Entity, built: Built, container: &Container, f: f64) {
        let appearance = self.appearance(e, f, &built.z);
        if !finite(&built.shape, &appearance) {
            self.note(reasons::GEOMETRY_INVALID, e.kind.type_name(), e.source_id());
            return;
        }
        self.rep.mapped(1);
        let source = e.source_id();
        let xdata = self.extended(&e.xdata, e.kind.type_name(), source);
        self.entities.push((
            container.clone(),
            EntitySpec {
                appearance,
                shape: built.shape,
                source,
                xdata,
            },
        ));
    }

    /// Keeps `record` as a foreign data row attached to `container` unless the import holds
    /// the most rows it keeps or the record is larger than the limits allow.
    fn keep(&mut self, record: &PreservedRecord, record_kind: &'static str, container: &Container) {
        let handle = record.handle();
        if self.keep_quiet(record, record_kind, container, handle) {
            self.note(reasons::RECORD_PRESERVED, &record.kind, handle);
        } else {
            self.note(reasons::FOREIGN_OVERFLOW, &record.kind, handle);
        }
    }

    /// Adds the row for `record` without a loss item; `false` when it does not fit the bounds.
    pub(crate) fn keep_quiet(
        &mut self,
        record: &PreservedRecord,
        record_kind: &'static str,
        container: &Container,
        source: Option<Handle>,
    ) -> bool {
        let data = encode_record(record);
        let fits =
            self.room() && u64::try_from(data.len()).is_ok_and(|n| n <= self.o.limits.input_bytes);
        if !fits {
            return false;
        }
        self.foreign.push(ForeignSpec {
            record_kind,
            container: container.clone(),
            source,
            data,
        });
        true
    }

    /// Keeps the records of a table or section that is kept as a whole, one row each; the rows
    /// that do not fit are counted as overflow, and the kept ones are reported with their count.
    fn keep_all(
        &mut self,
        kind: &str,
        record_kind: &'static str,
        records: Vec<(PreservedRecord, Option<Handle>)>,
    ) {
        let mut kept = 0_u64;
        let mut overflow = 0_u64;
        for (record, source) in records {
            if self.keep_quiet(&record, record_kind, &Container::Space, source) {
                kept += 1;
            } else {
                overflow += 1;
            }
        }
        if kept > 0 {
            self.rep
                .note_n(reasons::RECORD_PRESERVED, kind, None, kept, &[]);
        }
        if overflow > 0 {
            self.rep
                .note_n(reasons::FOREIGN_OVERFLOW, kind, None, overflow, &[]);
        }
    }

    fn skip_rest(&mut self) {
        let d = self.d;
        let mut skipped = 0_u64;
        let mut dictionaries = Vec::new();
        let mut first = None;
        self.images.replace_dictionaries(d);
        for (at, o) in d.objects.iter().enumerate() {
            let handle = match &o.kind {
                arc_io_dxf::ObjectKind::Preserved(record) => record.handle(),
                _ => o.head.handle,
            };
            if handle.is_some_and(|h| self.images.replaced.contains(&h.0)) {
                continue;
            }
            match &o.kind {
                _ if self.mapped_layouts.contains(&at) => {}
                arc_io_dxf::ObjectKind::Preserved(record) => {
                    self.keep(record, FOREIGN_OBJECT, &Container::Space);
                }
                arc_io_dxf::ObjectKind::Dictionary(dict) => {
                    dictionaries.push((
                        records::dictionary_record(o, &self.images.remaining(dict)),
                        o.source_id(),
                    ));
                }
                _ => {
                    if skipped == 0 {
                        first = o.source_id();
                    }
                    skipped += 1;
                    if !o.xdata.is_empty() {
                        self.note(reasons::XDATA_OMITTED, o.kind.type_name(), o.source_id());
                    }
                }
            }
        }
        self.keep_all("DICTIONARY", FOREIGN_DICTIONARY, dictionaries);
        if skipped > 0 {
            self.rep.note_n(
                reasons::OBJECTS_SKIPPED,
                "OBJECTS",
                hex(first),
                skipped,
                &[],
            );
        }
        self.keep_classes();
        self.keep_appids();
        self.omit_unmapped_xdata();
        let t = &d.tables;
        let skipped = [
            ("VPORT", t.vports.as_ref().map(|t| t.entries.len())),
            ("VIEW", t.views.as_ref().map(|t| t.entries.len())),
            ("UCS", t.ucs.as_ref().map(|t| t.entries.len())),
        ];
        for (name, count) in skipped {
            if count.is_some_and(|c| c > 0) {
                self.rep.note(reasons::TABLE_SKIPPED, name, None, &[]);
            }
        }
        for table in &t.preserved {
            self.rep
                .note(reasons::TABLE_SKIPPED, &table.name, None, &[]);
        }
        for section in &d.preserved_sections {
            self.rep
                .note(reasons::TABLE_SKIPPED, &section.name, None, &[]);
        }
    }

    /// Keeps each class of the CLASSES section once per class name (the first one wins).
    fn keep_classes(&mut self) {
        let mut names = BTreeSet::new();
        let mut records = Vec::new();
        for class in &self.d.classes {
            if names.insert(class.dxf_name.to_lowercase()) {
                records.push((records::class_record(class), None));
            }
        }
        self.keep_all("CLASS", FOREIGN_CLASS, records);
    }

    /// Keeps each registered application once per name (the first one wins), as the APPID table.
    fn keep_appids(&mut self) {
        let Some(table) = &self.d.tables.appids else {
            return;
        };
        let mut names = BTreeSet::new();
        let mut records = Vec::new();
        for entry in &table.entries {
            if names.insert(entry.name.to_lowercase()) {
                records.push((records::appid_record(entry), entry.head.handle));
            }
        }
        self.keep_all("APPID", FOREIGN_APPID, records);
    }

    /// Reports the extended data of block records and sub-records (the BLOCK and ENDBLK records,
    /// polyline vertices and attributes) that the import does not map.
    fn omit_unmapped_xdata(&mut self) {
        let mut found: Vec<(String, Option<Handle>)> = Vec::new();
        let mut visit = |e: &Entity| {
            if !e.xdata.is_empty() {
                found.push((e.kind.type_name().to_owned(), e.source_id()));
            }
        };
        for block in &self.d.blocks {
            visit(&block.begin);
            visit(&block.end);
            for e in &block.entities {
                visit_children(e, &mut visit);
            }
        }
        for e in &self.d.entities {
            visit_children(e, &mut visit);
        }
        for (kind, source) in found {
            self.rep
                .note(reasons::XDATA_OMITTED, &kind, hex(source), &[]);
        }
    }

    /// The header variables the mapping does not consume, as foreign rows of the target space in
    /// file order. They are brought into the target's units, and those that are not storable are
    /// reported. Those beyond [`MAX_HEADER_VARIABLES`] or the string bound of the limits are
    /// counted as overflow; the variables kept need no loss item.
    fn header_rows(&mut self) -> Vec<ForeignSpec> {
        let mut vars: Vec<HeaderVariable> = self
            .d
            .header
            .iter()
            .filter(|v| {
                !CONSUMED_HEADER
                    .iter()
                    .any(|c| c.eq_ignore_ascii_case(&v.name))
            })
            .cloned()
            .collect();
        let source =
            units::metric(units::unit_of_code(self.source_unit).unwrap_or(SpaceUnit::Unitless));
        let conversion = header::convert(
            &mut vars,
            self.factor,
            units::metric(self.o.target_unit),
            source,
        );
        header::report_conversion(&mut self.rep, &conversion);
        let budget = self.o.limits.string_bytes;
        let mut rows = Vec::new();
        let mut bytes = 0_u64;
        let mut overflow = 0_u64;
        let mut invalid = Vec::new();
        for var in &vars {
            if !header::storable(var) {
                invalid.push(var.name.clone());
                continue;
            }
            let data = encode_record(&PreservedRecord {
                kind: var.name.clone(),
                groups: var.values.clone(),
            });
            let size = u64::try_from(data.len()).unwrap_or(u64::MAX);
            if rows.len() < MAX_HEADER_VARIABLES && bytes.saturating_add(size) <= budget {
                bytes += size;
                rows.push(ForeignSpec {
                    record_kind: FOREIGN_HEADER,
                    container: Container::Space,
                    source: None,
                    data,
                });
            } else {
                overflow += 1;
            }
        }
        if overflow > 0 {
            self.rep
                .note_n(reasons::FOREIGN_OVERFLOW, "HEADER", None, overflow, &[]);
        }
        header::report(&mut self.rep, reasons::HEADER_VALUE_OMITTED, &invalid);
        rows
    }

    pub(crate) fn finish(mut self, reader: Option<&LossReport>) -> Plan {
        self.first_sources();
        let header = self.header_rows();
        let standard_linetypes = std::mem::take(&mut self.standard_linetypes);
        let mut ops = Vec::new();
        ops.extend(self.linetypes.items.into_iter().map(Op::Linetype));
        ops.extend(self.layers.items.into_iter().map(Op::Layer));
        ops.extend(self.text_styles.items.into_iter().map(Op::TextStyle));
        ops.extend(self.dim_styles.items.into_iter().map(Op::DimStyle));
        ops.extend(self.leader_styles.items.into_iter().map(Op::LeaderStyle));
        ops.extend(self.table_styles.items.into_iter().map(Op::TableStyle));
        ops.extend(self.blocks.items.into_iter().map(Op::Block));
        let (mut in_blocks, in_space): (Vec<_>, Vec<_>) = self
            .entities
            .into_iter()
            .partition(|(c, _)| matches!(c, Container::Block(_)));
        in_blocks.extend(in_space);
        ops.extend(self.layouts.into_iter().map(|s| Op::Layout(Box::new(s))));
        ops.extend(
            self.viewports
                .into_iter()
                .map(|(container, spec)| Op::Viewport {
                    container,
                    spec: Box::new(spec),
                }),
        );
        ops.extend(in_blocks.into_iter().map(|(container, spec)| Op::Entity {
            container,
            spec: Box::new(spec),
        }));
        let mut rep = self.rep;
        if let Some(reader) = reader {
            rep.absorb(reader);
        }
        Plan {
            ops,
            foreign: header.into_iter().chain(self.foreign).collect(),
            version: self.d.version.name().to_owned(),
            source_unit: self.source_unit,
            factor: self.factor,
            report: rep.finish(self.d.version.name(), crate::plan::DIRECTION),
            source_document: self.o.source_document.clone(),
            standard_linetypes,
        }
    }

    /// Leaves a source handle on the first object that carries it, in file order of the
    /// definitions and then of the entities; a zero handle means none. A later object with the
    /// same handle is created without one and reported (`draft.dxf.handle_duplicate`).
    fn first_sources(&mut self) {
        // The preserved records keep their handles: an object with one of them is not bound.
        let mut seen: BTreeSet<u64> = self
            .foreign
            .iter()
            .filter_map(|f| f.source.map(|h| h.0))
            .filter(|h| *h != 0)
            .collect();
        let rep = &mut self.rep;
        let mut standard = std::mem::take(&mut self.standard_linetypes);
        for named in &mut standard {
            claim_source(&mut seen, rep, "LTYPE", &mut named.source);
        }
        standard.retain(|named| named.source.is_some());
        self.standard_linetypes = standard;
        for layer in &mut self.layers.items {
            claim_source(&mut seen, rep, "LAYER", &mut layer.source);
        }
        for linetype in &mut self.linetypes.items {
            claim_source(&mut seen, rep, "LTYPE", &mut linetype.source);
        }
        for style in &mut self.text_styles.items {
            claim_source(&mut seen, rep, "STYLE", &mut style.source);
        }
        for style in &mut self.dim_styles.items {
            claim_source(&mut seen, rep, "DIMSTYLE", &mut style.source);
        }
        for style in &mut self.leader_styles.items {
            claim_source(&mut seen, rep, "MLEADERSTYLE", &mut style.source);
        }
        for style in &mut self.table_styles.items {
            claim_source(&mut seen, rep, "TABLESTYLE", &mut style.source);
        }
        for block in &mut self.blocks.items {
            claim_source(&mut seen, rep, "BLOCK_RECORD", &mut block.source);
        }
        for layout in &mut self.layouts {
            claim_source(&mut seen, rep, "BLOCK_RECORD", &mut layout.space_source);
            claim_source(&mut seen, rep, "LAYOUT", &mut layout.source);
        }
        for (_, viewport) in &mut self.viewports {
            claim_source(&mut seen, rep, "VIEWPORT", &mut viewport.source);
        }
        for (_, spec) in &mut self.entities {
            claim_source(&mut seen, rep, "ENTITY", &mut spec.source);
        }
    }
}

/// Calls `f` on the sub-records of an entity that the import does not map: polyline vertices and
/// sequence ends, attribute records of a block reference.
fn visit_children(e: &Entity, f: &mut dyn FnMut(&Entity)) {
    match &e.kind {
        EntityKind::Polyline(p) => {
            p.vertices.iter().for_each(&mut *f);
            if let Some(seqend) = &p.seqend {
                f(seqend);
            }
        }
        EntityKind::Insert(i) => {
            i.attribs.iter().for_each(&mut *f);
        }
        _ => {}
    }
}

/// Keeps `source` when no earlier object of the import carries the same handle.
fn claim_source(
    seen: &mut BTreeSet<u64>,
    rep: &mut Reporter,
    kind: &str,
    source: &mut Option<Handle>,
) {
    let Some(handle) = source.filter(|h| h.0 != 0) else {
        *source = None;
        return;
    };
    if !seen.insert(handle.0) {
        rep.note(reasons::HANDLE_DUPLICATE, kind, Some(handle.to_hex()), &[]);
        *source = None;
    }
}

/// Whether every real of a shape and its appearance is finite, so the document accepts it.
pub(crate) fn finite(shape: &Shape, a: &Appearance) -> bool {
    let p = |q: &arc_base::math::Point2| q.x.is_finite() && q.y.is_finite();
    let own = [a.elevation, a.thickness, a.linetype_scale]
        .iter()
        .chain(a.extrusion.iter())
        .all(|v| v.is_finite());
    own && match shape {
        Shape::Point(q) => p(q),
        Shape::Curve(_) | Shape::Spline { .. } | Shape::Wipeout(_) => true,
        Shape::Text(t) => p(&t.position) && t.rotation.is_finite() && t.height.is_finite(),
        Shape::RichText(t) => {
            p(&t.position)
                && [t.rotation, t.height, t.width]
                    .iter()
                    .all(|v| v.is_finite())
        }
        Shape::Dimension(d) => {
            d.points.iter().all(p)
                && p(&d.line_position)
                && d.text_position.as_ref().is_none_or(p)
                && d.rotation.is_finite()
        }
        Shape::Image(i) => {
            let i = &i.image;
            let vectors = [i.width, i.height];
            p(&i.position) && vectors.iter().all(|v| v.x.is_finite() && v.y.is_finite())
        }
        Shape::Hatch(h) => h.families.iter().all(|f| {
            p(&f.origin)
                && [f.angle, f.shift, f.spacing].iter().all(|v| v.is_finite())
                && f.dashes.iter().all(|v| v.is_finite())
        }),
        Shape::MultiLeader(l) => {
            p(&l.position) && l.block_scale.is_finite() && l.leaders.iter().flatten().all(p)
        }
        // Checked where it is read.
        Shape::Table(t) => t.position.x.is_finite() && t.position.y.is_finite(),
        Shape::Insert(i) => {
            p(&i.position) && i.rotation.is_finite() && i.scale.iter().all(|v| v.is_finite())
        }
    }
}
