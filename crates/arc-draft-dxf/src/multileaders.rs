//! Multi-leaders: a `MULTILEADER` entity states its geometry and sizes in a context block, with a block for
//! each side and one for each leader line, and then the properties it takes from its style.

use arc_base::math::{Point2, Vector2};
use arc_base::{ObjectId, Result};
use arc_doc::Value;
use arc_draft::leader::MULTILEADER;
use arc_io_dxf::model::EntityParts;
use arc_io_dxf::{Entity, EntityKind, Group, Handle, PreservedRecord, Value as Data};

use crate::annotation_styles::{BY_BLOCK, extra_handle, extra_text, flag};
use crate::arc_data::ArcData;
use crate::error::reasons;
use crate::export::{Exporter, invalid, note_what};
use crate::fields::Reader;
use crate::geo::pt;
use crate::map_text::strip_mtext;
use crate::mapper::{Built, Mapper, extra_f64, extra_int};
use crate::plan::{LeaderStyleSpec, MultiLeaderSpec, Shape};

/// The record type.
pub(crate) const RECORD: &str = "MULTILEADER";

/// The leader lines that meet the content at one side.
#[derive(Debug, Default)]
struct Side {
    /// Where the lines end and the landing starts.
    last: [f64; 3],
    /// The direction of the landing.
    along: [f64; 3],
    landing: f64,
    lines: Vec<Vec<[f64; 3]>>,
}

/// The groups of an entity by the block they are in.
#[derive(Debug, Default)]
struct Parsed {
    context: Vec<Group>,
    sides: Vec<Side>,
    own: Vec<Group>,
}

/// Sets the coordinate of the point with the base code `base` that `g` holds.
fn coordinate(g: &Group, base: i16, point: &mut [f64; 3]) {
    let at = match g.code - base {
        0 => 0,
        10 => 1,
        20 => 2,
        _ => return,
    };
    if let (Data::Double(v), Some(slot)) = (&g.value, point.get_mut(at)) {
        *slot = *v;
    }
}

fn parse(groups: &[Group]) -> Option<Parsed> {
    #[derive(Clone, Copy, PartialEq)]
    enum In {
        Own,
        Context,
        Side,
        Line,
    }
    let mut out = Parsed::default();
    let mut at = In::Own;
    for g in groups {
        let text = g.as_text();
        at = match (at, g.code, text) {
            (In::Own, 300, Some("CONTEXT_DATA{")) => In::Context,
            (In::Context, 302, Some("LEADER{")) => {
                out.sides.push(Side::default());
                In::Side
            }
            (In::Side, 304, Some("LEADER_LINE{")) => {
                out.sides.last_mut()?.lines.push(Vec::new());
                In::Line
            }
            (In::Line, 305, Some("}")) => In::Side,
            (In::Side, 303, Some("}")) => In::Context,
            (In::Context, 301, Some("}")) => In::Own,
            _ => {
                match at {
                    In::Own => out.own.push(g.clone()),
                    In::Context => out.context.push(g.clone()),
                    In::Side => {
                        let side = out.sides.last_mut()?;
                        coordinate(g, 10, &mut side.last);
                        coordinate(g, 11, &mut side.along);
                        if let (40, Data::Double(v)) = (g.code, &g.value) {
                            side.landing = *v;
                        }
                    }
                    In::Line => {
                        let line = out.sides.last_mut()?.lines.last_mut()?;
                        if g.code == 10 {
                            line.push([0.0; 3]);
                        }
                        if let Some(p) = line.last_mut() {
                            coordinate(g, 10, p);
                        }
                    }
                }
                at
            }
        };
    }
    (at == In::Own).then_some(out)
}

/// The enum code of the drafting attachment of a text attachment code: 0 top, 1 middle, 2 bottom. The
/// codes that name one line of the text are its middle when there is only one.
fn attachment(code: i64, one_line: bool) -> u32 {
    match code {
        0 => 0,
        1 | 6 | 7 if !one_line => 0,
        3 if !one_line => 2,
        4 | 5 | 8 => 2,
        _ => 1,
    }
}

impl Mapper<'_> {
    /// The multi-leader that `parts` holds; `None` when the drafting model cannot hold it.
    pub(crate) fn multileader(
        &mut self,
        e: &Entity,
        parts: &EntityParts,
        arc: &ArcData,
        f: f64,
    ) -> Option<Built> {
        let parsed = parse(&parts.body)?;
        let (own, context) = (parsed.own.as_slice(), parsed.context.as_slice());
        let side = parsed.sides.first()?;
        let content = match extra_int(own, 172) {
            Some(0) => 3,
            Some(1) => 1,
            Some(2) => 0,
            _ => return None,
        };
        let block = extra_handle(context, 341).or_else(|| extra_handle(own, 344));
        let block = block.and_then(|h| self.styles.blocks.get(&h)).cloned();
        let block = block.and_then(|name| self.blocks.find(&name).map(|b| b.name.clone()));
        if content == 1 && block.is_none() {
            return None;
        }
        let leaders: Vec<Vec<Point2>> = parsed
            .sides
            .iter()
            .flat_map(|s| &s.lines)
            .filter(|l| !l.is_empty())
            .map(|l| l.iter().map(|p| pt([p[0], p[1]], f)).collect())
            .collect();
        let landing = extra_int(own, 291) != Some(0);
        let along = Vector2::new(side.along[0], side.along[1]);
        let length = along.x.hypot(along.y);
        let left = along.x < 0.0;
        if parsed.sides.len() > 1 {
            self.note_what(reasons::VALUE_ADJUSTED, e, "leader_sides");
        }
        if length == 0.0 || along.y.abs() > 1e-6 * length || extra_int(own, 170) == Some(2) {
            self.note_what(reasons::VALUE_ADJUSTED, e, "leader_shape");
        }
        let reach = if landing { side.landing.max(0.0) } else { 0.0 };
        let toward = if left { -reach } else { reach };
        let position = pt([side.last[0] + toward, side.last[1]], f);
        let (text, formatted) = strip_mtext(extra_text(context, 304).unwrap_or_default());
        let text = if content == 0 {
            self.content(e, &text, formatted, false)
        } else {
            String::new()
        };
        let code = extra_int(own, if left { 95 } else { 173 }).unwrap_or(1);
        let block_scale = extra_f64(context, 16).filter(|s| s.is_finite() && *s > 0.0);
        let style = self.leader_style_for(e, own, context, (f, landing, reach), arc);
        let spec = MultiLeaderSpec {
            leaders,
            position,
            left,
            content,
            attachment: attachment(code, !text.contains('\n')),
            text,
            block: block.filter(|_| content == 1),
            block_scale: block_scale.unwrap_or(1.0),
            style: Some(style),
        };
        Built::with_z(Shape::MultiLeader(spec), vec![side.last[2]])
    }

    /// The style whose values the entity shows: its own, or one like it with the values the entity states
    /// itself. A leader of Arc with annotation scales states those of a scale.
    fn leader_style_for(
        &mut self,
        e: &Entity,
        own: &[Group],
        context: &[Group],
        (f, landing, reach): (f64, bool, f64),
        arc: &ArcData,
    ) -> String {
        let name = extra_handle(own, 340).and_then(|h| self.styles.leaders.get(&h).cloned());
        let base = name
            .as_ref()
            .and_then(|n| self.leader_styles.find(n))
            .cloned();
        if let (Some(name), Some(_)) = (&name, arc.get("annotative")) {
            return name.clone();
        }
        let base = base.unwrap_or_else(|| LeaderStyleSpec {
            name: name.unwrap_or_else(|| "Standard".to_owned()),
            ..LeaderStyleSpec::default()
        });
        let size = |code: i16, or: f64| {
            let v = extra_f64(context, code).filter(|v| v.is_finite() && *v >= 0.0);
            v.map_or(or, |v| v * f)
        };
        let handle = extra_handle(own, 342);
        let arrow = match self.styles.arrow(handle) {
            // Arc writes an arrowhead that needs a block with the style only.
            Some(0) if handle.is_none() => base.arrow,
            Some(arrow) => arrow,
            None => {
                self.note_what(reasons::VALUE_ADJUSTED, e, "arrow");
                base.arrow
            }
        };
        let text_style = extra_handle(context, 340).or_else(|| extra_handle(own, 343));
        let want = LeaderStyleSpec {
            text_style: self
                .text_style_of(text_style)
                .or_else(|| base.text_style.clone()),
            text_height: size(41, base.text_height),
            arrow,
            arrow_size: size(140, base.arrow_size),
            landing,
            landing_length: reach * f,
            gap: size(145, base.gap),
            ..base
        };
        self.leader_style_like(want)
    }
}

/// A point of the entity as groups with the base code `base`.
fn put(out: &mut Vec<Group>, base: i16, p: Point2, z: f64) {
    out.extend([
        Group::double(base, p.x),
        Group::double(base + 10, p.y),
        Group::double(base + 20, z),
    ]);
}

/// What the entity shows: the text, or the record and the scale of a block.
#[derive(Clone, Copy)]
enum Shown<'a> {
    Text(&'a str),
    Block(Handle, f64),
    Nothing,
}

fn points(value: &Value) -> Vec<Point2> {
    let Value::List(items) = value else {
        return Vec::new();
    };
    let point = |v: &Value| match v {
        Value::Point2(p) => Some(*p),
        _ => None,
    };
    items.iter().filter_map(point).collect()
}

/// The sizes of a multi-leader in the drawing.
struct Sizes {
    scale: f64,
    text: f64,
    arrow: f64,
    gap: f64,
    landing: Option<f64>,
}

impl Exporter<'_> {
    /// The multi-leader `r` as a record with its own groups only, and its values without a place there.
    pub(crate) fn multileader(&mut self, r: &Reader<'_>, z: f64) -> Result<(EntityKind, ArcData)> {
        let snapshot = self.snapshot;
        let style_id = r.reference("style");
        let style = self.annotation_style(style_id, true);
        let values = match style_id {
            Some(id) => snapshot.get(snapshot.resolve(id)?)?.values.clone(),
            None => arc_draft::types::defaults(snapshot.registry(), arc_draft::style::LEADER_STYLE),
        };
        let s = Reader::new(snapshot.registry(), arc_draft::style::LEADER_STYLE, &values);
        let mut arc = ArcData::default();
        let (position, scale) = self.text_rendition(r, MULTILEADER);
        if r.bool_or("annotative", false) {
            arc.push("annotative", "1".to_owned());
        }
        let size = |name: &str, or: f64| s.f64_or(name, or) * scale;
        let sizes = Sizes {
            scale,
            text: size("text_height", arc_draft::text::DEFAULT_HEIGHT),
            arrow: size("arrow_size", 2.5),
            gap: size("text_gap", 0.625),
            landing: s
                .bool_or("landing", true)
                .then(|| size("landing_length", 2.5)),
        };
        let frame = self.tolerance_text(r);
        let shown = match r.enum_code("content") {
            Some(1) => match r.reference("block") {
                Some(block) => {
                    let record = self.block_handles.get(&block).copied();
                    let record = record.ok_or_else(|| invalid("leader block"))?;
                    Shown::Block(record, r.f64_or("block_scale", 1.0) * scale)
                }
                None => Shown::Nothing,
            },
            Some(2) => Shown::Text(&frame),
            Some(3) => Shown::Nothing,
            _ => Shown::Text(r.text("text").unwrap_or_default()),
        };
        let leaders: Vec<Vec<Point2>> = match r.get("leaders") {
            Some(Value::List(items)) => items.iter().map(points).collect(),
            _ => Vec::new(),
        };
        let left = r.enum_code("direction") == Some(1);
        let attachment = match r.enum_code("attachment") {
            Some(0) => 0,
            Some(2) => 4,
            _ => 2,
        };
        let mut out = vec![Group::text(100, "AcDbMLeader"), Group::int(270, 2)];
        let place = (position, z, left);
        let text_style = s.reference("text_style");
        self.context(
            &mut out,
            (shown, attachment, text_style),
            &sizes,
            place,
            &leaders,
        );
        self.properties(&mut out, (shown, attachment, text_style), &sizes, style);
        Ok((
            EntityKind::Preserved(PreservedRecord {
                kind: RECORD.to_owned(),
                groups: out,
            }),
            arc,
        ))
    }

    /// The cells of a tolerance frame as lines of text: the format's leader has no published place for them.
    fn tolerance_text(&mut self, r: &Reader<'_>) -> String {
        let (Some(2), Some(Value::List(rows))) = (r.enum_code("content"), r.get("tolerance"))
        else {
            return String::new();
        };
        note_what(
            &mut self.rep,
            reasons::EXPORT_APPROXIMATED,
            MULTILEADER,
            "tolerance_frame",
        );
        let cell = |v: &Value| match v {
            Value::String(s) => Some(s.clone()),
            _ => None,
        };
        let line = |row: &Value| match row {
            Value::List(cells) => cells
                .iter()
                .filter_map(cell)
                .collect::<Vec<_>>()
                .join(" | "),
            _ => String::new(),
        };
        rows.iter().map(line).collect::<Vec<_>>().join("\n")
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one group list in the order of the format"
    )]
    fn context(
        &self,
        out: &mut Vec<Group>,
        (shown, attachment, text_style): (Shown<'_>, i64, Option<ObjectId>),
        sizes: &Sizes,
        (position, z, left): (Point2, f64, bool),
        leaders: &[Vec<Point2>],
    ) {
        let sign = if left { -1.0 } else { 1.0 };
        let landing = sizes.landing.unwrap_or(0.0);
        let anchor = Point2::new(position.x + sign * sizes.gap, position.y);
        out.push(Group::text(300, "CONTEXT_DATA{"));
        out.push(Group::double(40, sizes.scale));
        put(out, 10, anchor, z);
        out.extend([
            Group::double(41, sizes.text),
            Group::double(140, sizes.arrow),
            Group::double(145, sizes.gap),
            Group::int(174, 1),
            Group::int(175, 1),
            Group::int(176, 0),
            Group::int(177, 0),
        ]);
        let text = match shown {
            Shown::Text(text) => Some(text),
            _ => None,
        };
        out.push(flag(290, text.is_some()));
        if let Some(text) = text {
            #[expect(clippy::cast_precision_loss, reason = "a count of lines")]
            let lines = text.split('\n').count() as f64;
            // The line distance of the format is 5/3 of the text height.
            let height = sizes.text * (1.0 + (lines - 1.0) * 5.0 / 3.0);
            let up = match attachment {
                0 => 0.0,
                4 => height,
                _ => height / 2.0,
            };
            let (_, style) = self.text_style_entry(text_style);
            let body: Vec<String> = text
                .split('\n')
                .map(crate::export_entities::escape)
                .collect();
            out.push(Group::text(304, body.join("\\P")));
            put(out, 11, Point2::origin(), 1.0);
            out.extend(style.map(|h| Group::text(340, h.to_hex())));
            put(out, 12, Point2::new(anchor.x, anchor.y + up), z);
            put(out, 13, Point2::new(1.0, 0.0), 0.0);
            out.extend([
                Group::double(42, 0.0),
                Group::double(43, 0.0),
                Group::double(44, 0.0),
                Group::double(45, 1.0),
                Group::int(170, 1),
                Group::int(90, BY_BLOCK),
                Group::int(171, if left { 3 } else { 1 }),
                Group::int(172, 5),
                Group::int(91, BY_BLOCK),
                Group::double(141, 1.5),
                Group::int(92, 0),
                flag(291, false),
                flag(292, false),
                Group::int(173, 0),
                flag(293, false),
                Group::double(142, 0.0),
                Group::double(143, 0.0),
                flag(294, false),
                flag(295, true),
            ]);
        }
        out.push(flag(296, matches!(shown, Shown::Block(..))));
        if let Shown::Block(record, scale) = shown {
            out.push(Group::text(341, record.to_hex()));
            put(out, 14, Point2::origin(), 1.0);
            put(out, 15, anchor, z);
            put(out, 16, Point2::new(scale, scale), scale);
            out.extend([Group::double(46, 0.0), Group::int(93, BY_BLOCK)]);
            let (x, y) = (anchor.x, anchor.y);
            #[rustfmt::skip]
            let matrix = [
                scale, 0.0, 0.0, x,
                0.0, scale, 0.0, y,
                0.0, 0.0, scale, z,
                0.0, 0.0, 0.0, 1.0,
            ];
            out.extend(matrix.map(|v| Group::double(47, v)));
        }
        put(out, 110, Point2::origin(), 0.0);
        put(out, 111, Point2::new(1.0, 0.0), 0.0);
        put(out, 112, Point2::new(0.0, 1.0), 0.0);
        out.push(flag(297, false));
        out.push(Group::text(302, "LEADER{"));
        out.extend([flag(290, true), flag(291, true)]);
        put(
            out,
            10,
            Point2::new(position.x - sign * landing, position.y),
            z,
        );
        put(out, 11, Point2::new(sign, 0.0), 0.0);
        out.extend([Group::int(90, 0), Group::double(40, landing)]);
        for (at, line) in (0_i64..).zip(leaders) {
            out.push(Group::text(304, "LEADER_LINE{"));
            for p in line {
                put(out, 10, *p, z);
            }
            out.extend([Group::int(91, at), Group::text(305, "}")]);
        }
        out.extend([
            Group::int(271, 0),
            Group::text(303, "}"),
            Group::int(272, 9),
            Group::int(273, 9),
            Group::text(301, "}"),
        ]);
    }

    fn properties(
        &self,
        out: &mut Vec<Group>,
        (shown, attachment, text_style): (Shown<'_>, i64, Option<ObjectId>),
        sizes: &Sizes,
        style: Handle,
    ) {
        out.extend([
            Group::text(340, style.to_hex()),
            Group::int(90, 0),
            Group::int(170, 1),
            Group::int(91, BY_BLOCK),
        ]);
        out.extend(self.by_block.map(|h| Group::text(341, h.to_hex())));
        out.extend([
            Group::int(171, -2),
            flag(290, true),
            flag(291, sizes.landing.is_some()),
            Group::double(41, sizes.landing.unwrap_or(0.0) / sizes.scale),
            Group::double(42, sizes.arrow / sizes.scale),
            Group::int(
                172,
                match shown {
                    Shown::Nothing => 0,
                    Shown::Block(..) => 1,
                    Shown::Text(_) => 2,
                },
            ),
        ]);
        let (_, text) = self.text_style_entry(text_style);
        out.extend(text.map(|h| Group::text(343, h.to_hex())));
        out.extend([
            Group::int(173, attachment),
            Group::int(95, attachment),
            Group::int(174, 1),
            Group::int(175, 0),
            Group::int(92, BY_BLOCK),
            flag(292, false),
        ]);
        let mut scale = 1.0;
        if let Shown::Block(record, s) = shown {
            out.push(Group::text(344, record.to_hex()));
            scale = s / sizes.scale;
        }
        out.push(Group::int(93, BY_BLOCK));
        put(out, 10, Point2::new(scale, scale), scale);
        out.extend([
            Group::double(43, 0.0),
            // The block hangs by its base point.
            Group::int(176, 1),
            flag(293, false),
            flag(294, false),
            Group::int(178, 0),
            Group::int(179, 1),
            Group::double(45, sizes.scale),
            Group::int(271, 0),
            Group::int(272, 9),
            Group::int(273, 9),
        ]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_that_do_not_close_are_refused() {
        let open = [
            Group::text(100, "AcDbMLeader"),
            Group::text(300, "CONTEXT_DATA{"),
            Group::text(302, "LEADER{"),
            Group::double(10, 1.0),
        ];
        assert!(parse(&open).is_none());
        let mut closed = open.to_vec();
        closed.extend([Group::text(303, "}"), Group::text(301, "}")]);
        let parsed = parse(&closed).unwrap();
        assert_eq!(parsed.sides.len(), 1);
    }
}
