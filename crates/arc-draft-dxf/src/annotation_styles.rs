//! Leader and table styles: the objects of the file that multi-leaders and tables name by handle, their
//! dictionaries, and the class records of the four types.

use std::collections::{BTreeMap, BTreeSet};

use arc_base::{ObjectId, Result};
use arc_doc::Value;
use arc_draft::style::{LEADER_STYLE, TABLE_STYLE};
use arc_draft::text::DEFAULT_HEIGHT;
use arc_io_dxf::loss::Argument;
use arc_io_dxf::model::{Dictionary, DictionaryEntry};
use arc_io_dxf::{
    Drawing, EntityKind, Group, Handle, Object, ObjectKind, PreservedRecord, Value as Data,
};

use crate::arc_data::ArcData;
use crate::error::reasons;
use crate::export::{Exporter, note_what};
use crate::fields::Reader;
use crate::mapper::{Mapper, extra_f64, extra_int};
use crate::plan::{LeaderStyleSpec, RowFormat, TableStyleSpec};
use crate::records;

pub(crate) const LEADER_RECORD: &str = "MLEADERSTYLE";
pub(crate) const TABLE_RECORD: &str = "TABLESTYLE";
const LEADER_DICTIONARY: &str = "ACAD_MLEADERSTYLE";
const TABLE_DICTIONARY: &str = "ACAD_TABLESTYLE";
const STANDARD: &str = "Standard";

/// The names of the arrowhead blocks that a drafting arrowhead stands for, by its enum code; the first is
/// the one without a block.
const ARROWS: [&[&str]; 6] = [
    &[""],
    &["_closed", "_closedblank"],
    &["_open", "_open30", "_open90"],
    &["_dot", "_dotsmall"],
    &["_archtick", "_oblique"],
    &["_none"],
];

/// The color of what takes its color from the entity, as the raw value the types of this module use.
pub(crate) const BY_BLOCK: i64 = -1_056_964_608;

pub(crate) fn flag(code: i16, on: bool) -> Group {
    Group {
        code,
        value: Data::Bool(on),
    }
}

pub(crate) fn extra_text(groups: &[Group], code: i16) -> Option<&str> {
    groups
        .iter()
        .find(|g| g.code == code)
        .and_then(Group::as_text)
}

/// The handle of the first group `code`; `None` for the null handle.
pub(crate) fn extra_handle(groups: &[Group], code: i16) -> Option<u64> {
    let g = groups.iter().find(|g| g.code == code)?;
    g.as_handle().map(|h| h.0).filter(|h| *h != 0)
}

fn positive(v: Option<f64>) -> Option<f64> {
    v.filter(|v| v.is_finite() && *v > 0.0)
}

fn not_negative(v: Option<f64>) -> Option<f64> {
    v.filter(|v| v.is_finite() && *v >= 0.0)
}

/// How a table style of the file lays out a table that does not say it itself.
#[derive(Debug, Clone, Default)]
pub(crate) struct TableDefaults {
    pub(crate) name: String,
    /// Whether the rows run upwards.
    pub(crate) upwards: bool,
    pub(crate) no_title: bool,
    pub(crate) no_header: bool,
}

/// What the import knows of the named objects that multi-leaders and tables refer to.
#[derive(Debug, Default)]
pub(crate) struct FileStyles {
    /// The block of each block record.
    pub(crate) blocks: BTreeMap<u64, String>,
    /// The leader style of each record, by name.
    pub(crate) leaders: BTreeMap<u64, String>,
    pub(crate) tables: BTreeMap<u64, TableDefaults>,
}

impl FileStyles {
    pub(crate) fn of(d: &Drawing) -> Self {
        let records = d.tables.block_records.iter().flat_map(|t| &t.entries);
        Self {
            blocks: records
                .filter_map(|e| Some((e.head.handle?.0, e.name.clone())))
                .collect(),
            ..Self::default()
        }
    }

    /// The enum code of the arrowhead of a block record; `None` for one the drafting model has not.
    pub(crate) fn arrow(&self, handle: Option<u64>) -> Option<u32> {
        let Some(handle) = handle else {
            return Some(0);
        };
        let name = self.blocks.get(&handle)?.to_lowercase();
        let at = ARROWS.iter().position(|a| a.contains(&name.as_str()))?;
        u32::try_from(at).ok()
    }
}

/// The extended data of a preserved record.
fn record_xdata(record: &PreservedRecord) -> Vec<arc_io_dxf::model::XData> {
    let start = record.groups.iter().position(|g| g.code == 1001);
    let groups = start.and_then(|at| record.groups.get(at..));
    groups
        .and_then(records::xdata_from_groups)
        .unwrap_or_default()
}

impl Mapper<'_> {
    /// Maps the leader and table styles; they are not kept as records.
    pub(crate) fn map_annotation_styles(&mut self) {
        let d = self.d;
        let mut names = BTreeMap::new();
        for o in &d.objects {
            if let ObjectKind::Dictionary(dict) = &o.kind {
                names.extend(dict.entries.iter().map(|e| (e.handle.0, e.name.clone())));
            }
        }
        for o in &d.objects {
            let ObjectKind::Preserved(r) = &o.kind else {
                continue;
            };
            let leader = r.kind == LEADER_RECORD;
            let Some(handle) = r.handle().filter(|_| leader || r.kind == TABLE_RECORD) else {
                continue;
            };
            let name = names.get(&handle.0).filter(|n| !n.is_empty());
            let name = name.map_or(STANDARD, String::as_str);
            let name = self.clip_name(name, &r.kind, Some(handle));
            if leader {
                self.map_leader_style(r, handle, name);
            } else {
                self.map_table_style(r, handle, name);
            }
            self.images.replaced.insert(handle.0);
        }
    }

    fn note_value(&mut self, kind: &str, handle: Handle, what: &str) {
        let source = Some(handle.to_hex());
        let what = [("what", Argument::Text(what.to_owned()))];
        self.rep.note(reasons::VALUE_ADJUSTED, kind, source, &what);
    }

    pub(crate) fn text_style_of(&self, handle: Option<u64>) -> Option<String> {
        self.style_by_handle.get(&handle?).cloned()
    }

    fn map_leader_style(&mut self, r: &PreservedRecord, handle: Handle, name: String) {
        let mut xdata = record_xdata(r);
        let arc = ArcData::take(&mut xdata);
        let g = r.groups.as_slice();
        // A scale of 0 belongs to annotative leaders.
        let f = self.factor * positive(extra_f64(g, 142)).unwrap_or(1.0);
        let length = |code| not_negative(extra_f64(g, code)).map(|v| v * f);
        let arrow = self.styles.arrow(extra_handle(g, 341));
        if arrow.is_none() {
            self.note_value(LEADER_RECORD, handle, "arrow");
        }
        let arrow = arc.get("arrow").and_then(|a| a.parse().ok()).or(arrow);
        let xdata = self.extended(&xdata, LEADER_RECORD, Some(handle));
        let spec = LeaderStyleSpec {
            name: name.clone(),
            description: self.described(extra_text(g, 3)),
            text_style: self.text_style_of(extra_handle(g, 342)),
            text_height: positive(length(45)).unwrap_or(DEFAULT_HEIGHT),
            arrow: arrow.filter(|a| *a < 6).unwrap_or(0),
            arrow_size: length(44).unwrap_or(2.5),
            landing: extra_int(g, 291) != Some(0),
            landing_length: length(43).unwrap_or(2.5),
            gap: length(42).unwrap_or(0.625),
            content: match extra_int(g, 170) {
                Some(0) => 3,
                Some(1) => 1,
                Some(3) => 2,
                _ => 0,
            },
            xdata,
            source: Some(handle),
        };
        self.leader_styles.add(&name, spec);
        self.styles.leaders.insert(handle.0, name);
    }

    fn map_table_style(&mut self, r: &PreservedRecord, handle: Handle, name: String) {
        let mut xdata = record_xdata(r);
        let arc = ArcData::take(&mut xdata);
        let g = r.groups.as_slice();
        let end = g.iter().position(|g| g.code == 1001).unwrap_or(g.len());
        let start = g.iter().position(|g| g.code == 7).unwrap_or(end);
        let (head, rows) = (
            g.get(..start).unwrap_or_default(),
            g.get(start..end).unwrap_or_default(),
        );
        // The file lists the data, title and header rows; the drafting model title, header, data.
        let mut formats = [
            RowFormat::default(),
            RowFormat::default(),
            RowFormat::default(),
        ];
        for (at, groups) in rows.chunk_by(|_, next| next.code != 7).take(3).enumerate() {
            let slot = (at + 2) % 3;
            let style = extra_text(groups, 7).map(|s| self.text_style_name(s, Some(handle)));
            let align = extra_int(groups, 170).filter(|a| (1..=9).contains(a));
            if align.is_some_and(|a| !(4..=6).contains(&a)) {
                self.note_value(TABLE_RECORD, handle, "cell_alignment");
            }
            let edges = groups.iter().filter(|g| (284..=289).contains(&g.code));
            let shown: Vec<bool> = edges
                .map(|g| extra_int(std::slice::from_ref(g), g.code) != Some(0))
                .collect();
            if shown.contains(&true) && shown.contains(&false) {
                self.note_value(TABLE_RECORD, handle, "cell_borders");
            }
            let key = ["title_format", "header_format", "data_format"];
            let format = key.get(slot).and_then(|k| arc.get(k));
            if let Some(out) = formats.get_mut(slot) {
                *out = RowFormat {
                    text_style: style,
                    text_height: positive(extra_f64(groups, 140))
                        .map_or(DEFAULT_HEIGHT, |h| h * self.factor),
                    alignment: align
                        .and_then(|a| u32::try_from((a - 1) % 3).ok())
                        .unwrap_or(1),
                    borders: shown.is_empty() || shown.contains(&true),
                    format: format.unwrap_or_default().to_owned(),
                };
            }
        }
        let margin = not_negative(extra_f64(head, 40)).unwrap_or(1.0) * self.factor;
        let xdata = self.extended(&xdata, TABLE_RECORD, Some(handle));
        let spec = TableStyleSpec {
            name: name.clone(),
            description: self.described(extra_text(head, 3)),
            margin,
            rows: formats,
            xdata,
            source: Some(handle),
        };
        self.table_styles.add(&name, spec);
        let suppressed = head.iter().filter(|g| g.code == 280).nth(1);
        let set = |g: &Group| extra_int(std::slice::from_ref(g), g.code) == Some(1);
        let defaults = TableDefaults {
            name,
            upwards: extra_int(head, 70) == Some(1),
            no_title: suppressed.is_some_and(set),
            no_header: extra_int(head, 281) == Some(1),
        };
        self.styles.tables.insert(handle.0, defaults);
    }

    fn described(&self, text: Option<&str>) -> String {
        crate::map_text::attribute_text(text.unwrap_or_default()).0
    }

    /// The name of a leader style with the values of `want`: the style itself, one that exists, or a new
    /// one with a free name.
    pub(crate) fn leader_style_like(&mut self, want: LeaderStyleSpec) -> String {
        let near = |a: f64, b: f64| (a - b).abs() <= 1e-9 * (1.0 + a.abs().max(b.abs()));
        let same = |s: &LeaderStyleSpec| {
            s.text_style == want.text_style
                && s.arrow == want.arrow
                && near(s.text_height, want.text_height)
                && near(s.arrow_size, want.arrow_size)
                && near(s.gap, want.gap)
                && s.landing == want.landing
                && (!s.landing || near(s.landing_length, want.landing_length))
        };
        let own = self.leader_styles.find(&want.name).filter(|s| same(s));
        let found = own.or_else(|| self.leader_styles.items.iter().find(|s| same(s)));
        if let Some(style) = found {
            return style.name.clone();
        }
        let mut taken = self.leader_styles.items.iter();
        let mut taken = taken.by_ref().map(|s| (s.name.to_lowercase(), 2)).collect();
        let name = crate::apply::free_name(&want.name, &mut taken);
        self.leader_styles.add(
            &name,
            LeaderStyleSpec {
                name: name.clone(),
                source: None,
                xdata: Vec::new(),
                ..want
            },
        );
        name
    }
}

/// The styles an export refers to, each with the handle of its record. `None` stands for the values of an
/// object without a style.
#[derive(Debug, Default)]
pub(crate) struct WrittenStyles {
    leaders: BTreeMap<Option<ObjectId>, Handle>,
    tables: BTreeMap<Option<ObjectId>, Handle>,
}

impl Exporter<'_> {
    /// The handle of the record of the leader or table style `style`.
    pub(crate) fn annotation_style(&mut self, style: Option<ObjectId>, leader: bool) -> Handle {
        let known = if leader {
            &self.annotation_styles.leaders
        } else {
            &self.annotation_styles.tables
        };
        if let Some(handle) = known.get(&style) {
            return *handle;
        }
        let fresh = self.handle();
        let kind = if leader { LEADER_RECORD } else { TABLE_RECORD };
        let handle = self.handle_for(fresh, style, kind);
        self.written.extend(style.map(|id| (id, handle)));
        let known = if leader {
            &mut self.annotation_styles.leaders
        } else {
            &mut self.annotation_styles.tables
        };
        known.insert(style, handle);
        handle
    }

    /// Adds the leader and table styles of the document, and those the written entities need, with their
    /// dictionaries as entries of `root`, the first of `objects`.
    pub(crate) fn annotation_style_objects(
        &mut self,
        root: Handle,
        objects: &mut Vec<Object>,
    ) -> Result<()> {
        for leader in [true, false] {
            let (key, kind, title) = if leader {
                (LEADER_STYLE, LEADER_RECORD, LEADER_DICTIONARY)
            } else {
                (TABLE_STYLE, TABLE_RECORD, TABLE_DICTIONARY)
            };
            let snapshot = self.snapshot;
            if let Ok(styles) = snapshot.iter_type(key) {
                let mut ids: Vec<ObjectId> = styles.map(|(_, o)| o.id).collect();
                ids.sort_unstable();
                for id in ids {
                    self.annotation_style(Some(id), leader);
                }
            }
            let written = std::mem::take(&mut self.annotation_styles);
            let (styles, rest) = if leader {
                (
                    written.leaders,
                    WrittenStyles {
                        tables: written.tables,
                        ..Default::default()
                    },
                )
            } else {
                (written.tables, WrittenStyles::default())
            };
            self.annotation_styles = rest;
            if styles.is_empty() {
                continue;
            }
            let list = self.handle();
            let mut taken = BTreeMap::new();
            let mut entries = Vec::new();
            let mut records = Vec::new();
            // The style of the objects without one comes last, so it does not take a name.
            for (style, handle) in styles.into_iter().rev() {
                let values = match style {
                    Some(id) => snapshot.get(snapshot.resolve(id)?)?.values.clone(),
                    None => arc_draft::types::defaults(snapshot.registry(), key),
                };
                let r = Reader::new(snapshot.registry(), key, &values);
                let name = r.text("name").filter(|n| !n.is_empty()).unwrap_or(STANDARD);
                let name = crate::apply::free_name(name, &mut taken);
                entries.push(DictionaryEntry {
                    name,
                    handle,
                    hard_owner: true,
                });
                let mut groups = vec![
                    Group::text(5, handle.to_hex()),
                    Group::text(330, list.to_hex()),
                ];
                let arc = if leader {
                    self.leader_style_groups(&r, &mut groups)
                } else {
                    self.table_style_groups(&r, &mut groups)
                };
                let mut xdata = style.map(|id| self.xdata_of(id)).unwrap_or_default();
                xdata.extend(self.arc_xdata(&arc, kind));
                groups.extend(records::xdata_groups(&xdata));
                records.push(Object::new(ObjectKind::Preserved(PreservedRecord {
                    kind: kind.to_owned(),
                    groups,
                })));
            }
            if let Some(Object {
                kind: ObjectKind::Dictionary(d),
                ..
            }) = objects.first_mut()
            {
                d.entries.push(DictionaryEntry {
                    name: title.to_owned(),
                    handle: list,
                    hard_owner: true,
                });
            }
            let mut dictionary = Object::new(ObjectKind::Dictionary(Dictionary {
                cloning: Some(1),
                entries,
                ..Dictionary::default()
            }));
            dictionary.head.handle = Some(list);
            dictionary.head.owner = Some(root);
            objects.push(dictionary);
            objects.extend(records);
        }
        Ok(())
    }

    /// The values the format has no place for; what does not fit is reported.
    pub(crate) fn arc_xdata(
        &mut self,
        data: &ArcData,
        kind: &str,
    ) -> Option<arc_io_dxf::model::XData> {
        let (xdata, whole) = data.xdata();
        if !whole {
            note_what(
                &mut self.rep,
                reasons::EXPORT_APPROXIMATED,
                kind,
                "arc_data",
            );
        }
        xdata
    }

    /// The name and the handle of the table entry of a text style.
    pub(crate) fn text_style_entry(&self, style: Option<ObjectId>) -> (String, Option<Handle>) {
        let name = style.and_then(|id| self.text_styles.get(&id).cloned());
        let name = name.unwrap_or_else(|| STANDARD.to_owned());
        let handle = self.style_handles.get(&name.to_lowercase()).copied();
        (name, handle)
    }

    fn leader_style_groups(&mut self, r: &Reader<'_>, out: &mut Vec<Group>) -> ArcData {
        let (_, text_style) = self.text_style_entry(r.reference("text_style"));
        let content = match r.enum_code("content") {
            Some(1) => 1,
            Some(2) => 3,
            Some(3) => 0,
            _ => 2,
        };
        out.extend([
            Group::text(100, "AcDbMLeaderStyle"),
            Group::int(170, content),
            Group::int(171, 1),
            Group::int(172, 0),
            Group::int(90, 0),
            Group::double(40, 0.0),
            Group::double(41, 0.0),
            Group::int(173, 1),
            Group::int(91, BY_BLOCK),
        ]);
        out.extend(self.by_block.map(|h| Group::text(340, h.to_hex())));
        out.extend([
            Group::int(92, -2),
            flag(290, true),
            Group::double(42, r.f64_or("text_gap", 0.625)),
            flag(291, r.bool_or("landing", true)),
            Group::double(43, r.f64_or("landing_length", 2.5)),
            Group::text(3, r.text("description").unwrap_or_default()),
            Group::double(44, r.f64_or("arrow_size", 2.5)),
            Group::text(300, ""),
        ]);
        out.extend(text_style.map(|h| Group::text(342, h.to_hex())));
        out.extend([
            Group::int(174, 1),
            Group::int(178, 1),
            Group::int(175, 1),
            Group::int(176, 0),
            Group::int(93, BY_BLOCK),
            Group::double(45, r.f64_or("text_height", DEFAULT_HEIGHT)),
            flag(292, false),
            flag(297, false),
            Group::double(46, 0.0),
            Group::int(94, BY_BLOCK),
            Group::double(47, 1.0),
            Group::double(49, 1.0),
            Group::double(140, 1.0),
            flag(293, true),
            Group::double(141, 0.0),
            flag(294, true),
            Group::int(177, 0),
            Group::double(142, 1.0),
            flag(295, false),
            flag(296, false),
            Group::double(143, 0.0),
            Group::int(271, 0),
            Group::int(272, 9),
            Group::int(273, 9),
        ]);
        let mut arc = ArcData::default();
        if let Some(arrow) = r.enum_code("arrow").filter(|a| *a != 0) {
            // The format names an arrowhead by a block, which the export does not write.
            note_what(
                &mut self.rep,
                reasons::EXPORT_APPROXIMATED,
                LEADER_STYLE,
                "arrow",
            );
            arc.push("arrow", arrow.to_string());
        }
        arc
    }

    fn table_style_groups(&mut self, r: &Reader<'_>, out: &mut Vec<Group>) -> ArcData {
        let margin = r.f64_or("cell_margin", 1.0);
        out.extend([
            Group::text(100, "AcDbTableStyle"),
            Group::int(280, 0),
            Group::text(3, r.text("description").unwrap_or_default()),
            Group::int(70, 0),
            Group::int(71, 0),
            Group::double(40, margin),
            Group::double(41, margin),
            Group::int(280, 0),
            Group::int(281, 0),
        ]);
        let mut arc = ArcData::default();
        for (name, key) in [
            ("data", "data_format"),
            ("title", "title_format"),
            ("header", "header_format"),
        ] {
            let format = row_format(r.get(name));
            let (style, _) = self.text_style_entry(format.0);
            out.extend([
                Group::text(7, style),
                Group::double(140, format.1.text_height),
                Group::int(170, i64::from(format.1.alignment) + 4),
                Group::int(62, 0),
                Group::int(63, 7),
                Group::int(283, 0),
            ]);
            for at in 0..6 {
                out.extend([
                    Group::int(274 + at, -2),
                    Group::int(284 + at, i64::from(format.1.borders)),
                    Group::int(64 + at, 0),
                ]);
            }
            if !format.1.format.is_empty() {
                arc.push(key, format.1.format);
            }
        }
        arc
    }
}

/// The text style and the values of a row format of a table style; those of a table without a style when
/// it is absent.
pub(crate) fn row_format(value: Option<&Value>) -> (Option<ObjectId>, RowFormat) {
    let mut out = RowFormat {
        alignment: 0,
        ..RowFormat::default()
    };
    let mut style = None;
    if let Some(Value::Record(fields)) = value {
        for (at, field) in fields.iter().enumerate() {
            match (at, field) {
                (0, Some(Value::Reference(id))) => style = Some(*id),
                (1, Some(Value::F64(h))) if *h > 0.0 => out.text_height = *h,
                (2, Some(Value::Enum(a))) => out.alignment = *a,
                (3, Some(Value::Bool(b))) => out.borders = *b,
                (4, Some(Value::String(s))) => out.format.clone_from(s),
                _ => {}
            }
        }
    }
    (style, out)
}

/// The class records of the types: record name, class name, application, proxy flags and whether it is an
/// entity.
pub(crate) const CLASSES: [(&str, &str, &str, i32, bool); 4] = [
    ("ACAD_TABLE", "AcDbTable", "ObjectDBX Classes", 1025, true),
    (
        TABLE_RECORD,
        "AcDbTableStyle",
        "ObjectDBX Classes",
        4095,
        false,
    ),
    (
        "MULTILEADER",
        "AcDbMLeader",
        "ACDB_MLEADER_CLASS",
        1025,
        true,
    ),
    (
        LEADER_RECORD,
        "AcDbMLeaderStyle",
        "ACDB_MLEADERSTYLE_CLASS",
        4095,
        false,
    ),
];

/// The names of the anonymous blocks that draw the tables of the file, which the import does not map.
pub(crate) fn table_blocks(d: &Drawing) -> BTreeSet<String> {
    let blocks = d.blocks.iter().flat_map(|b| &b.entities);
    let mut out = BTreeSet::new();
    for e in d.entities.iter().chain(blocks) {
        if let EntityKind::Preserved(r) = &e.kind
            && let Some(name) = crate::tables::block_name(r)
        {
            out.insert(name.to_lowercase());
        }
    }
    out
}
