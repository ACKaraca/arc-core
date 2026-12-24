//! Import mapping of the layouts of a drawing: each LAYOUT object with the block of its paper
//! space becomes a layout with its settings, entities and viewports.

use std::collections::{BTreeMap, BTreeSet};

use arc_base::math::Point2;
use arc_draft::types::SpaceUnit;
use arc_geom::{Curve2, Polyline2};
use arc_io_dxf::loss::Argument;
use arc_io_dxf::model::{Layout, Viewport, XData};
use arc_io_dxf::{Entity, EntityKind, Group, Object, ObjectKind, PreservedRecord};

use crate::error::reasons;
use crate::mapper::{Mapper, extra_f64, extra_int, hex};
use crate::plan::{Container, FOREIGN_LAYOUT, LayoutSpec, Shape, ViewportSpec};
use crate::records;

/// The viewport flag of a locked view.
pub(crate) const VIEWPORT_LOCKED: i32 = 0x4000;
/// The viewport flag of a boundary object that clips the viewport.
pub(crate) const VIEWPORT_CLIPPED: i32 = 0x1_0000;
/// The viewport flag of a viewport that shows nothing.
const VIEWPORT_OFF: i32 = 0x2_0000;
/// The group of the object that clips a viewport.
pub(crate) const VIEWPORT_CLIP: i16 = 340;

/// The group of the tab order in the row that keeps the plot settings of a layout; plot settings
/// have no group of that code.
pub(crate) const TAB_ORDER: i16 = 71;

/// The paper of a sheet whose file states none, in millimeters.
const DEFAULT_PAPER: [f64; 2] = [210.0, 297.0];

/// The paper space of a drawing: the entities of one block, with those of the ENTITIES section.
type Sheet<'a> = Vec<&'a Entity>;

/// The margins `[left, bottom, right, top]` of the sheet on a paper turned by `turns` quarter
/// turns counterclockwise, from the margins of the paper in the same order.
pub(crate) fn sheet_margins(paper: [f64; 4], turns: usize) -> [f64; 4] {
    let mut sheet = paper;
    sheet.rotate_left(turns % 4);
    sheet
}

/// The inverse of [`sheet_margins`].
pub(crate) fn paper_margins(sheet: [f64; 4], turns: usize) -> [f64; 4] {
    let mut paper = sheet;
    paper.rotate_right(turns % 4);
    paper
}

/// The quarter turns of the plot rotation code (group 73).
pub(crate) fn turns_of(settings: &[Group]) -> usize {
    extra_int(settings, 73)
        .and_then(|v| usize::try_from(v).ok())
        .filter(|v| *v < 4)
        .unwrap_or(0)
}

fn settings_text(settings: &[Group], code: i16) -> Option<String> {
    settings
        .iter()
        .find(|g| g.code == code)
        .and_then(Group::as_text)
        .map(crate::map_tables::clean_line)
        .filter(|t| !t.is_empty())
}

fn is_sheet_view(e: &Entity) -> bool {
    matches!(&e.kind, EntityKind::Viewport(v) if v.id == Some(1))
}

impl<'a> Mapper<'a> {
    /// Maps the layouts in tab order. Entities of paper space that no layout object claims are
    /// reported.
    pub(crate) fn map_layouts(&mut self) {
        let mut sheets = self.sheets();
        let d = self.d;
        let mut layouts: Vec<(usize, &Object, &Layout)> = d
            .objects
            .iter()
            .enumerate()
            .filter_map(|(at, o)| match &o.kind {
                ObjectKind::Layout(l) => Some((at, o, l)),
                _ => None,
            })
            .collect();
        let layers = self.layer_handles();
        let records: BTreeMap<u64, &[XData]> = d
            .tables
            .block_records
            .iter()
            .flat_map(|t| &t.entries)
            .filter_map(|e| Some((e.head.handle?.0, e.xdata.as_slice())))
            .collect();
        layouts.sort_by_key(|(_, _, l)| l.tab_order);
        for (at, object, layout) in layouts {
            let Some(record) = layout.block_record.map(|h| h.0) else {
                continue;
            };
            let has_paper = [44, 45]
                .iter()
                .all(|c| extra_f64(&layout.plot_settings, *c).is_some_and(positive));
            let used = sheets
                .get(&record)
                .is_some_and(|s| has_paper || s.iter().any(|e| !is_sheet_view(e)));
            // The sheet every file has, never set up and empty, is not a layout of the user.
            if !used {
                continue;
            }
            let Some(sheet) = sheets.remove(&record) else {
                continue;
            };
            let xdata = records.get(&record).copied().unwrap_or_default();
            self.map_layout((object, layout, xdata), &sheet, &layers);
            self.mapped_layouts.insert(at);
        }
        for e in sheets
            .into_values()
            .flatten()
            .filter(|e| e.props.paper_space)
        {
            self.note(
                reasons::PAPER_SPACE_SKIPPED,
                e.kind.type_name(),
                e.source_id(),
            );
        }
    }

    /// The paper spaces by the handle of their block record. Entities of the ENTITIES section
    /// belong to the space their owner names, or to the active one (`*Paper_Space`), which is
    /// number 0 when the file has no record of it.
    fn sheets(&self) -> BTreeMap<u64, Sheet<'a>> {
        let d = self.d;
        let mut records = BTreeMap::new();
        for entry in d.tables.block_records.iter().flat_map(|t| &t.entries) {
            let name = entry.name.to_lowercase();
            if let Some(h) = entry
                .head
                .handle
                .filter(|_| name.starts_with("*paper_space"))
            {
                records.entry(name).or_insert(h.0);
            }
        }
        let mut sheets: BTreeMap<u64, Sheet<'a>> =
            records.values().map(|h| (*h, Vec::new())).collect();
        for block in &d.blocks {
            if let EntityKind::Block(begin) = &block.begin.kind
                && let Some(record) = records.get(&begin.name.to_lowercase())
                && let Some(sheet) = sheets.get_mut(record)
            {
                sheet.extend(&block.entities);
            }
        }
        let active = records.get("*paper_space").copied().unwrap_or(0);
        for e in d.entities.iter().filter(|e| e.props.paper_space) {
            let owner = e.head.owner.map(|h| h.0).filter(|h| sheets.contains_key(h));
            sheets.entry(owner.unwrap_or(active)).or_default().push(e);
        }
        sheets
    }

    /// Maps one layout: its object, the extended data of its block record and its entities.
    fn map_layout(
        &mut self,
        (object, layout, record_xdata): (&Object, &Layout, &[XData]),
        sheet: &Sheet<'a>,
        layers: &BTreeMap<u64, String>,
    ) {
        let source = object.source_id();
        let spec = self.layout_spec(object, layout, record_xdata);
        let unit = spec.unit;
        let container = Container::Layout(self.layouts.len());
        self.layouts.push(spec);
        self.rep.mapped(1);
        // The settings the drafting model has no field for (printer, page setup, flags) and the tab
        // order stay with the layout, so an export writes them back.
        let record = PreservedRecord {
            kind: "LAYOUT".to_owned(),
            groups: std::iter::once(Group::int(TAB_ORDER, i64::from(layout.tab_order)))
                .chain(
                    layout
                        .plot_settings
                        .iter()
                        .filter(|g| g.code != TAB_ORDER && !records::is_handle_code(g.code))
                        .cloned(),
                )
                .collect(),
        };
        if !self.keep_quiet(&record, FOREIGN_LAYOUT, &container, None) {
            self.note(reasons::FOREIGN_OVERFLOW, "LAYOUT", source);
        }
        let by_handle: BTreeMap<u64, &Entity> = sheet
            .iter()
            .filter_map(|e| Some((e.source_id()?.0, *e)))
            .collect();
        let mut clips = BTreeSet::new();
        for e in sheet {
            let EntityKind::Viewport(v) = &e.kind else {
                continue;
            };
            if is_sheet_view(e) {
                continue;
            }
            if let Some(spec) = self.viewport(e, v, unit, &by_handle, layers, &mut clips) {
                self.rep.mapped(1);
                self.viewports.push((container.clone(), spec));
            }
        }
        for e in sheet {
            let clip = e.source_id().is_some_and(|h| clips.contains(&h.0));
            if !clip && !matches!(e.kind, EntityKind::Viewport(_)) {
                self.add_entity(e, &container, 1.0);
            }
        }
    }

    fn adjusted(&mut self, kind: &str, source: Option<arc_io_dxf::Handle>, what: &str) {
        self.rep.note(
            reasons::VALUE_ADJUSTED,
            kind,
            hex(source),
            &[("what", Argument::Text(what.to_owned()))],
        );
    }

    fn layout_spec(
        &mut self,
        object: &Object,
        layout: &Layout,
        record_xdata: &[XData],
    ) -> LayoutSpec {
        let source = object.source_id();
        let s = layout.plot_settings.as_slice();
        let real = |code: i16| extra_f64(s, code).filter(|v| v.is_finite());
        // Paper sizes and margins are in millimeters whatever the unit of the sheet.
        let unit = if extra_int(s, 72) == Some(0) {
            SpaceUnit::Inch
        } else {
            SpaceUnit::Millimeter
        };
        let mm = SpaceUnit::Millimeter.factor_to(unit);
        let stated = [44, 45].map(|c| real(c).filter(|v| positive(*v)));
        let (paper, turns) = if let [Some(w), Some(h)] = stated {
            ([w, h], turns_of(s))
        } else {
            self.adjusted("LAYOUT", source, "paper_size");
            (DEFAULT_PAPER, 1)
        };
        let landscape = turns % 2 == 1;
        let mut margins = sheet_margins(
            [40, 41, 42, 43].map(|c| real(c).unwrap_or(0.0).max(0.0)),
            turns,
        );
        let [across, up] = if landscape {
            [paper[1], paper[0]]
        } else {
            paper
        };
        if margins[0] + margins[2] >= across || margins[1] + margins[3] >= up {
            margins = [0.0; 4];
            self.adjusted("LAYOUT", source, "margins");
        }
        let plot_scale = match (real(142), real(143)) {
            (Some(n), Some(d)) if positive(n) && positive(d) && positive(n / d) => n / d,
            _ => 1.0,
        };
        let corner = |x, y| Some(Point2::new(real(x)?, real(y)?));
        let window = corner(48, 49)
            .zip(corner(140, 141))
            .filter(|(a, b)| a.x < b.x && a.y < b.y);
        let area = match (extra_int(s, 74), window) {
            (Some(1), _) => 1,
            (Some(4), Some(_)) => 2,
            (Some(5) | None, _) => 0,
            _ => {
                self.adjusted("LAYOUT", source, "plot_area");
                0
            }
        };
        let name = crate::map_tables::clean_line(&layout.name);
        let name = self.clip_name(&name, "LAYOUT", source);
        let mut text = |code| {
            let text = settings_text(s, code)?;
            Some(self.clip_name(&text, "LAYOUT", source))
        };
        let (paper_name, style_table) = (text(4), text(7));
        let space_source = layout.block_record;
        LayoutSpec {
            name: if name.is_empty() {
                "Layout".to_owned()
            } else {
                name
            },
            unit,
            paper_name,
            paper: paper.map(|v| v * mm),
            landscape,
            margins: margins.map(|v| v * mm),
            origin: Point2::new(real(46).unwrap_or(0.0) * mm, real(47).unwrap_or(0.0) * mm),
            plot_scale,
            style_table,
            area,
            window: window.filter(|_| area == 2),
            space_xdata: self.extended(record_xdata, "BLOCK_RECORD", space_source),
            xdata: self.extended(&object.xdata, "LAYOUT", source),
            space_source,
            source,
        }
    }

    fn layer_handles(&self) -> BTreeMap<u64, String> {
        self.d
            .tables
            .layers
            .iter()
            .flat_map(|t| &t.entries)
            .filter_map(|e| {
                let layer = self.layers.find(&e.name)?;
                Some((e.head.handle?.0, layer.name.clone()))
            })
            .collect()
    }

    /// A viewport that looks straight down at the model. Any other one, and one that is off, has
    /// no counterpart and is reported.
    fn viewport(
        &mut self,
        e: &Entity,
        v: &Viewport,
        unit: SpaceUnit,
        by_handle: &BTreeMap<u64, &Entity>,
        layers: &BTreeMap<u64, String>,
        clips: &mut BTreeSet<u64>,
    ) -> Option<ViewportSpec> {
        let source = e.source_id();
        let flags = v.flags.unwrap_or(0);
        let [dx, dy, dz] = v.view_direction.unwrap_or([0.0, 0.0, 1.0]);
        // Bit 1 of the flags is a perspective view.
        let plan = dx == 0.0 && dy == 0.0 && dz > 0.0 && flags & 1 == 0;
        let view_height = v.view_height.unwrap_or(0.0) * self.factor;
        let scale = v.height / view_height / self.o.target_unit.factor_to(unit);
        if !plan || flags & VIEWPORT_OFF != 0 {
            self.note(reasons::ENTITY_UNMAPPED, "VIEWPORT", source);
            return None;
        }
        let rotation = v.twist.unwrap_or(0.0).to_radians();
        let [cx, cy] = v.view_center.unwrap_or_default();
        let [tx, ty, _] = v.view_target.unwrap_or_default();
        // The view center is given in the turned view, relative to the target.
        let (sin, cos) = rotation.sin_cos();
        let view_center = Point2::new(
            (tx + cx * cos + cy * sin) * self.factor,
            (ty - cx * sin + cy * cos) * self.factor,
        );
        let center = Point2::new(v.center[0], v.center[1]);
        let finite = [center.x, center.y, view_center.x, view_center.y, rotation]
            .iter()
            .all(|c| c.is_finite());
        if !finite || ![v.width, v.height, scale].into_iter().all(positive) {
            self.note(reasons::GEOMETRY_INVALID, "VIEWPORT", source);
            return None;
        }
        let clip = if flags & VIEWPORT_CLIPPED == 0 {
            None
        } else {
            let clip = e
                .extras
                .iter()
                .find(|g| g.code == VIEWPORT_CLIP)
                .and_then(Group::as_handle)
                .and_then(|h| Some((h.0, self.clip_polyline(by_handle.get(&h.0)?)?)));
            if clip.is_none() {
                self.adjusted("VIEWPORT", source, "clip");
            }
            clip.map(|(handle, polyline)| {
                clips.insert(handle);
                polyline
            })
        };
        // The frame of a viewport is not drawn here, so its layer has no place to go.
        if !e
            .props
            .layer
            .eq_ignore_ascii_case(crate::export::FRAME_LAYER)
        {
            self.adjusted("VIEWPORT", source, "layer");
        }
        let mut frozen: Vec<String> = v
            .frozen_layers
            .iter()
            .filter_map(|h| layers.get(&h.0).cloned())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        frozen.truncate(usize::try_from(arc_draft::layout::MAX_OVERRIDES).unwrap_or(usize::MAX));
        Some(ViewportSpec {
            center,
            width: v.width,
            height: v.height,
            view_center,
            scale,
            rotation,
            clip,
            locked: flags & VIEWPORT_LOCKED != 0,
            frozen,
            xdata: self.extended(&e.xdata, "VIEWPORT", source),
            source,
        })
    }

    fn clip_polyline(&mut self, e: &Entity) -> Option<Polyline2> {
        if !matches!(&e.kind, EntityKind::LwPolyline(p) if p.flags & 1 != 0) {
            return None;
        }
        match self.map_shape(e, 1.0)?.shape {
            Shape::Curve(Curve2::Polyline(p)) if p.is_closed() => Some(p),
            _ => None,
        }
    }
}

fn positive(v: f64) -> bool {
    v.is_normal() && v > 0.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn margins_follow_the_turned_sheet() {
        // A quarter turn counterclockwise puts the left edge of the sheet at the paper's bottom.
        let paper = [1.0, 2.0, 3.0, 4.0];
        assert_eq!(sheet_margins(paper, 1), [2.0, 3.0, 4.0, 1.0]);
        for turns in 0..4 {
            assert_eq!(paper_margins(sheet_margins(paper, turns), turns), paper);
        }
    }
}
