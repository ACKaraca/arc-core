//! Export of the layouts of a document: the paper spaces with their block records, LAYOUT
//! objects, viewports and entities.

use std::collections::BTreeMap;

use arc_base::math::Point2;
use arc_base::{ObjectId, Result};
use arc_doc::Value;
use arc_doc::relationship::ReferenceField;
use arc_draft::layout::{LAYOUT, VIEWPORT, sheet_size};
use arc_draft::types::{SPACE, SpaceKind, SpaceUnit};
use arc_geom::Polyline2;
use arc_geom::encoding::GeomCodec;
use arc_io_dxf::loss::Argument;
use arc_io_dxf::model::{Block, EntityProps, Head, Layout, Viewport};
use arc_io_dxf::{Entity, EntityKind, Group, Handle, Object, ObjectKind};

use crate::apply::free_name;
use crate::error::reasons;
use crate::export::{Exporter, FRAME_LAYER, invalid, note_what};
use crate::export_entities::lw_polyline;
use crate::fields::Reader;
use crate::map_layouts::{
    TAB_ORDER, VIEWPORT_CLIP, VIEWPORT_CLIPPED, VIEWPORT_LOCKED, paper_margins, turns_of,
};
use crate::mapper::{extra_f64, extra_int};
use crate::plan::{FOREIGN_LAYOUT, decode_record};

/// The viewport flag every viewport carries.
const VIEWPORT_ALWAYS: i32 = 0x8000;
/// The plot flags of a layout without stored ones: plot styles, lineweights, viewports first.
const PLOT_FLAGS: i64 = 32 | 128 | 512;
/// The plot flag that takes the scale from the list of standard scales.
const PLOT_STANDARD_SCALE: i64 = 16;

/// A paper space the export writes.
pub(crate) struct Sheet {
    /// The layout space; `None` for the empty sheet a file needs when the document has no layout.
    pub(crate) space: Option<ObjectId>,
    /// The layout name.
    pub(crate) name: String,
    /// The name of the block of the paper space.
    pub(crate) block: String,
    /// The handle of its block record.
    pub(crate) record: Handle,
    /// The handle of the viewport that shows the sheet itself.
    view: Option<Handle>,
}

impl Exporter<'_> {
    /// The layouts written with the model space `model`: every layout space without viewports or
    /// with one that shows `model`: those of a file in their tab order, then the others by name.
    /// The ones not written are reported.
    pub(crate) fn sheets(&mut self, model: ObjectId) -> Result<Vec<Sheet>> {
        let snapshot = self.snapshot;
        let mut found = Vec::new();
        for (_, object) in snapshot.iter_type(SPACE)? {
            let r = Reader::new(snapshot.registry(), SPACE, &object.values);
            if r.enum_code("kind") == Some(SpaceKind::Layout as u32) {
                let tab = self
                    .foreign
                    .get(&(object.id, FOREIGN_LAYOUT))
                    .and_then(|rows| decode_record(&rows.first()?.data))
                    .and_then(|r| extra_int(&r.groups, TAB_ORDER))
                    .unwrap_or(i64::MAX);
                let name = r.text("name").unwrap_or_default().to_owned();
                found.push((tab, name, object.id));
            }
        }
        found.sort();
        let mut names = BTreeMap::from([("model".to_owned(), 2)]);
        let mut sheets = Vec::new();
        for (_, name, space) in found {
            let views = self.owned(space, VIEWPORT)?;
            let mut shows = views.is_empty();
            for id in views {
                shows |= self.shown_model(id)? == Some(model);
            }
            if !shows {
                self.rep.note(reasons::EXPORT_UNMAPPED, "LAYOUT", None, &[]);
                continue;
            }
            let written = free_name(&layout_name(&name), &mut names);
            if written != name {
                self.rep.note(
                    reasons::NAME_ADJUSTED,
                    "LAYOUT",
                    None,
                    &[("what", Argument::Text(name))],
                );
            }
            sheets.push((Some(space), written));
        }
        if sheets.is_empty() {
            sheets.push((None, "Layout1".to_owned()));
        }
        Ok(sheets
            .into_iter()
            .enumerate()
            .map(|(at, (space, name))| {
                let fresh = self.handle();
                let record = self.handle_for(fresh, space, "BLOCK_RECORD");
                if let Some(space) = space {
                    self.written.push((space, record));
                }
                Sheet {
                    space,
                    name,
                    block: match at.checked_sub(1) {
                        None => "*Paper_Space".to_owned(),
                        Some(n) => format!("*Paper_Space{n}"),
                    },
                    record,
                    view: None,
                }
            })
            .collect())
    }

    /// The objects of type `key` that `space` owns, in identifier order.
    fn owned(&self, space: ObjectId, key: &str) -> Result<Vec<ObjectId>> {
        let mut out = Vec::new();
        for r in self.snapshot.referrers(space) {
            if r.field == ReferenceField::Owner {
                let handle = self.snapshot.resolve(r.source)?;
                if self.snapshot.type_key(handle).map(arc_doc::TypeKey::as_str) == Some(key) {
                    out.push(r.source);
                }
            }
        }
        out.sort();
        Ok(out)
    }

    fn shown_model(&self, viewport: ObjectId) -> Result<Option<ObjectId>> {
        let object = self.snapshot.get(self.snapshot.resolve(viewport)?)?;
        let r = Reader::new(self.snapshot.registry(), VIEWPORT, &object.values);
        Ok(r.reference("model"))
    }

    fn space_unit(&self, space: ObjectId) -> Result<SpaceUnit> {
        let object = self.snapshot.get(self.snapshot.resolve(space)?)?;
        let r = Reader::new(self.snapshot.registry(), SPACE, &object.values);
        Ok(r.enum_code("unit")
            .and_then(SpaceUnit::of)
            .unwrap_or(SpaceUnit::Unitless))
    }

    /// The entities of each sheet: the view of the sheet itself, the viewports with their clip
    /// boundaries, then the drafted entities. Those of the first sheet, the active one, are
    /// returned; the others go into the blocks of their sheets, which start at `blocks[1]`.
    pub(crate) fn sheet_entities(
        &mut self,
        model: (ObjectId, SpaceUnit),
        sheets: &mut [Sheet],
        blocks: &mut [Block],
    ) -> Result<Vec<Entity>> {
        let layers: BTreeMap<ObjectId, Handle> = self.written.iter().copied().collect();
        let mut active = Vec::new();
        for (at, sheet) in sheets.iter_mut().enumerate() {
            let Some(space) = sheet.space else {
                continue;
            };
            let unit = self.space_unit(space)?;
            let view = self.sheet_view(space, sheet.record)?;
            sheet.view = view.head.handle;
            let mut entities = vec![view];
            let mut number = 1_i16;
            for id in self.owned(space, VIEWPORT)? {
                if self.shown_model(id)? != Some(model.0) {
                    self.rep
                        .note(reasons::EXPORT_UNMAPPED, "VIEWPORT", None, &[]);
                    continue;
                }
                number = number.saturating_add(1);
                let scale = model.1.factor_to(unit);
                self.viewport(id, number, sheet.record, scale, &layers, &mut entities)?;
            }
            self.sheet_unit = Some(unit);
            let drafted = self.container_entities(space, sheet.record);
            self.sheet_unit = None;
            entities.extend(drafted?);
            for e in &mut entities {
                e.props.paper_space = true;
            }
            match blocks.get_mut(at + 1) {
                Some(block) if at > 0 => block.entities = entities,
                _ => active = entities,
            }
        }
        Ok(active)
    }

    fn frame(&mut self, owner: Handle, kind: EntityKind) -> Entity {
        Entity {
            head: Head {
                handle: Some(self.handle()),
                owner: Some(owner),
                app_groups: Vec::new(),
            },
            props: EntityProps {
                layer: FRAME_LAYER.to_owned(),
                ..EntityProps::default()
            },
            kind,
            extras: Vec::new(),
            xdata: Vec::new(),
        }
    }

    /// The viewport number 1 of a sheet, through which an editor shows the sheet itself.
    fn sheet_view(&mut self, space: ObjectId, record: Handle) -> Result<Entity> {
        let (w, h) = match self.owned(space, LAYOUT)?.first() {
            Some(id) => {
                let object = self.snapshot.get(self.snapshot.resolve(*id)?)?;
                sheet_size(&object.values)
            }
            None => (1.0, 1.0),
        };
        Ok(self.frame(
            record,
            EntityKind::Viewport(Viewport {
                center: [w / 2.0, h / 2.0, 0.0],
                width: w,
                height: h,
                status: Some(1),
                id: Some(1),
                view_center: Some([w / 2.0, h / 2.0]),
                view_direction: Some([0.0, 0.0, 1.0]),
                view_target: Some([0.0; 3]),
                lens: Some(50.0),
                view_height: Some(h),
                flags: Some(VIEWPORT_ALWAYS),
                ..Viewport::default()
            }),
        ))
    }

    /// Adds the viewport `id` and the boundary that clips it to `out`; `unit_factor` converts a
    /// model length to the unit of the sheet.
    fn viewport(
        &mut self,
        id: ObjectId,
        number: i16,
        record: Handle,
        unit_factor: f64,
        layers: &BTreeMap<ObjectId, Handle>,
        out: &mut Vec<Entity>,
    ) -> Result<()> {
        let object = self.snapshot.get(self.snapshot.resolve(id)?)?;
        let r = Reader::new(self.snapshot.registry(), VIEWPORT, &object.values);
        let point = |name| match r.get(name) {
            Some(Value::Point2(p)) => *p,
            _ => Point2::origin(),
        };
        let (center, eye) = (point("center"), point("view_center"));
        let height = r.f64_or("height", 0.0);
        let rotation = r.f64_or("rotation", 0.0);
        let (sin, cos) = rotation.sin_cos();
        let overrides = arc_draft::layout::overrides_of(&object.values);
        let other = overrides.layers.values().any(|o| {
            o.color.is_some()
                || o.linetype.is_some()
                || o.lineweight.is_some()
                || o.transparency.is_some()
        });
        if other {
            note_what(
                &mut self.rep,
                reasons::EXPORT_APPROXIMATED,
                "VIEWPORT",
                "layer_overrides",
            );
        }
        let mut flags = VIEWPORT_ALWAYS;
        if r.bool_or("locked", false) {
            flags |= VIEWPORT_LOCKED;
        }
        let clip = match r.get("clip") {
            Some(Value::Geometry(bytes)) => {
                let polyline = Polyline2::decode(&bytes.0, &arc_base::Limits::DEFAULT)
                    .map_err(|e| invalid("clip").with_source(e))?;
                flags |= VIEWPORT_CLIPPED;
                Some(self.frame(record, EntityKind::LwPolyline(lw_polyline(&polyline))))
            }
            _ => None,
        };
        let mut e = self.frame(
            record,
            EntityKind::Viewport(Viewport {
                center: [center.x, center.y, 0.0],
                width: r.f64_or("width", 0.0),
                height,
                status: Some(number),
                id: Some(number),
                // The center of the view, in the turned view and relative to the target.
                view_center: Some([eye.x * cos - eye.y * sin, eye.x * sin + eye.y * cos]),
                view_direction: Some([0.0, 0.0, 1.0]),
                view_target: Some([0.0; 3]),
                lens: Some(50.0),
                view_height: Some(height / (r.f64_or("scale", 1.0) * unit_factor)),
                twist: Some(rotation.to_degrees()),
                flags: Some(flags),
                frozen_layers: overrides
                    .frozen
                    .iter()
                    .filter_map(|l| layers.get(l).copied())
                    .collect(),
                ..Viewport::default()
            }),
        );
        let handle = self.handle_for(e.head.handle.unwrap_or_default(), Some(id), "VIEWPORT");
        e.head.handle = Some(handle);
        e.xdata = self.xdata_of(id);
        if let Some(clip) = clip.as_ref().and_then(|c| c.head.handle) {
            e.extras.push(Group::text(VIEWPORT_CLIP, clip.to_hex()));
        }
        self.written.push((id, handle));
        self.rep.mapped(1);
        out.push(e);
        out.extend(clip);
        Ok(())
    }

    /// The LAYOUT object of `sheet`, on tab `order` of the layouts dictionary `owner`.
    pub(crate) fn layout_object(
        &mut self,
        sheet: &Sheet,
        order: i16,
        owner: Handle,
    ) -> Result<Object> {
        let settings = match sheet.space {
            Some(space) => self.owned(space, LAYOUT)?.first().copied(),
            None => None,
        };
        let fresh = self.handle();
        let handle = self.handle_for(fresh, settings, "LAYOUT");
        let plot_settings = match (sheet.space, settings) {
            (Some(space), Some(id)) => {
                self.written.push((id, handle));
                self.rep.mapped(1);
                self.plot_settings(space, id)?
            }
            _ => Vec::new(),
        };
        let mut object = Object::new(ObjectKind::Layout(Layout {
            plot_settings,
            name: sheet.name.clone(),
            flags: 1,
            tab_order: order,
            block_record: Some(sheet.record),
            viewport: sheet.view,
        }));
        object.head.handle = Some(handle);
        object.head.owner = Some(owner);
        if let Some(id) = settings {
            object.xdata = self.xdata_of(id);
        }
        Ok(object)
    }

    /// The plot settings of the layout `id` written over the ones an import kept with `space`.
    fn plot_settings(&mut self, space: ObjectId, id: ObjectId) -> Result<Vec<Group>> {
        let object = self.snapshot.get(self.snapshot.resolve(id)?)?;
        let r = Reader::new(self.snapshot.registry(), LAYOUT, &object.values);
        let unit = self.space_unit(space)?;
        let mut out = self
            .preserved_records(space, FOREIGN_LAYOUT)
            .into_iter()
            .next()
            .map(|r| r.groups)
            .unwrap_or_default();
        out.retain(|g| g.code != TAB_ORDER);
        let point = |name| match r.get(name) {
            Some(Value::Point2(p)) => *p,
            _ => Point2::origin(),
        };
        let mm = unit.factor_to(SpaceUnit::Millimeter);
        // A sheet is in millimeters or inches; a sheet in another unit is written in millimeters
        // with the conversion in its plot scale, so its paper size stays right.
        let (paper_unit, to_paper) = if unit == SpaceUnit::Inch {
            (0, 1.0)
        } else {
            (1, mm)
        };
        let landscape = r.enum_code("orientation") == Some(1);
        let turns = Some(turns_of(&out))
            .filter(|t| (t % 2 == 1) == landscape)
            .unwrap_or(usize::from(landscape));
        let margins = ["margin_left", "margin_bottom", "margin_right", "margin_top"]
            .map(|name| r.f64_or(name, 0.0) * mm);
        let [left, bottom, right, top] = paper_margins(margins, turns);
        let scale = r.f64_or("plot_scale", 1.0) * to_paper;
        let flags = extra_int(&out, 70).unwrap_or(PLOT_FLAGS);

        // A ratio such as 1:50 stays as the file states it.
        let ratio = match (extra_f64(&out, 142), extra_f64(&out, 143)) {
            (Some(n), Some(d)) if (n / d).to_bits() == scale.to_bits() => (n, d),
            _ => (scale, 1.0),
        };
        let area = match r.enum_code("plot_area") {
            Some(1) => 1,
            Some(2) => 4,
            _ => 5,
        };
        let (min, max) = (point("window_min"), point("window_max"));
        let origin = point("origin");
        for code in [1, 2, 6] {
            if !out.iter().any(|g| g.code == code) {
                out.push(Group::text(code, ""));
            }
        }
        for group in [
            Group::text(4, r.text("paper_name").unwrap_or_default()),
            Group::double(40, left),
            Group::double(41, bottom),
            Group::double(42, right),
            Group::double(43, top),
            Group::double(44, r.f64_or("paper_width", 0.0) * mm),
            Group::double(45, r.f64_or("paper_height", 0.0) * mm),
            Group::double(46, origin.x * mm),
            Group::double(47, origin.y * mm),
            Group::double(48, min.x),
            Group::double(49, min.y),
            Group::double(140, max.x),
            Group::double(141, max.y),
            Group::double(142, ratio.0),
            Group::double(143, ratio.1),
            Group::int(70, flags & !PLOT_STANDARD_SCALE),
            Group::int(72, paper_unit),
            Group::int(73, i64::try_from(turns).unwrap_or(0)),
            Group::int(74, area),
            Group::text(7, r.text("plot_style_table").unwrap_or_default()),
            Group::double(147, scale),
        ] {
            match out.iter_mut().find(|g| g.code == group.code) {
                Some(old) => *old = group,
                None => out.push(group),
            }
        }
        Ok(out)
    }
}

/// `name` without the characters a layout name cannot hold.
fn layout_name(name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| {
            if c.is_control() || r#"<>/\":;?*|,=`"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    if name.trim().is_empty() {
        "Layout".to_owned()
    } else {
        name
    }
}
