//! Tables: an `ACAD_TABLE` entity holds the grid and the cells, and names an anonymous block with the
//! drawn table, which programs without the type show.

use std::collections::{BTreeMap, BTreeSet};

use arc_base::math::Point2;
use arc_base::{Limits, ObjectId, Result, Tolerance};
use arc_draft::display::{DisplayOptions, Shape as Drawn, entity_list};
use arc_draft::style::TABLE_STYLE;
use arc_draft::table::{
    self, Content, MAX_COLUMNS, MAX_ROWS, Merge, Row, RowKind, TABLE, Table, cell_name, parse_cell,
    place_rows,
};
use arc_geom::Curve2;
use arc_io_dxf::model::{
    BlockBegin, BlockRecord, EntityParts, EntityProps, Insert, Line, MText, TableEntry,
};
use arc_io_dxf::{Drawing, Entity, EntityKind, Group, Handle, PreservedRecord, Value as Data};

use crate::annotation_styles::{extra_handle, extra_text, row_format};
use crate::arc_data::{ArcData, check};
use crate::error::reasons;
use crate::export::{Exporter, invalid, note_what};
use crate::export_entities::escape;
use crate::fields::Reader;
use crate::geo::pt;
use crate::map_text::strip_mtext;
use crate::mapper::{Built, Mapper, extra_f64, extra_int};
use crate::plan::{CellSpec, CellValue, Shape, TableSpec};

/// The record type.
pub(crate) const RECORD: &str = "ACAD_TABLE";

/// The most characters of one string of a cell text.
const CHUNK: usize = 250;

/// The parts of a table record.
struct Parsed {
    block: Option<String>,
    insert: [f64; 3],
    grid: Vec<Group>,
    cells: Vec<Vec<Group>>,
    heights: Vec<f64>,
    widths: Vec<f64>,
}

fn doubles(groups: &[Group], code: i16) -> Vec<f64> {
    let value = |g: &Group| match g.value {
        Data::Double(v) if g.code == code => Some(v),
        _ => None,
    };
    groups.iter().filter_map(value).collect()
}

fn parse(body: &[Group]) -> Option<Parsed> {
    let own = body
        .iter()
        .position(|g| g.code == 100 && g.as_text() == Some("AcDbTable"))?;
    let (reference, table) = body.split_at(own);
    let start = table.iter().position(|g| g.code == 171)?;
    let (grid, cells) = table.split_at(start);
    let out = Parsed {
        block: extra_text(reference, 2).map(str::to_owned),
        insert: [10, 20, 30].map(|c| extra_f64(reference, c).unwrap_or(0.0)),
        heights: doubles(grid, 141),
        widths: doubles(grid, 142),
        grid: grid.to_vec(),
        cells: cells
            .chunk_by(|_, next| next.code != 171)
            .map(<[Group]>::to_vec)
            .collect(),
    };
    let counts = [out.heights.len(), out.widths.len()];
    let stated = [91, 92].map(|c| extra_int(grid, c).and_then(|n| usize::try_from(n).ok()));
    let sized = out.heights.iter().chain(&out.widths);
    let valid = counts.map(Some) == stated
        && counts[0] <= MAX_ROWS
        && counts[1] <= MAX_COLUMNS
        && out.cells.len() == counts[0] * counts[1]
        && sized.into_iter().all(|v| v.is_finite() && *v > 0.0);
    valid.then_some(out)
}

/// The anonymous block of the table that `record` holds.
pub(crate) fn block_name(record: &PreservedRecord) -> Option<String> {
    if record.kind != RECORD {
        return None;
    }
    let parsed = parse(&record.entity_parts()?.body)?;
    parsed.block.filter(|name| name.starts_with('*'))
}

/// A number or a formula that Arc wrote beside the shown text of a cell.
fn typed_cells(arc: &ArcData) -> BTreeMap<(usize, usize), (&str, CellValue)> {
    let mut out = BTreeMap::new();
    for key in ["number", "formula"] {
        for value in arc.all(key) {
            let mut parts = value.splitn(3, ' ');
            let (Some(cell), Some(sum), Some(value)) = (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let value = match key {
                "number" => value.parse().ok().map(CellValue::Number),
                _ => Some(CellValue::Formula(value.to_owned())),
            };
            if let (Some(at), Some(value)) = (parse_cell(cell), value) {
                out.insert(at, (sum, value));
            }
        }
    }
    out
}

impl Mapper<'_> {
    /// The table that `parts` holds; `None` when the drafting model cannot hold it.
    pub(crate) fn table(
        &mut self,
        e: &Entity,
        parts: &EntityParts,
        arc: &ArcData,
        f: f64,
    ) -> Option<Built> {
        let t = parse(&parts.body)?;
        let grid = t.grid.as_slice();
        let style = extra_handle(grid, 342);
        let style = style.and_then(|h| self.styles.tables.get(&h)).cloned();
        let style = style.unwrap_or_default();
        if extra_int(grid, 70).map_or(style.upwards, |v| v == 1) {
            return None;
        }
        // The first group 280 is the version of the data.
        let after = grid.iter().position(|g| g.code == 342).unwrap_or(0);
        let tail = grid.get(after..).unwrap_or_default();
        let no_title = extra_int(tail, 280).map_or(style.no_title, |v| v == 1);
        let no_header = extra_int(tail, 281).map_or(style.no_header, |v| v == 1);
        let title = usize::from(!no_title);
        let kinds = arc.get("rows").unwrap_or_default().as_bytes();
        let rows = t.heights.iter().enumerate().map(|(at, height)| Row {
            kind: match kinds.get(at) {
                Some(b'T') => RowKind::Title,
                Some(b'H') => RowKind::Header,
                Some(_) => RowKind::Data,
                None if at < title => RowKind::Title,
                None if at == title && !no_header => RowKind::Header,
                None => RowKind::Data,
            },
            height: height * f,
        });
        let rows: Vec<Row> = rows.collect();
        let columns = t.widths.len();
        let typed = typed_cells(arc);
        let (mut cells, mut merges) = (Vec::new(), Vec::<Merge>::new());
        let mut covered = BTreeSet::new();
        let mut overridden = false;
        for (n, groups) in t.cells.iter().enumerate() {
            let (row, column) = (n / columns, n % columns);
            if covered.contains(&(row, column)) {
                continue;
            }
            let span = |code, left: usize| {
                let n = extra_int(groups, code).and_then(|v| usize::try_from(v).ok());
                n.unwrap_or(1).clamp(1, left)
            };
            let (wide, high) = (span(175, columns - column), span(176, rows.len() - row));
            if wide * high > 1 {
                covered.extend(
                    (row..row + high).flat_map(|r| (column..column + wide).map(move |c| (r, c))),
                );
                merges.push(Merge {
                    row,
                    column,
                    rows: high,
                    columns: wide,
                });
            }
            overridden |= groups
                .iter()
                .any(|g| matches!(g.code, 7 | 140 | 170 | 63 | 64));
            if groups.iter().any(|g| g.code == 344) {
                self.note_what(reasons::VALUE_ADJUSTED, e, "field");
            }
            if let Some(content) = self.cell(e, groups, typed.get(&(row, column))) {
                cells.push(CellSpec {
                    row,
                    column,
                    content,
                });
            }
        }
        if overridden {
            self.note_what(reasons::VALUE_ADJUSTED, e, "cell_format");
        }
        let direction = [11, 21].map(|c| extra_f64(grid, c).unwrap_or(0.0));
        let positive = |key| arc.number(key).filter(|v| *v > 0.0).unwrap_or(0.0);
        let spec = TableSpec {
            position: pt([t.insert[0], t.insert[1]], f),
            rotation: direction[1].atan2(direction[0]),
            style: Some(style.name).filter(|n| !n.is_empty()),
            widths: t.widths.iter().map(|w| w * f).collect(),
            rows,
            cells,
            merges,
            max_height: positive("max_height") * f,
            break_gap: positive("break_gap") * f,
        };
        let valid = spec.table(None, |_| None).validate(&self.o.limits);
        if valid.is_err() {
            return None;
        }
        Built::with_z(Shape::Table(Box::new(spec)), vec![t.insert[2]])
    }

    /// The content of a cell; `None` for an empty one.
    fn cell(
        &mut self,
        e: &Entity,
        groups: &[Group],
        typed: Option<&(&str, CellValue)>,
    ) -> Option<CellValue> {
        if extra_int(groups, 171) == Some(2) {
            let block = extra_handle(groups, 340).and_then(|h| self.styles.blocks.get(&h));
            let block = block.and_then(|name| self.blocks.find(name));
            let Some(name) = block.map(|b| b.name.clone()) else {
                self.note_what(reasons::VALUE_ADJUSTED, e, "cell_block");
                return None;
            };
            let scale = extra_f64(groups, 144).filter(|s| s.is_finite() && *s > 0.0);
            return Some(CellValue::Block(name, scale.unwrap_or(1.0)));
        }
        let joined = |codes: [i16; 2]| -> String {
            let parts = groups.iter().filter(|g| codes.contains(&g.code));
            parts.filter_map(Group::as_text).collect()
        };
        let mut raw = joined([1, 2]);
        if raw.is_empty() {
            raw = joined([302, 303]);
        }
        let (text, formatted) = strip_mtext(&raw);
        if let Some((sum, value)) = typed
            && *sum == check(&text)
        {
            return Some(value.clone());
        }
        // A cell of the drawing is one line; the record of the entity says that its lines were joined.
        let joined = text.contains('\n');
        let text = self.content(e, &text.replace('\n', " "), formatted || joined, true);
        (!text.is_empty()).then_some(CellValue::Text(text))
    }
}

/// An anonymous block with the drawing of a table or a dimension.
pub(crate) struct DrawnBlock {
    pub(crate) name: String,
    pub(crate) record: Handle,
    pub(crate) entities: Vec<Entity>,
}

/// What a cell of the file shows.
enum Shown<'a> {
    Text(&'a str),
    Block(Handle, f64),
}

impl Exporter<'_> {
    /// The table `object` as a record with its own groups only, and its values without a place there. The
    /// block that draws it is written with the blocks.
    pub(crate) fn table_record(
        &mut self,
        r: &Reader<'_>,
        z: f64,
        object: ObjectId,
    ) -> Result<(EntityKind, ArcData)> {
        let t = Table::from_values(r.values());
        t.validate(&Limits::DEFAULT)?;
        let texts = table::resolve(self.snapshot, object, &DisplayOptions::default())?.texts;
        let style = self.annotation_style(t.style, false);
        let block = self.table_block(&t, &texts, object)?;
        let mut arc = ArcData::default();
        if t.max_height > 0.0 {
            arc.push("max_height", format!("{:?}", t.max_height));
            arc.push("break_gap", format!("{:?}", t.break_gap));
        }
        let kind = |at: usize| t.rows.get(at).map(|row| row.kind);
        let title = kind(0) == Some(RowKind::Title);
        let header = kind(usize::from(title)) == Some(RowKind::Header);
        let leading = usize::from(title) + usize::from(header);
        if t.rows
            .iter()
            .skip(leading)
            .any(|row| row.kind != RowKind::Data)
        {
            let letter = |row: &Row| match row.kind {
                RowKind::Title => 'T',
                RowKind::Header => 'H',
                RowKind::Data => 'D',
            };
            arc.push("rows", t.rows.iter().map(letter).collect());
        }
        let count = |n: usize| i64::try_from(n).unwrap_or(0);
        let mut out = vec![
            Group::text(100, "AcDbBlockReference"),
            Group::text(2, block.0),
            Group::double(10, t.position.x),
            Group::double(20, t.position.y),
            Group::double(30, z),
            Group::text(100, "AcDbTable"),
            Group::int(280, 0),
            Group::text(342, style.to_hex()),
            Group::text(343, block.1.to_hex()),
            Group::double(11, t.rotation.cos()),
            Group::double(21, t.rotation.sin()),
            Group::double(31, 0.0),
            Group::int(90, 22),
            Group::int(91, count(t.rows.len())),
            Group::int(92, count(t.widths.len())),
            Group::int(93, i64::from(!title) | (i64::from(!header) << 1)),
            Group::int(94, 0),
            Group::int(95, 0),
            Group::int(96, 0),
        ];
        out.extend(t.rows.iter().map(|row| Group::double(141, row.height)));
        out.extend(t.widths.iter().map(|w| Group::double(142, *w)));
        out.push(Group::int(280, i64::from(!title)));
        out.push(Group::int(281, i64::from(!header)));
        self.cells(&t, &texts, &mut out, &mut arc)?;
        let kind = EntityKind::Preserved(PreservedRecord {
            kind: RECORD.to_owned(),
            groups: out,
        });
        Ok((kind, arc))
    }

    fn cells(
        &mut self,
        t: &Table,
        texts: &BTreeMap<(usize, usize), String>,
        out: &mut Vec<Group>,
        arc: &mut ArcData,
    ) -> Result<()> {
        let contents: BTreeMap<(usize, usize), &Content> = t
            .cells
            .iter()
            .map(|c| ((c.row, c.column), &c.content))
            .collect();
        let count = |n: usize| i64::try_from(n).unwrap_or(1);
        for (row, column) in
            (0..t.rows.len()).flat_map(|r| (0..t.widths.len()).map(move |c| (r, c)))
        {
            let at = (row, column);
            let merge = t.merge_at(row, column);
            let first = merge.filter(|m| (m.row, m.column) == at);
            let text = texts.get(&at).map(String::as_str).unwrap_or_default();
            let mut shown = Shown::Text(text);
            match contents.get(&at) {
                Some(Content::Block { block, scale }) => {
                    let record = block.and_then(|b| self.block_handles.get(&b).copied());
                    if let Some(record) = record {
                        shown = Shown::Block(record, *scale);
                    }
                }
                Some(Content::Number(v)) => arc.push(
                    "number",
                    format!("{} {} {v:?}", cell_name(row, column), check(text)),
                ),
                Some(Content::Formula(formula)) => arc.push(
                    "formula",
                    format!("{} {} {formula}", cell_name(row, column), check(text)),
                ),
                Some(Content::Text { fields, .. }) if !fields.is_empty() => {
                    note_what(&mut self.rep, reasons::EXPORT_APPROXIMATED, TABLE, "field")
                }
                _ => {}
            }
            let block = matches!(shown, Shown::Block(..));
            out.extend([
                Group::int(171, if block { 2 } else { 1 }),
                Group::int(172, 0),
                Group::int(173, i64::from(merge.is_some() && first.is_none())),
                Group::int(174, 0),
                Group::int(175, first.map_or(1, |m| count(m.columns))),
                Group::int(176, first.map_or(1, |m| count(m.rows))),
                Group::int(91, 0),
                Group::int(178, 0),
                Group::double(145, 0.0),
            ]);
            match shown {
                Shown::Block(record, scale) => out.extend([
                    Group::text(340, record.to_hex()),
                    Group::double(144, scale),
                    Group::int(179, 0),
                ]),
                Shown::Text(text) => {
                    let mut rest = coded(text);
                    while rest.chars().count() > CHUNK {
                        let at = rest
                            .char_indices()
                            .nth(CHUNK)
                            .map_or(rest.len(), |(i, _)| i);
                        let next = rest.split_off(at);
                        out.push(Group::text(2, rest));
                        rest = next;
                    }
                    out.push(Group::text(1, rest));
                }
            }
        }
        Ok(())
    }

    /// The anonymous block that draws the table, in the frame of its top left corner: its name and record.
    fn table_block(
        &mut self,
        t: &Table,
        texts: &BTreeMap<(usize, usize), String>,
        object: ObjectId,
    ) -> Result<(String, Handle)> {
        let record = self.handle();
        let options = DisplayOptions::default();
        let (sin, cos) = t.rotation.sin_cos();
        let local = |p: Point2| {
            let d = p - t.position;
            [d.x * cos + d.y * sin, d.y * cos - d.x * sin, 0.0]
        };
        let mut entities = Vec::new();
        for p in entity_list(self.snapshot, object, &options)?.primitives {
            if let (
                0,
                Drawn::Stroke {
                    curve: Curve2::Segment(s),
                    ..
                },
            ) = (p.part, &p.shape)
            {
                entities.push(EntityKind::Line(Line {
                    start: local(s.start()),
                    end: local(s.end()),
                }));
            }
        }
        self.cell_entities(t, texts, &options.tolerance, &mut entities)?;
        let props = EntityProps {
            layer: "0".to_owned(),
            ..EntityProps::default()
        };
        let name = self.drawn_block('T', record, entities, &props);
        Ok((name, record))
    }

    /// Adds an anonymous block of the letter `letter` that draws `entities`, and gives its name.
    pub(crate) fn drawn_block(
        &mut self,
        letter: char,
        record: Handle,
        entities: Vec<EntityKind>,
        props: &EntityProps,
    ) -> String {
        let name = loop {
            self.anonymous += 1;
            let name = format!("*{letter}{}", self.anonymous);
            if !self.blocks.values().any(|n| n.eq_ignore_ascii_case(&name)) {
                break name;
            }
        };
        let entities = entities.into_iter().map(|kind| Entity {
            head: self.head(record),
            props: props.clone(),
            ..Entity::new(kind)
        });
        let entities = entities.collect();
        self.drawn_blocks.push(DrawnBlock {
            name: name.clone(),
            record,
            entities,
        });
        name
    }

    fn cell_entities(
        &self,
        t: &Table,
        texts: &BTreeMap<(usize, usize), String>,
        tolerance: &Tolerance,
        out: &mut Vec<EntityKind>,
    ) -> Result<()> {
        let snapshot = self.snapshot;
        let values = match t.style {
            Some(id) => snapshot.get(snapshot.resolve(id)?)?.values.clone(),
            None => arc_draft::types::defaults(snapshot.registry(), TABLE_STYLE),
        };
        let style = Reader::new(snapshot.registry(), TABLE_STYLE, &values);
        let margin = style.f64_or("cell_margin", 1.0);
        let formats = ["title", "header", "data"].map(|name| row_format(style.get(name)));
        for p in place_rows(t, tolerance) {
            let kind = t.rows.get(p.row).map_or(RowKind::Data, |row| row.kind);
            let (text_style, format) = formats
                .get(kind as usize)
                .ok_or_else(|| invalid("table style"))?;
            for cell in t.cells.iter().filter(|c| c.row == p.row) {
                let span = t.merge_at(cell.row, cell.column);
                let (rows, columns) = span.map_or((1, 1), |m| (m.rows, m.columns));
                let before: f64 = t.widths.iter().take(cell.column).sum();
                let width: f64 = t.widths.iter().skip(cell.column).take(columns).sum();
                let height: f64 = t
                    .rows
                    .iter()
                    .skip(cell.row)
                    .take(rows)
                    .map(|r| r.height)
                    .sum();
                let x = p.x + before;
                let at = match format.alignment {
                    1 => x + width / 2.0,
                    2 => x + width - margin,
                    _ => x + margin,
                };
                let at = [at, p.top - height / 2.0, 0.0];
                if let Content::Block { block, scale } = &cell.content {
                    let name = block.and_then(|b| self.blocks.get(&b));
                    out.extend(name.map(|name| {
                        EntityKind::Insert(Insert {
                            block: name.clone(),
                            insert: at,
                            x_scale: Some(*scale),
                            y_scale: Some(*scale),
                            z_scale: Some(*scale),
                            ..Insert::default()
                        })
                    }));
                } else if let Some(text) = texts.get(&(cell.row, cell.column))
                    && !text.is_empty()
                {
                    out.push(EntityKind::MText(MText {
                        insert: at,
                        height: format.text_height,
                        attachment: Some(4 + i16::try_from(format.alignment.min(2)).unwrap_or(0)),
                        style: Some(self.text_style_entry(*text_style).0),
                        text: coded(text),
                        ..MText::default()
                    }));
                }
            }
        }
        Ok(())
    }

    /// Adds the blocks that draw the tables and dimensions, with their block records.
    pub(crate) fn add_drawn_blocks(&mut self, d: &mut Drawing) {
        for block in std::mem::take(&mut self.drawn_blocks) {
            if let Some(table) = d.tables.block_records.as_mut() {
                let owner = table.head.handle;
                table.entries.push(TableEntry {
                    head: arc_io_dxf::model::Head {
                        handle: Some(block.record),
                        owner,
                        app_groups: Vec::new(),
                    },
                    name: block.name.clone(),
                    flags: 0,
                    data: BlockRecord::default(),
                    extras: Vec::new(),
                    xdata: Vec::new(),
                });
            }
            let mut written = self.structural_block(&block.name, block.record);
            written.begin.props = EntityProps {
                layer: "0".to_owned(),
                ..EntityProps::default()
            };
            written.begin.kind = EntityKind::Block(BlockBegin {
                name: block.name,
                // An anonymous block.
                flags: 1,
                ..BlockBegin::default()
            });
            written.entities = block.entities;
            d.blocks.push(written);
        }
    }
}

/// `text` as multi-line text of the format.
fn coded(text: &str) -> String {
    text.split('\n').map(escape).collect::<Vec<_>>().join("\\P")
}
