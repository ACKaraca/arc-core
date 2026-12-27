//! Writing a drawing as a DWG file (CORE-IO-012).
//!
//! The drawing is written as DXF text in memory, the wrapped library reads that text and writes the DWG
//! file, and this crate reads the file again and compares it with the text. The report therefore tells
//! what the file holds, not what the library was asked to write.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use arc_base::{Cancel, Error, Limits, Result};
use arc_io_dxf::loss::{Direction, LossHeader};
use arc_io_dxf::model::{Entity, Table};
use arc_io_dxf::{
    Drawing, EntityKind, Group, Handle, LossReport, PreservedRecord, ReadOptions, Value, Version,
    entity_records,
};

use crate::error::{codes, reasons};
use crate::loss::LossLog;
use crate::{error, library, read};

/// Options of [`write`].
pub struct WriteOptions {
    /// The target version, 2000 to 2018.
    pub version: Version,
    /// The limits of the text in memory and of the file that is read again.
    pub limits: Limits,
    /// Cancelling it makes the write return `base.cancelled` before the next step.
    pub cancel: Cancel,
}

impl Default for WriteOptions {
    fn default() -> Self {
        Self {
            version: Version::R2018,
            limits: Limits::DEFAULT,
            cancel: Cancel::new(),
        }
    }
}

/// The result of a write.
#[derive(Debug, Clone, PartialEq)]
pub struct WriteOutput {
    /// The file bytes.
    pub bytes: Vec<u8>,
    /// What the file does not hold, or holds in another form, found by reading it again.
    pub report: LossReport,
}

/// Writes a drawing as a DWG file, reads the file again and reports the differences.
///
/// # Errors
///
/// `io.dwg.version_unsupported` for a target before 2000, the errors of [`arc_io_dxf::write`], those of
/// [`read`] when the written file cannot be read again, `io.limit_exceeded`, `io.dwg.library_failed` when the wrapped library fails,
/// and `base.cancelled`.
pub fn write(drawing: &Drawing, options: &WriteOptions) -> Result<WriteOutput> {
    if options.version < Version::R2000 {
        return Err(Error::new(codes::VERSION_UNSUPPORTED)
            .with_arg("version", options.version.code().to_owned()));
    }
    let limits = options.limits;
    let cancel = &options.cancel;
    let mut log = LossLog::bounded();
    let exact = with_exact_curves(drawing, &mut log);
    let drawing = exact.as_ref().unwrap_or(drawing);
    // The newest version: the library converts what an older one has no record for.
    let mut to_text = arc_io_dxf::WriteOptions::for_version(Version::R2018);
    to_text.cancel = cancel.clone();
    let text = arc_io_dxf::write(drawing, &mut to_text)?.bytes;
    let size = u64::try_from(text.len()).unwrap_or(u64::MAX);
    if size > limits.decompressed_bytes {
        return Err(error::limit("decompressed_bytes", size));
    }
    let options_of = |input_bytes| {
        let mut read = ReadOptions::with_limits(Limits {
            input_bytes,
            ..limits
        });
        read.cancel = cancel.clone();
        read
    };
    let before = arc_io_dxf::read(&text, &mut options_of(size))?.drawing;
    cancel.check()?;
    let bytes = library::write(text, options.version)?;
    cancel.check()?;
    let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    let after = read(&bytes, &mut options_of(size))?.drawing;
    compare(&before, &after, &mut log)?;
    let header = LossHeader::new(
        "dwg",
        options.version.name(),
        Direction::Export,
        Some(limits),
    );
    Ok(WriteOutput {
        bytes,
        report: log.finish(header),
    })
}

/// The drawing without the fit points of the curves that have control points, when there are such curves. A
/// DWG file holds one of the two, and only the control points state the same curve for every program.
fn with_exact_curves(drawing: &Drawing, log: &mut LossLog) -> Option<Drawing> {
    let both = |entity: &Entity| match &entity.kind {
        EntityKind::Spline(s) => !s.control_points.is_empty() && !s.fit_points.is_empty(),
        _ => false,
    };
    let count = entities(drawing).filter(|e| both(e)).count();
    if count == 0 {
        return None;
    }
    log.add(reasons::FIT_POINTS_DROPPED, "SPLINE", None, count as u64);
    let mut exact = drawing.clone();
    let members = exact.blocks.iter_mut().flat_map(|b| &mut b.entities);
    for entity in exact.entities.iter_mut().chain(members) {
        if both(entity)
            && let EntityKind::Spline(spline) = &mut entity.kind
        {
            spline.fit_points.clear();
        }
    }
    Some(exact)
}

/// The entities of the spaces and of the block definitions.
fn entities(drawing: &Drawing) -> impl Iterator<Item = &Entity> {
    let members = drawing.blocks.iter().flat_map(|b| &b.entities);
    drawing.entities.iter().chain(members)
}

/// Adds to `log` what `after` lacks of `before` or holds in another form.
fn compare(before: &Drawing, after: &Drawing, log: &mut LossLog) -> Result<()> {
    let written: HashMap<Handle, &Entity> = entities(after)
        .filter_map(|e| Some((e.source_id()?, e)))
        .collect();
    for entity in entities(before) {
        let kind = entity.kind.type_name();
        match entity.source_id().and_then(|h| written.get(&h)) {
            None => log.add(reasons::ENTITY_NOT_WRITTEN, kind, None, 1),
            Some(found) if same(entity, found)? => log.add_mapped(1),
            Some(_) => log.add(reasons::ENTITY_CHANGED, kind, None, 1),
        }
    }
    let (a, b) = (&before.tables, &after.tables);
    names(log, "LAYER", a.layers.as_ref(), b.layers.as_ref());
    names(log, "LTYPE", a.linetypes.as_ref(), b.linetypes.as_ref());
    names(log, "STYLE", a.styles.as_ref(), b.styles.as_ref());
    names(log, "DIMSTYLE", a.dimstyles.as_ref(), b.dimstyles.as_ref());
    let blocks = (a.block_records.as_ref(), b.block_records.as_ref());
    names(log, "BLOCK_RECORD", blocks.0, blocks.1);
    let kinds = |drawing: &Drawing| {
        let mut kinds: BTreeMap<String, u64> = BTreeMap::new();
        for object in &drawing.objects {
            *kinds.entry(object.kind.type_name().to_owned()).or_default() += 1;
        }
        kinds
    };
    let found = kinds(after);
    for (kind, count) in kinds(before) {
        let lost = count.saturating_sub(found.get(&kind).copied().unwrap_or(0));
        log.add(reasons::OBJECT_NOT_WRITTEN, &kind, None, lost);
    }
    Ok(())
}

/// Counts the entries of a table that the written file does not have.
fn names<T>(log: &mut LossLog, kind: &str, before: Option<&Table<T>>, after: Option<&Table<T>>) {
    let of = |table: Option<&Table<T>>| -> BTreeSet<String> {
        let entries = table.into_iter().flat_map(|t| &t.entries);
        // The file gives anonymous blocks names of its own.
        let named = entries.filter(|e| !e.name.starts_with("*D"));
        named.map(|e| e.name.to_uppercase()).collect()
    };
    let lost = of(before).difference(&of(after)).count();
    log.add(reasons::TABLE_ENTRY_NOT_WRITTEN, kind, None, lost as u64);
}

/// Whether two entities have the same values.
fn same(a: &Entity, b: &Entity) -> Result<bool> {
    let (a, b) = (entity_records(a)?, entity_records(b)?);
    if a.len() != b.len() {
        return Ok(false);
    }
    for (a, b) in a.iter().zip(&b) {
        if a.kind != b.kind {
            return Ok(false);
        }
        // What only the file states is a default made explicit; what only the text states is lost.
        for code in a.groups.iter().map(|g| g.code).collect::<BTreeSet<_>>() {
            if is_own(&a.kind, code) || (matches!(code, 11 | 21 | 31) && is_left_baseline(a)) {
                continue;
            }
            let of = |groups: &[Group]| -> Vec<Value> {
                let groups = groups.iter().filter(|g| g.code == code);
                groups.map(|g| g.value.clone()).collect()
            };
            let (a_values, b_values) = (of(&a.groups), of(&b.groups));
            let equal = if b_values.iter().all(is_zero) {
                a_values.iter().all(is_zero)
            } else if matches!(a.kind.as_str(), "MULTILEADER" | "ACAD_TABLE") {
                // Its lines or cells state codes of the record again: they are more, in the same order.
                let mut found = b_values.iter();
                a_values.iter().all(|a| found.any(|b| near(a, b)))
            } else {
                a_values.len() == b_values.len()
                    && a_values.iter().zip(&b_values).all(|(a, b)| near(a, b))
            };
            // Bits that a file derives from the rest of the record.
            let derived = match (a.kind.as_str(), code) {
                // The viewport is on.
                ("VIEWPORT", 90) => 0x8000,
                // The curve lies in a plane or is straight.
                ("SPLINE", 70) => 8 | 16,
                // The block belongs to this dimension only.
                ("DIMENSION", 70) => 32,
                _ => 0,
            };
            let flags = |values: &[Value]| match values {
                [Value::Int(flags)] if derived != 0 => Some(flags | derived),
                _ => None,
            };
            let flags = flags(&a_values).is_some_and(|a| Some(a) == flags(&b_values));
            if !(equal || flags) {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// Whether a file states a group of a record in its own way, without a meaning for the drawing: handles,
/// class names, groups of applications, the number of a viewport, the value flags of a table, and the layer
/// of a vertex, which is that of its polyline.
fn is_own(kind: &str, code: i16) -> bool {
    matches!(code, 5 | 100 | 102 | 320..=369 | 390..=399 | 1005)
        || matches!(
            (kind, code),
            ("VIEWPORT", 68 | 69) | ("VERTEX" | "SEQEND", 8) | ("ACAD_TABLE", 90)
        )
}

/// Whether a line of text stands on its start point, so that its second point has no meaning.
fn is_left_baseline(record: &PreservedRecord) -> bool {
    let mut justification = record.groups.iter().filter(|g| matches!(g.code, 72..=74));
    matches!(record.kind.as_str(), "TEXT" | "ATTRIB" | "ATTDEF")
        && justification.all(|g| is_zero(&g.value))
}

fn is_zero(value: &Value) -> bool {
    match value {
        Value::Text(text) => text.is_empty(),
        Value::Double(number) => *number == 0.0,
        Value::Int(number) => *number == 0,
        Value::Bool(flag) => !flag,
        Value::Bytes(bytes) => bytes.is_empty(),
    }
}

fn near(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Double(a), Value::Double(b)) => {
            (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.0)
        }
        // Names do not tell letter cases apart, and the names of anonymous blocks are given by the file.
        (Value::Text(a), Value::Text(b)) => {
            a.to_uppercase() == b.to_uppercase() || (a.starts_with("*D") && b.starts_with("*D"))
        }
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use arc_io_dxf::model::{Line, Spline};

    use super::*;

    fn line(to: f64) -> Entity {
        let mut entity = Entity::new(EntityKind::Line(Line {
            start: [0.0; 3],
            end: [to, 0.0, 0.0],
        }));
        entity.head.handle = Some(Handle(0x100));
        entity
    }

    fn reasons_of(before: &Drawing, after: &Drawing) -> Vec<String> {
        let mut log = LossLog::bounded();
        compare(before, after, &mut log).expect("comparable drawings");
        let report = log.finish(LossHeader::new("dwg", "", Direction::Export, None));
        report.items.into_iter().map(|item| item.reason).collect()
    }

    #[test]
    fn a_lost_entity_and_a_changed_one_are_told_apart() {
        let with = |entities| Drawing {
            entities,
            ..Drawing::default()
        };
        let before = with(vec![line(1.0)]);
        assert!(reasons_of(&before, &before).is_empty());
        assert!(reasons_of(&before, &with(vec![line(1.0 + 1e-12)])).is_empty());
        assert_eq!(
            reasons_of(&before, &with(vec![line(2.0)])),
            ["io.dwg.entity_changed"]
        );
        assert_eq!(
            reasons_of(&before, &with(Vec::new())),
            ["io.dwg.entity_not_written"]
        );
    }

    #[test]
    fn a_curve_with_fit_points_keeps_its_control_points() {
        let at = |x: f64, y: f64| [x, y, 0.0];
        let spline = Spline {
            degree: 3,
            knots: vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
            control_points: vec![at(0.0, 0.0), at(1.0, 2.0), at(3.0, 2.0), at(4.0, 0.0)],
            fit_points: vec![at(0.0, 0.0), at(2.0, 1.5), at(4.0, 0.0)],
            ..Spline::default()
        };
        let drawing = Drawing {
            entities: vec![Entity::new(EntityKind::Spline(spline.clone())), line(5.0)],
            ..Drawing::default()
        };
        for version in Version::ALL {
            let options = WriteOptions {
                version,
                ..WriteOptions::default()
            };
            let written = write(&drawing, &options);
            if version < Version::R2000 {
                assert!(written.is_err(), "{version:?}");
                continue;
            }
            let written = written.unwrap_or_else(|e| panic!("{version:?}: {}", e.code()));
            assert_eq!(&written.bytes[..6], version.code().as_bytes());
            let items = &written.report.items;
            let items: Vec<_> = items
                .iter()
                .map(|i| (i.reason.as_str(), i.record_kind.as_deref()))
                .collect();
            assert_eq!(
                items,
                [("io.dwg.fit_points_dropped", Some("SPLINE"))],
                "{version:?}"
            );
            let mut options = ReadOptions::with_limits(Limits::DEFAULT);
            let back = read(&written.bytes, &mut options).expect("a readable file");
            let found = back.drawing.entities.iter().find_map(|e| match &e.kind {
                EntityKind::Spline(s) => Some(&s.control_points),
                _ => None,
            });
            assert_eq!(found, Some(&spline.control_points));
        }
    }

    #[test]
    fn the_sample_keeps_everything_and_a_layer_without_entry_is_reported() {
        let bytes = crate::testing::sample_dwg_bytes().expect("a sample");
        let mut options = ReadOptions::with_limits(Limits::DEFAULT);
        let mut drawing = read(&bytes, &mut options)
            .expect("a readable sample")
            .drawing;
        let written = write(&drawing, &WriteOptions::default()).expect("a written sample");
        assert_eq!(written.report.items, []);
        assert_eq!(
            written.report.summary.mapped,
            entities(&drawing).count() as u64
        );
        drawing.entities[0].props.layer = "NO SUCH LAYER".to_owned();
        let written = write(&drawing, &WriteOptions::default()).expect("a written sample");
        assert_eq!(written.report.items[0].reason, "io.dwg.entity_changed");
    }

    #[test]
    fn a_cancelled_write_and_a_text_over_the_limit_return_no_file() {
        let code = |options| write(&Drawing::default(), &options).map_err(|e| e.code().to_string());
        let options = WriteOptions::default();
        options.cancel.cancel();
        assert_eq!(code(options), Err("base.cancelled".to_owned()));
        let mut options = WriteOptions::default();
        options.limits.decompressed_bytes = 10;
        assert_eq!(code(options), Err("io.limit_exceeded".to_owned()));
    }
}
