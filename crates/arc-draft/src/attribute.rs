//! Attribute definitions of a block: their data, the text format of their values and the place a
//! reference shows a value at (CORE-DRAFT-023).
//!
//! A definition keeps the data of its attributes in `attributes` and, since schema version 1.1, their
//! text format in `attribute_formats`, one record per tag. An attribute without a record has the
//! default format.

use std::collections::BTreeMap;

use arc_base::math::{Point2, Vector2};
use arc_base::{ObjectId, Result};
use arc_doc::{Bound, FieldDecl, Value, ValueType};

use crate::display::{
    DisplayOptions, Primitive, Reader, lay_out, placed_text, read_flag, read_number,
    text_primitives, text_style_of,
};
use crate::style::{TEXT_STYLE, style_reference};
use crate::text::{DEFAULT_HEIGHT, paragraphs_from_plain};
use crate::text_layout::{Columns, HAlign, TextInput, VAlign};
use crate::types::{
    MAX_ATTRIBUTES, NAME_BYTES, f64_at, real, reference_at, table, text_at, variants,
};

/// The text format of an attribute.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AttributeFormat {
    /// The text height in units of the block; 0 takes the height of the style.
    pub height: f64,
    /// The rotation in radians.
    pub rotation: f64,
    /// The horizontal scale of the glyphs; absent takes that of the style.
    pub width_factor: Option<f64>,
    /// The slant in radians; absent takes that of the style.
    pub oblique: Option<f64>,
    /// The horizontal justification: 0 left, 1 center, 2 right.
    pub halign: u32,
    /// The vertical justification: 0 baseline, 1 bottom, 2 middle, 3 top.
    pub valign: u32,
    /// The text style; absent is the default font.
    pub style: Option<ObjectId>,
}

impl Default for AttributeFormat {
    fn default() -> Self {
        Self {
            height: DEFAULT_HEIGHT,
            rotation: 0.0,
            width_factor: None,
            oblique: None,
            halign: 0,
            valign: 0,
            style: None,
        }
    }
}

/// An attribute definition of a block.
#[derive(Debug, Clone, PartialEq)]
pub struct Attribute {
    /// The tag, which names the value in a reference.
    pub tag: String,
    /// The question asked for the value.
    pub prompt: String,
    /// The value of a new reference, and of every reference when `constant`.
    pub default: String,
    /// Whether the value is the same in every reference.
    pub constant: bool,
    /// Whether the value is not drawn.
    pub invisible: bool,
    /// Whether a new reference takes the default without a question.
    pub preset: bool,
    /// Whether the value may have several lines.
    pub multiline: bool,
    /// The justification point in coordinates of the block.
    pub position: Point2,
    /// The text format.
    pub format: AttributeFormat,
}

/// The declaration of `attribute_formats`.
pub(crate) fn formats_field() -> FieldDecl {
    let optional = |name: &str, min: f64| {
        FieldDecl::new(name, ValueType::F64)
            .with_bound(Bound::Real { min, max: f64::MAX })
            .optional()
    };
    let record = ValueType::Record(vec![
        FieldDecl::new("tag", ValueType::String).with_bound(Bound::Length { max: NAME_BYTES }),
        real("height", 0.0, 0.0, f64::MAX),
        real("rotation", 0.0, f64::MIN, f64::MAX),
        optional("width_factor", f64::MIN_POSITIVE),
        optional("oblique", f64::MIN),
        FieldDecl::new("halign", variants(&["left", "center", "right"]))
            .with_default(Value::Enum(0)),
        FieldDecl::new("valign", variants(&["baseline", "bottom", "middle", "top"]))
            .with_default(Value::Enum(0)),
        FieldDecl::new("style", style_reference(TEXT_STYLE, true)).optional(),
    ]);
    FieldDecl::new("attribute_formats", ValueType::List(Box::new(record)))
        .with_bound(Bound::Length {
            max: MAX_ATTRIBUTES,
        })
        .with_default(Value::List(Vec::new()))
        .since_minor(1)
}

fn code_at(fields: &[Option<Value>], index: usize) -> u32 {
    match fields.get(index) {
        Some(Some(Value::Enum(code))) => *code,
        _ => 0,
    }
}

/// The attribute definitions in the fields `attributes` and `attribute_formats` of a block.
#[must_use]
pub fn from_values(attributes: Option<&Value>, formats: Option<&Value>) -> Vec<Attribute> {
    let records = |value: Option<&Value>| match value {
        Some(Value::List(list)) => list
            .iter()
            .filter_map(|item| match item {
                Value::Record(fields) => Some(fields.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    let formats: BTreeMap<String, AttributeFormat> = records(formats)
        .into_iter()
        .filter_map(|f| {
            let format = AttributeFormat {
                height: f64_at(&f, 1).unwrap_or(0.0),
                rotation: f64_at(&f, 2).unwrap_or(0.0),
                width_factor: f64_at(&f, 3),
                oblique: f64_at(&f, 4),
                halign: code_at(&f, 5),
                valign: code_at(&f, 6),
                style: reference_at(&f, 7),
            };
            Some((text_at(&f, 0)?.to_owned(), format))
        })
        .collect();
    let text = |f: &[Option<Value>], i| text_at(f, i).unwrap_or_default().to_owned();
    let flag = |f: &[Option<Value>], i| matches!(f.get(i), Some(Some(Value::Bool(true))));
    records(attributes)
        .into_iter()
        .filter_map(|f| {
            let tag = text_at(&f, 0)?.to_owned();
            Some(Attribute {
                prompt: text(&f, 1),
                default: text(&f, 2),
                constant: flag(&f, 3),
                invisible: flag(&f, 4),
                preset: flag(&f, 5),
                multiline: flag(&f, 6),
                position: match f.get(7) {
                    Some(Some(Value::Point2(p))) => *p,
                    _ => Point2::origin(),
                },
                format: formats.get(&tag).copied().unwrap_or_default(),
                tag,
            })
        })
        .collect()
}

/// The attribute definitions of a block with the field values `block`.
#[must_use]
pub fn of_block(block: &[Option<Value>]) -> Vec<Attribute> {
    let at = |index| block.get(index).and_then(Option::as_ref);
    from_values(
        at(table::BLOCK_ATTRIBUTES),
        at(table::BLOCK_ATTRIBUTE_FORMATS),
    )
}

/// The values of the fields `attributes` and `attribute_formats` of a block.
#[must_use]
pub fn to_values(attributes: &[Attribute]) -> (Value, Value) {
    let text = |s: &String| (!s.is_empty()).then(|| Value::String(s.clone()));
    let data = attributes.iter().map(|a| {
        Value::Record(vec![
            Some(Value::String(a.tag.clone())),
            text(&a.prompt),
            text(&a.default),
            Some(Value::Bool(a.constant)),
            Some(Value::Bool(a.invisible)),
            Some(Value::Bool(a.preset)),
            Some(Value::Bool(a.multiline)),
            Some(Value::Point2(a.position)),
        ])
    });
    let formats = attributes.iter().map(|a| {
        Value::Record(vec![
            Some(Value::String(a.tag.clone())),
            Some(Value::F64(a.format.height)),
            Some(Value::F64(a.format.rotation)),
            a.format.width_factor.map(Value::F64),
            a.format.oblique.map(Value::F64),
            Some(Value::Enum(a.format.halign)),
            Some(Value::Enum(a.format.valign)),
            a.format.style.map(Value::Reference),
        ])
    });
    (Value::List(data.collect()), Value::List(formats.collect()))
}

impl Attribute {
    /// The value that a reference with the `values` by tag shows; `None` without one.
    #[must_use]
    pub fn value<'a>(&'a self, values: Option<&'a Value>) -> Option<&'a str> {
        if self.constant {
            return Some(&self.default);
        }
        match values {
            Some(Value::Map(map)) => match map.get(&self.tag) {
                Some(Value::String(value)) => Some(value),
                _ => None,
            },
            _ => None,
        }
    }

    /// The text of this attribute as a separate text shows it in a reference placed with `scale` and
    /// `rotation`: the format in the coordinates of the reference's container, and whether the text
    /// runs backwards and upside down.
    #[must_use]
    pub fn placed(&self, scale: [f64; 2], rotation: f64) -> (AttributeFormat, [bool; 2]) {
        let [x, y] = scale.map(f64::abs);
        let (sin, cos) = self.format.rotation.sin_cos();
        let along = Vector2::new(x * cos, y * sin);
        let up = Vector2::new(x * sin, y * cos).norm();
        let mirrored = (scale[0] < 0.0) != (scale[1] < 0.0);
        let turn = along.y.atan2(along.x);
        let stretch = if up > 0.0 { along.norm() / up } else { 1.0 };
        let same = (stretch - 1.0).abs() <= f64::EPSILON * 4.0;
        let format = AttributeFormat {
            height: self.format.height * up,
            rotation: rotation + if mirrored { -turn } else { turn },
            width_factor: if same {
                self.format.width_factor
            } else {
                Some(self.format.width_factor.unwrap_or(1.0) * stretch)
            },
            ..self.format
        };
        (format, [scale[0] < 0.0, scale[1] < 0.0])
    }
}

/// The primitives of the attribute values that a reference of `block` with the `values` by tag
/// shows, in coordinates of the block, with the appearance left open to the reference.
pub(crate) fn primitives(
    reader: &dyn Reader,
    block: ObjectId,
    values: Option<&Value>,
    open: &Primitive,
    options: &DisplayOptions,
) -> Result<Vec<Primitive>> {
    let attributes = reader.field(block, "attributes")?;
    if !matches!(&attributes, Some(Value::List(list)) if !list.is_empty()) {
        return Ok(Vec::new());
    }
    let formats = reader.field(block, "attribute_formats")?;
    let mut out = Vec::new();
    for attribute in from_values(attributes.as_ref(), formats.as_ref()) {
        let Some(value) = attribute.value(values).filter(|v| !v.is_empty()) else {
            continue;
        };
        if attribute.invisible {
            continue;
        }
        let format = &attribute.format;
        let mut style = text_style_of(reader, format.style)?;
        style.width_factor = format.width_factor.unwrap_or(style.width_factor);
        style.oblique = format.oblique.unwrap_or(style.oblique);
        let (mut height, mut mirror) = (format.height, [false; 2]);
        if let Some(id) = format.style {
            if height <= 0.0 {
                height = read_number(reader, id, "height")?.unwrap_or(0.0);
            }
            mirror = [
                read_flag(reader, id, "backwards")?,
                read_flag(reader, id, "upside_down")?,
            ];
        }
        let input = TextInput {
            paragraphs: &paragraphs_from_plain(value, &arc_base::Limits::DEFAULT)?,
            height: if height > 0.0 { height } else { DEFAULT_HEIGHT },
            width: 0.0,
            halign: match format.halign {
                1 => HAlign::Center,
                2 => HAlign::Right,
                _ => HAlign::Left,
            },
            valign: match format.valign {
                1 => VAlign::Bottom,
                2 => VAlign::Middle,
                3 => VAlign::Top,
                _ => VAlign::Baseline,
            },
            columns: Columns::default(),
            style: &style,
        };
        let layout = lay_out(reader, &input, options)?;
        let placement = placed_text(attribute.position, format.rotation, 1.0, mirror);
        out.extend(text_primitives(
            &layout,
            &placement,
            open,
            &options.tolerance,
        )?);
        if out.len() > options.max_primitives {
            return Err(crate::text_layout::too_large(options.max_primitives));
        }
    }
    Ok(out)
}
