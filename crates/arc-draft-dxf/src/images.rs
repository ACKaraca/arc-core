//! Raster images: the entity with the definition of its file, its reactor, the image dictionary and
//! the drawing's raster settings.
//!
//! The file places an image by its lower left corner and the vectors of one pixel. A clip boundary
//! is in pixels: x from the left edge and y down from the top edge, with 0 at the center of the
//! first pixel. A wipeout has the same boundary.

use std::collections::{BTreeMap, BTreeSet};

use arc_base::Result;
use arc_base::math::{Point2, Vector2};
use arc_draft::image::{Adjust, IMAGE, MAX_PIXEL_SIDE, Placed};
use arc_geom::{Curve2, Polyline2};
use arc_io_dxf::model::{Class, Dictionary, DictionaryEntry, Image};
use arc_io_dxf::{Drawing, Entity, EntityKind, Group, Handle, Object, ObjectKind, PreservedRecord};

use crate::error::reasons;
use crate::export::{Exporter, note_what};
use crate::fields::Reader;
use crate::map_hatch::closed_polyline;
use crate::mapper::{Built, Mapper};
use crate::plan::{ImageSpec, Shape};

const DEFINITION: &str = "IMAGEDEF";
const REACTOR: &str = "IMAGEDEF_REACTOR";
const VARIABLES: &str = "RASTERVARIABLES";
const DICTIONARY: &str = "ACAD_IMAGE_DICT";
const VARIABLES_ENTRY: &str = "ACAD_IMAGE_VARS";

/// The display flags of an image: shown, also when it is turned, with its clip.
const SHOWN: i16 = 1 | 2 | 4;
const TRANSPARENT: i16 = 8;

/// The class records a reader needs for the types of this module: record name, class name,
/// application, proxy flags and whether it is an entity.
const CLASSES: [(&str, &str, &str, i32, bool); 5] = [
    ("IMAGE", "AcDbRasterImage", "ISM", 127, true),
    (DEFINITION, "AcDbRasterImageDef", "ISM", 0, false),
    (REACTOR, "AcDbRasterImageDefReactor", "ISM", 1, false),
    (VARIABLES, "AcDbRasterVariables", "ISM", 0, false),
    ("WIPEOUT", "AcDbWipeout", "WipeOut", 127, true),
];

/// What the import knows of the images of a file.
#[derive(Debug, Default)]
pub(crate) struct FileImages {
    /// The path of each image definition.
    paths: BTreeMap<u64, String>,
    /// Whether the drawing shows the frames of its images.
    framed: bool,
    /// The objects that the mapped images replace.
    pub(crate) replaced: BTreeSet<u64>,
    variables: Option<u64>,
}

impl FileImages {
    pub(crate) fn of(d: &Drawing) -> Self {
        let mut out = Self {
            framed: true,
            ..Self::default()
        };
        for o in &d.objects {
            let ObjectKind::Preserved(r) = &o.kind else {
                continue;
            };
            let Some(handle) = r.handle() else {
                continue;
            };
            let group = |code| r.groups.iter().find(|g| g.code == code);
            match r.kind.as_str() {
                DEFINITION => {
                    if let Some(path) = group(1).and_then(Group::as_text) {
                        out.paths.insert(handle.0, path.to_owned());
                    }
                }
                VARIABLES => {
                    out.framed = crate::mapper::extra_int(&r.groups, 70) != Some(0);
                    out.variables = Some(handle.0);
                }
                _ => {}
            }
        }
        out
    }

    /// Marks the dictionaries that name replaced objects only, so they are not kept empty.
    pub(crate) fn replace_dictionaries(&mut self, d: &Drawing) {
        for o in &d.objects {
            if let (Some(handle), ObjectKind::Dictionary(dict)) = (o.head.handle, &o.kind)
                && !dict.entries.is_empty()
                && dict
                    .entries
                    .iter()
                    .all(|e| self.replaced.contains(&e.handle.0))
            {
                self.replaced.insert(handle.0);
            }
        }
    }

    /// `d` without the entries of replaced objects.
    pub(crate) fn remaining(&self, d: &Dictionary) -> Dictionary {
        let mut d = d.clone();
        d.entries.retain(|e| !self.replaced.contains(&e.handle.0));
        d
    }
}

/// The boundary of `i` in the drawing; `f` scales its lengths. `whole` ignores the clip.
fn boundary(i: &Image, whole: bool, f: f64) -> Option<Polyline2> {
    let (u, v) = (i.u_vector, i.v_vector);
    let world = |[px, py]: [f64; 2]| {
        let (x, y) = (px + 0.5, i.size[1] - (py + 0.5));
        Point2::new(
            (i.insert[0] + u[0] * x + v[0] * y) * f,
            (i.insert[1] + u[1] * x + v[1] * y) * f,
        )
    };
    let corners = |a: [f64; 2], b: [f64; 2]| {
        vec![world([a[0], b[1]]), world(b), world([b[0], a[1]]), world(a)]
    };
    let points = match (i.clip_type, i.clip_vertices.as_slice()) {
        _ if whole => corners([-0.5, -0.5], [i.size[0] - 0.5, i.size[1] - 0.5]),
        (Some(1) | None, [a, b]) => corners(*a, *b),
        (_, []) => corners([-0.5, -0.5], [i.size[0] - 0.5, i.size[1] - 0.5]),
        (_, vs) => vs.iter().map(|p| world(*p)).collect(),
    };
    let raw: Vec<(Point2, f64)> = points.into_iter().map(|p| (p, 0.0)).collect();
    match closed_polyline(&raw) {
        Some(Curve2::Polyline(p)) => Some(p),
        _ => None,
    }
}

impl Mapper<'_> {
    pub(crate) fn wipeout(&mut self, e: &Entity, w: &Image, f: f64) -> Option<Built> {
        if let Some(p) = boundary(w, false, f) {
            return Built::with_z(Shape::Wipeout(p), vec![w.insert[2]]);
        }
        self.note(reasons::GEOMETRY_INVALID, "WIPEOUT", e.source_id());
        None
    }

    pub(crate) fn image(&mut self, e: &Entity, i: &Image, f: f64) -> Option<Built> {
        let path = i
            .definition
            .and_then(|h| self.images.paths.get(&h.0))
            .filter(|p| !p.is_empty())
            .cloned();
        let Some(path) = path else {
            self.note(reasons::REFERENCE_UNRESOLVED, "IMAGE", e.source_id());
            return None;
        };
        let display = i.display.unwrap_or(SHOWN);
        let clipped = i.clipping.unwrap_or(0) != 0 && display & 4 != 0;
        let scaled = |v: [f64; 3], n: f64| Vector2::new(v[0] * n * f, v[1] * n * f);
        let (width, height) = (scaled(i.u_vector, i.size[0]), scaled(i.v_vector, i.size[1]));
        let side = |n: f64| {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "clamped to the range of a side"
            )]
            let n = n.round().clamp(1.0, f64::from(MAX_PIXEL_SIDE)) as u32;
            n
        };
        let area = width.x * height.y - width.y * height.x;
        let shown = boundary(i, !clipped, f).filter(|_| area.is_finite() && area != 0.0);
        let Some(shown) = shown else {
            self.note(reasons::GEOMETRY_INVALID, "IMAGE", e.source_id());
            return None;
        };
        if display & 1 == 0 {
            self.note_what(reasons::VALUE_ADJUSTED, e, "image_hidden");
        }
        if clipped && crate::mapper::extra_int(&e.extras, 290).is_some_and(|mode| mode != 0) {
            self.note_what(reasons::VALUE_ADJUSTED, e, "clip_inverted");
        }
        let percent = |v: Option<i16>, default: u8| {
            v.map_or(default, |v| {
                u8::try_from(v.clamp(0, 100)).unwrap_or(default)
            })
        };
        let handles = [i.definition, i.reactor].into_iter().flatten().map(|h| h.0);
        let handles: Vec<u64> = handles.chain(self.images.variables).collect();
        self.images.replaced.extend(handles);
        let spec = ImageSpec {
            image: Placed {
                path,
                boundary: shown,
                position: Point2::new(i.insert[0] * f, i.insert[1] * f),
                width,
                height,
                adjust: Adjust {
                    brightness: percent(i.brightness, 50),
                    contrast: percent(i.contrast, 50),
                    fade: percent(i.fade, 0),
                    transparent: display & TRANSPARENT != 0,
                },
            },
            pixels: [side(i.size[0]), side(i.size[1])],
            frame: self.images.framed,
        };
        Built::with_z(Shape::Image(spec), vec![i.insert[2]])
    }
}

/// The handles of an image and of its reactor.
type User = (Handle, Handle);

/// The images an export wrote.
#[derive(Debug, Default)]
pub(crate) struct WrittenImages {
    /// The definition of each file and size in pixels, with the images and reactors that use it.
    definitions: BTreeMap<(String, [i64; 2]), (Handle, Vec<User>)>,
    /// Whether an image was written with its frame, and whether one was without.
    frames: [bool; 2],
}

/// The boundary `p` as clip vertices of an image of `pixels`, whose first vertex is repeated.
fn clip_vertices(
    points: &[Point2],
    pixels: [f64; 2],
    unit: impl Fn(Point2) -> [f64; 2],
) -> Vec<[f64; 2]> {
    let pixel = |p: &Point2| {
        let [x, y] = unit(*p);
        [x * pixels[0] - 0.5, (1.0 - y) * pixels[1] - 0.5]
    };
    points.iter().chain(points.first()).map(pixel).collect()
}

impl Exporter<'_> {
    pub(crate) fn wipeout(&mut self, r: &Reader<'_>, z: f64) -> Result<EntityKind> {
        let polyline: Polyline2 = self.geometry(r)?;
        if r.bool_or("frame", false) {
            note_what(
                &mut self.rep,
                reasons::EXPORT_APPROXIMATED,
                arc_draft::types::WIPEOUT,
                "wipeout_frame",
            );
        }
        let points: Vec<Point2> = polyline.vertices().iter().map(|v| v.point).collect();
        let first = points.first().copied().unwrap_or_default();
        let (low, high) = points.iter().fold((first, first), |(low, high), p| {
            (
                Point2::new(low.x.min(p.x), low.y.min(p.y)),
                Point2::new(high.x.max(p.x), high.y.max(p.y)),
            )
        });
        // A boundary without a width or a height still needs an image that has them.
        let side = |d: f64| if d > 0.0 { d } else { 1.0 };
        let (w, h) = (side(high.x - low.x), side(high.y - low.y));
        Ok(EntityKind::Wipeout(Image {
            class_version: Some(0),
            insert: [low.x, low.y, z],
            u_vector: [w, 0.0, 0.0],
            v_vector: [0.0, h, 0.0],
            size: [1.0, 1.0],
            display: Some(SHOWN),
            clipping: Some(1),
            brightness: Some(50),
            contrast: Some(50),
            fade: Some(0),
            clip_type: Some(2),
            clip_vertices: clip_vertices(&points, [1.0, 1.0], |p| {
                [(p.x - low.x) / w, (p.y - low.y) / h]
            }),
            ..Image::default()
        }))
    }

    /// The image `r`, whose entity gets the handle `own`.
    pub(crate) fn image(&mut self, r: &Reader<'_>, z: f64, own: Handle) -> Result<EntityKind> {
        let image = Placed::from_values(r.values())?;
        let sides = [r.i64_or("pixel_width", 1), r.i64_or("pixel_height", 1)];
        #[expect(clippy::cast_precision_loss, reason = "at most 2^20")]
        let pixels = sides.map(|n| n as f64);
        let reactor = self.handle();
        let key = (image.path.clone(), sides);
        let definition = match self.images.definitions.get(&key) {
            Some((handle, _)) => *handle,
            None => self.handle(),
        };
        let entry = self.images.definitions.entry(key);
        let (_, users) = entry.or_insert_with(|| (definition, Vec::new()));
        users.push((own, reactor));
        let framed = usize::from(!r.bool_or("frame", true));
        if let Some(seen) = self.images.frames.get_mut(framed) {
            *seen = true;
        }
        let vertices = image.boundary.vertices();
        if vertices.iter().any(|v| v.bulge != 0.0) {
            note_what(&mut self.rep, reasons::EXPORT_APPROXIMATED, IMAGE, "clip");
        }
        let whole = image.is_whole();
        let (clip_type, clip) = if whole {
            (1, vec![[-0.5, -0.5], [pixels[0] - 0.5, pixels[1] - 0.5]])
        } else {
            let points: Vec<Point2> = vertices.iter().map(|v| v.point).collect();
            (2, clip_vertices(&points, pixels, |p| image.unit(p)))
        };
        let pixel = |v: Vector2, n: f64| [v.x / n, v.y / n, 0.0];
        let transparent = if image.adjust.transparent {
            TRANSPARENT
        } else {
            0
        };
        Ok(EntityKind::Image(Image {
            class_version: Some(0),
            insert: [image.position.x, image.position.y, z],
            u_vector: pixel(image.width, pixels[0]),
            v_vector: pixel(image.height, pixels[1]),
            size: pixels,
            definition: Some(definition),
            display: Some(SHOWN | transparent),
            clipping: Some(i16::from(!whole)),
            brightness: Some(i16::from(image.adjust.brightness)),
            contrast: Some(i16::from(image.adjust.contrast)),
            fade: Some(i16::from(image.adjust.fade)),
            reactor: Some(reactor),
            clip_type: Some(clip_type),
            clip_vertices: clip,
        }))
    }

    /// Adds what the written images refer to, and the entries of `root`, the first of `objects`.
    pub(crate) fn image_objects(&mut self, root: Handle, objects: &mut Vec<Object>) {
        let written = std::mem::take(&mut self.images);
        if written.definitions.is_empty() {
            return;
        }
        if written.frames == [true, true] {
            note_what(
                &mut self.rep,
                reasons::EXPORT_APPROXIMATED,
                IMAGE,
                "image_frame",
            );
        }
        let entry = |name: String, handle: Handle| DictionaryEntry {
            name,
            handle,
            hard_owner: true,
        };
        let record = |kind: &str, handle: Handle, owner: Handle, body: Vec<Group>| {
            let mut groups = vec![Group::text(5, handle.to_hex())];
            let (reactors, body): (Vec<Group>, Vec<Group>) = body
                .into_iter()
                .partition(|g| g.code == 330 && kind == DEFINITION);
            if !reactors.is_empty() {
                groups.push(Group::text(102, "{ACAD_REACTORS"));
                groups.extend(reactors);
                groups.push(Group::text(102, "}"));
            }
            groups.push(Group::text(330, owner.to_hex()));
            groups.extend(body);
            Object::new(ObjectKind::Preserved(PreservedRecord {
                kind: kind.to_owned(),
                groups,
            }))
        };
        let (list, variables) = (self.handle(), self.handle());
        let mut entries = Vec::new();
        let mut names = BTreeSet::new();
        let mut records = Vec::new();
        for ((path, sides), (handle, users)) in written.definitions {
            let file = path.rsplit(['/', '\\']).next().unwrap_or_default();
            let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
            let mut name = if stem.is_empty() { "Image" } else { stem }.to_owned();
            if !names.insert(name.to_lowercase()) {
                name = format!("{name}_{}", handle.to_hex());
                names.insert(name.to_lowercase());
            }
            entries.push(entry(name, handle));
            #[expect(clippy::cast_precision_loss, reason = "at most 2^20")]
            let [w, h] = sides.map(|n| n as f64);
            let mut body = vec![Group::text(330, list.to_hex())];
            body.extend(users.iter().map(|(_, r)| Group::text(330, r.to_hex())));
            body.extend([
                Group::text(100, "AcDbRasterImageDef"),
                Group::int(90, 0),
                Group::text(1, path),
                Group::double(10, w),
                Group::double(20, h),
                Group::double(11, 1.0),
                Group::double(21, 1.0),
                Group::int(280, 1),
                Group::int(281, 0),
            ]);
            records.push(record(DEFINITION, handle, list, body));
            for (image, reactor) in users {
                let body = vec![
                    Group::text(100, "AcDbRasterImageDefReactor"),
                    Group::int(90, 2),
                    Group::text(330, image.to_hex()),
                ];
                records.push(record(REACTOR, reactor, image, body));
            }
        }
        let settings = vec![
            Group::text(100, "AcDbRasterVariables"),
            Group::int(90, 0),
            Group::int(70, i64::from(written.frames[0])),
            Group::int(71, 1),
            Group::int(72, 0),
        ];
        records.push(record(VARIABLES, variables, root, settings));
        if let Some(Object {
            kind: ObjectKind::Dictionary(d),
            ..
        }) = objects.first_mut()
        {
            d.entries.push(entry(DICTIONARY.to_owned(), list));
            d.entries.push(entry(VARIABLES_ENTRY.to_owned(), variables));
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
}

/// Adds the class records that the records of `d` need and the file did not have.
pub(crate) fn add_classes(d: &mut Drawing, counts: &BTreeMap<String, u64>) {
    for (record, class, application, flags, entity) in
        CLASSES.into_iter().chain(crate::annotation_styles::CLASSES)
    {
        let known = d
            .classes
            .iter()
            .any(|c| c.dxf_name.eq_ignore_ascii_case(record));
        if !known && counts.contains_key(&record.to_lowercase()) {
            d.classes.push(Class {
                dxf_name: record.to_owned(),
                class_name: class.to_owned(),
                application: application.to_owned(),
                proxy_flags: flags,
                instance_count: Some(0),
                was_proxy: 0,
                is_entity: i16::from(entity),
                ..Class::default()
            });
        }
    }
}
