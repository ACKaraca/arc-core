//! The import plan: the creation operations that turn a neutral DXF drawing into drafting
//! objects, as plain data, with the loss report of the mapping.
//!
//! [`plan`] is a pure function of a drawing and [`ImportOptions`]. Operations refer to each
//! other by name (a layer, linetype, style or block name; the drawing's names are case
//! insensitive, so each reference carries the spelling of the definition). The applying side
//! creates the objects in the order of [`Plan::ops`] inside one transaction.

use arc_base::math::Point2;
use arc_base::{Limits, ObjectId, Tolerance};
use arc_doc::ColorValue;
use arc_draft::dimension::Kind as DimensionKind;
use arc_draft::image::Placed;
use arc_draft::table::{Cell, Content, Merge, Row, Table};
use arc_draft::text::Paragraph;
use arc_draft::types::{ElementKind, SpaceUnit};
use arc_geom::{Curve2, Nurbs2, Polyline2};
use arc_io_dxf::loss::{Direction, LossReport};
use arc_io_dxf::{Drawing, Group, Handle, PreservedRecord, Value};

use crate::mapper::Mapper;

/// What a plan needs to know about its target.
#[derive(Debug, Clone)]
pub struct ImportOptions {
    /// The unit of the model space the content goes to.
    pub target_unit: SpaceUnit,
    /// The limits profile of the import; counts and text sizes of the plan stay within it.
    pub limits: Limits,
    /// The tolerance for closing hatch boundaries and interpolating fit points.
    pub tolerance: Tolerance,
    /// The label of the source document the bindings of the import refer to (the file the
    /// handles come from). Empty when the import has no label.
    pub source_document: String,
    /// Whether external drawing references become link objects and placed references. The document must
    /// have the link type (`arc_doc::link::register`). When not, they are reported as unmapped.
    pub external_references: bool,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            target_unit: SpaceUnit::Millimeter,
            limits: Limits::DEFAULT,
            tolerance: Tolerance::DEFAULT,
            source_document: String::new(),
            external_references: false,
        }
    }
}

/// A value of an appearance property: taken from the layer, from the block reference, or the
/// entity's own.
#[derive(Debug, Clone, PartialEq)]
pub enum By<T> {
    /// From the layer.
    Layer,
    /// From the block reference that inserts the entity.
    Block,
    /// The entity's own value.
    Object(T),
}

/// The fields every entity has.
#[derive(Debug, Clone, PartialEq)]
pub struct Appearance {
    /// The layer name.
    pub layer: String,
    /// The color.
    pub color: By<ColorValue>,
    /// The linetype name; `None` inside `Object` is continuous.
    pub linetype: By<Option<String>>,
    /// The linetype scale, positive.
    pub linetype_scale: f64,
    /// The lineweight in millimeters; `None` inside `Object` is the default lineweight.
    pub lineweight: By<Option<f64>>,
    /// The transparency, 0 (opaque) to 1.
    pub transparency: By<f64>,
    /// Whether the entity is shown.
    pub visible: bool,
    /// The elevation.
    pub elevation: f64,
    /// The thickness.
    pub thickness: f64,
    /// The extrusion direction.
    pub extrusion: [f64; 3],
}

/// A single-line text.
#[derive(Debug, Clone, PartialEq)]
pub struct TextSpec {
    /// The content, one line.
    pub content: String,
    /// The position.
    pub position: Point2,
    /// The rotation in radians.
    pub rotation: f64,
    /// The text style name.
    pub style: Option<String>,
    /// The height, 0 for the style's.
    pub height: f64,
    /// Horizontal alignment: 0 left, 1 center, 2 right.
    pub halign: u32,
    /// Vertical alignment: 0 baseline, 1 bottom, 2 middle, 3 top.
    pub valign: u32,
}

/// A multi-line text.
#[derive(Debug, Clone, PartialEq)]
pub struct RichTextSpec {
    /// The paragraphs, plain.
    pub paragraphs: Vec<Paragraph>,
    /// The position.
    pub position: Point2,
    /// The rotation in radians.
    pub rotation: f64,
    /// The text style name.
    pub style: Option<String>,
    /// The height, 0 for the style's.
    pub height: f64,
    /// The wrapping width, 0 for none.
    pub width: f64,
    /// The attachment point, 0 (top left) to 8 (bottom right).
    pub attachment: u32,
}

/// A dimension with free definition points.
#[derive(Debug, Clone, PartialEq)]
pub struct DimensionSpec {
    /// The kind.
    pub kind: DimensionKind,
    /// The definition points, as many as the kind needs.
    pub points: Vec<Point2>,
    /// A point of the dimension line.
    pub line_position: Point2,
    /// The rotation of a linear dimension in radians.
    pub rotation: f64,
    /// The text template (`{}` stands for the measurement).
    pub text_override: Option<String>,
    /// The text position when the file fixes it.
    pub text_position: Option<Point2>,
    /// The dimension style name.
    pub style: Option<String>,
}

/// One family of parallel pattern lines in the final frame of the hatch.
#[derive(Debug, Clone, PartialEq)]
pub struct FamilySpec {
    /// The angle in degrees.
    pub angle: f64,
    /// A point of the first line.
    pub origin: Point2,
    /// The displacement of consecutive lines along their direction.
    pub shift: f64,
    /// The distance of consecutive lines.
    pub spacing: f64,
    /// Dashes (positive), gaps (negative) and dots (zero).
    pub dashes: Vec<f64>,
}

/// A hatch.
#[derive(Debug, Clone, PartialEq)]
pub struct HatchSpec {
    /// Whether the fill is solid; otherwise the families draw it.
    pub solid: bool,
    /// The boundary loops.
    pub loops: Vec<Curve2>,
    /// The island mode: 0 alternating, 1 outermost, 2 ignore.
    pub island: u32,
    /// The inline pattern families.
    pub families: Vec<FamilySpec>,
}

/// A block reference.
#[derive(Debug, Clone, PartialEq)]
pub struct InsertSpec {
    /// The block name.
    pub block: String,
    /// The position.
    pub position: Point2,
    /// The scale per axis.
    pub scale: [f64; 3],
    /// The rotation in radians.
    pub rotation: f64,
    /// Attribute values by tag.
    pub attributes: Vec<(String, String)>,
}

/// A raster image.
#[derive(Debug, Clone, PartialEq)]
pub struct ImageSpec {
    /// The file, the place and what is shown.
    pub image: Placed,
    /// The width and height of the file in pixels.
    pub pixels: [u32; 2],
    /// Whether the boundary is drawn.
    pub frame: bool,
}

/// A multi-leader.
#[derive(Debug, Clone, PartialEq)]
pub struct MultiLeaderSpec {
    /// The leader lines, each from its arrow tip.
    pub leaders: Vec<Vec<Point2>>,
    /// The end of the landing, where the content is.
    pub position: Point2,
    /// Whether the content is to the left of the position.
    pub left: bool,
    /// The content: 0 text, 1 block, 3 none.
    pub content: u32,
    /// The text, one paragraph per line.
    pub text: String,
    /// The block name.
    pub block: Option<String>,
    /// The scale of the block.
    pub block_scale: f64,
    /// Which part of the content is on the landing: 0 top, 1 middle, 2 bottom.
    pub attachment: u32,
    /// The leader style name.
    pub style: Option<String>,
}

/// The content of a cell.
#[derive(Debug, Clone, PartialEq)]
pub enum CellValue {
    /// A text.
    Text(String),
    /// A number.
    Number(f64),
    /// A formula.
    Formula(String),
    /// The block of that name, with its scale.
    Block(String, f64),
}

/// A cell of a table.
#[derive(Debug, Clone, PartialEq)]
pub struct CellSpec {
    /// The row, from 0.
    pub row: usize,
    /// The column, from 0.
    pub column: usize,
    /// The content.
    pub content: CellValue,
}

/// A table.
#[derive(Debug, Clone, PartialEq)]
pub struct TableSpec {
    /// The top left corner.
    pub position: Point2,
    /// The rotation in radians.
    pub rotation: f64,
    /// The table style name.
    pub style: Option<String>,
    /// The column widths.
    pub widths: Vec<f64>,
    /// The rows.
    pub rows: Vec<Row>,
    /// The cells with content.
    pub cells: Vec<CellSpec>,
    /// The merged ranges.
    pub merges: Vec<Merge>,
    /// The height at which a new column block starts; 0 for none.
    pub max_height: f64,
    /// The distance between column blocks.
    pub break_gap: f64,
}

impl TableSpec {
    /// The drafting table with the style `style`; `block` finds the block of a name.
    #[must_use]
    pub fn table(
        &self,
        style: Option<ObjectId>,
        block: impl Fn(&str) -> Option<ObjectId>,
    ) -> Table {
        let content = |value: &CellValue| match value {
            CellValue::Text(text) => Content::Text {
                text: text.clone(),
                fields: Vec::new(),
            },
            CellValue::Number(v) => Content::Number(*v),
            CellValue::Formula(f) => Content::Formula(f.clone()),
            CellValue::Block(name, scale) => Content::Block {
                block: block(name),
                scale: *scale,
            },
        };
        Table {
            position: self.position,
            rotation: self.rotation,
            style,
            widths: self.widths.clone(),
            rows: self.rows.clone(),
            cells: self
                .cells
                .iter()
                .map(|c| Cell {
                    row: c.row,
                    column: c.column,
                    content: content(&c.content),
                })
                .collect(),
            merges: self.merges.clone(),
            max_height: self.max_height,
            break_gap: self.break_gap,
        }
    }
}

/// The kind data of an entity.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    /// A point.
    Point(Point2),
    /// A line, ray, construction line, circle, arc, ellipse, elliptical arc or polyline.
    Curve(Curve2),
    /// A spline with the fit points it came from.
    Spline {
        /// The curve.
        curve: Nurbs2,
        /// The fit points, empty when the file has control points only.
        fit: Vec<Point2>,
    },
    /// A single-line text.
    Text(TextSpec),
    /// A multi-line text.
    RichText(RichTextSpec),
    /// A dimension.
    Dimension(DimensionSpec),
    /// A hatch.
    Hatch(HatchSpec),
    /// A wipeout.
    Wipeout(Polyline2),
    /// A raster image.
    Image(ImageSpec),
    /// A block reference.
    Insert(InsertSpec),
    /// A multi-leader.
    MultiLeader(MultiLeaderSpec),
    /// A table.
    Table(Box<TableSpec>),
}

/// An entity to create.
#[derive(Debug, Clone, PartialEq)]
pub struct EntitySpec {
    /// The common fields.
    pub appearance: Appearance,
    /// The kind data.
    pub shape: Shape,
    /// Extended data of the source record: group 1001 and the groups after it, in file order
    /// (empty when none is kept). The apply step stores it with the object it creates.
    pub xdata: Vec<Group>,
    /// The DXF handle of the source record, `None` when the file gave none or the handle
    /// occurs earlier in the file.
    pub source: Option<Handle>,
}

/// A layer to create.
#[derive(Debug, Clone, PartialEq)]
pub struct LayerSpec {
    /// The name.
    pub name: String,
    /// The color.
    pub color: ColorValue,
    /// The linetype name.
    pub linetype: Option<String>,
    /// The lineweight in millimeters.
    pub lineweight: Option<f64>,
    /// The transparency, 0 to 1.
    pub transparency: f64,
    /// Whether the layer is on.
    pub on: bool,
    /// Whether the layer is frozen.
    pub frozen: bool,
    /// Whether the layer is locked.
    pub locked: bool,
    /// Whether the layer plots.
    pub plottable: bool,
    /// Extended data of the source record: group 1001 and the groups after it, in file order
    /// (empty when none is kept). The apply step stores it with the object it creates.
    pub xdata: Vec<Group>,
    /// The DXF handle of the layer's table entry, bound to the object on apply.
    pub source: Option<Handle>,
}

/// An element of a linetype pattern.
#[derive(Debug, Clone, PartialEq)]
pub struct ElementSpec {
    /// The kind.
    pub kind: ElementKind,
    /// The length, not negative.
    pub length: f64,
    /// The text of a text element.
    pub content: Option<String>,
    /// The text style name of a text or shape element.
    pub style: Option<String>,
    /// The scale, positive.
    pub scale: f64,
    /// The rotation in radians.
    pub rotation: f64,
    /// The offset from the pattern line.
    pub offset: Option<[f64; 2]>,
}

/// A linetype to create.
#[derive(Debug, Clone, PartialEq)]
pub struct LinetypeSpec {
    /// The name.
    pub name: String,
    /// The description.
    pub description: String,
    /// The elements.
    pub elements: Vec<ElementSpec>,
    /// Extended data of the source record: group 1001 and the groups after it, in file order
    /// (empty when none is kept). The apply step stores it with the object it creates.
    pub xdata: Vec<Group>,
    /// The DXF handle of the linetype's table entry.
    pub source: Option<Handle>,
}

/// A text style to create.
#[derive(Debug, Clone, PartialEq)]
pub struct TextStyleSpec {
    /// The name.
    pub name: String,
    /// The font name.
    pub font: Option<String>,
    /// The fixed height, 0 when not fixed.
    pub height: f64,
    /// The width factor, positive.
    pub width_factor: f64,
    /// The oblique angle in radians.
    pub oblique: f64,
    /// Whether the text is mirrored left to right.
    pub backwards: bool,
    /// Whether the text is upside down.
    pub upside_down: bool,
    /// Whether the text runs vertically.
    pub vertical: bool,
    /// Extended data of the source record: group 1001 and the groups after it, in file order
    /// (empty when none is kept). The apply step stores it with the object it creates.
    pub xdata: Vec<Group>,
    /// The DXF handle of the style's table entry.
    pub source: Option<Handle>,
}

/// A definition of the file that the import does not create, but that binds to an existing object
/// of the same name: the standard linetypes `ByBlock`, `ByLayer` and `Continuous`.
#[derive(Debug, Clone, PartialEq)]
pub struct NamedSource {
    /// The name as the file spells it.
    pub name: String,
    /// The DXF handle of the file's table entry.
    pub source: Option<Handle>,
}

/// A dimension style to create: its name and the values of the fields the file's dimension
/// variables map to, by field name.
#[derive(Debug, Clone, PartialEq)]
pub struct DimStyleSpec {
    /// The name.
    pub name: String,
    /// `(field, value)` pairs; reals and integers.
    pub values: Vec<(&'static str, f64)>,
    /// Extended data of the source record: group 1001 and the groups after it, in file order
    /// (empty when none is kept). The apply step stores it with the object it creates.
    pub xdata: Vec<Group>,
    /// The DXF handle of the style's table entry.
    pub source: Option<Handle>,
}

/// A leader style to create.
#[derive(Debug, Clone, PartialEq)]
pub struct LeaderStyleSpec {
    /// The name.
    pub name: String,
    /// The description.
    pub description: String,
    /// The text style name.
    pub text_style: Option<String>,
    /// The text height.
    pub text_height: f64,
    /// The enum code of the arrowhead.
    pub arrow: u32,
    /// The arrow size.
    pub arrow_size: f64,
    /// Whether there is a landing.
    pub landing: bool,
    /// The length of the landing.
    pub landing_length: f64,
    /// The distance of the content from the landing.
    pub gap: f64,
    /// The content of a new multi-leader: 0 text, 1 block, 2 tolerance, 3 none.
    pub content: u32,
    /// Extended data of the source record, as in [`LayerSpec::xdata`].
    pub xdata: Vec<Group>,
    /// The DXF handle of the style's object.
    pub source: Option<Handle>,
}

impl Default for LeaderStyleSpec {
    fn default() -> Self {
        Self {
            name: String::new(),
            description: String::new(),
            text_style: None,
            text_height: 2.5,
            arrow: 0,
            arrow_size: 2.5,
            landing: true,
            landing_length: 2.5,
            gap: 0.625,
            content: 0,
            xdata: Vec::new(),
            source: None,
        }
    }
}

/// The format of the rows of one type.
#[derive(Debug, Clone, PartialEq)]
pub struct RowFormat {
    /// The text style name.
    pub text_style: Option<String>,
    /// The text height.
    pub text_height: f64,
    /// The alignment: 0 left, 1 center, 2 right.
    pub alignment: u32,
    /// Whether the cells have borders.
    pub borders: bool,
    /// The format of the numbers.
    pub format: String,
}

impl Default for RowFormat {
    fn default() -> Self {
        Self {
            text_style: None,
            text_height: arc_draft::text::DEFAULT_HEIGHT,
            alignment: 0,
            borders: true,
            format: String::new(),
        }
    }
}

/// A table style to create.
#[derive(Debug, Clone, PartialEq)]
pub struct TableStyleSpec {
    /// The name.
    pub name: String,
    /// The description.
    pub description: String,
    /// The distance of the content from the edges of a cell.
    pub margin: f64,
    /// The formats of the title, header and data rows.
    pub rows: [RowFormat; 3],
    /// Extended data of the source record, as in [`LayerSpec::xdata`].
    pub xdata: Vec<Group>,
    /// The DXF handle of the style's object.
    pub source: Option<Handle>,
}

/// An attribute definition of a block.
#[derive(Debug, Clone, PartialEq)]
pub struct AttributeSpec {
    /// The tag.
    pub tag: String,
    /// The prompt.
    pub prompt: Option<String>,
    /// The default value.
    pub default: Option<String>,
    /// Whether the value is constant.
    pub constant: bool,
    /// Whether the attribute is invisible.
    pub invisible: bool,
    /// Whether the attribute is preset.
    pub preset: bool,
    /// The justification point in the block.
    pub position: Point2,
    /// The text height; 0 takes that of the style.
    pub height: f64,
    /// The rotation in radians.
    pub rotation: f64,
    /// The horizontal scale of the glyphs.
    pub width_factor: f64,
    /// The slant in radians.
    pub oblique: f64,
    /// The horizontal and vertical justification codes of [`arc_draft::attribute::AttributeFormat`].
    pub align: (u32, u32),
    /// The name of the text style.
    pub style: Option<String>,
}

/// The drawing an external reference names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalSpec {
    /// The path as the file has it.
    pub path: String,
    /// Whether it is an overlay, which a drawing that references this one does not show.
    pub overlay: bool,
}

/// A block definition to create.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockSpec {
    /// The name.
    pub name: String,
    /// The base point.
    pub base: Point2,
    /// The unit of the block's coordinates.
    pub unit: SpaceUnit,
    /// The attribute definitions.
    pub attributes: Vec<AttributeSpec>,
    /// The drawing, when the block is an external reference: the apply step creates a link object in place
    /// of a block, and placed references in place of block references.
    pub external: Option<ExternalSpec>,
    /// Extended data of the source record: group 1001 and the groups after it, in file order
    /// (empty when none is kept). The apply step stores it with the object it creates.
    pub xdata: Vec<Group>,
    /// The DXF handle of the block's block record, the record the block's entities are owned by.
    pub source: Option<Handle>,
}

/// A layout to create: a layout space and its settings. Lengths are in `unit`.
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutSpec {
    /// The name.
    pub name: String,
    /// The unit of the sheet.
    pub unit: SpaceUnit,
    /// The name of the paper size.
    pub paper_name: Option<String>,
    /// The width and height of the paper as named.
    pub paper: [f64; 2],
    /// Whether the sheet lies across the paper.
    pub landscape: bool,
    /// The left, bottom, right and top margins of the sheet.
    pub margins: [f64; 4],
    /// The plot origin.
    pub origin: Point2,
    /// The plotted length per sheet length.
    pub plot_scale: f64,
    /// The name of the plot style table.
    pub style_table: Option<String>,
    /// The enum code of the plotted area: 0 layout, 1 extents, 2 window.
    pub area: u32,
    /// The corners of the plotted window.
    pub window: Option<(Point2, Point2)>,
    /// Extended data of the block record of the paper space, kept with the space.
    pub space_xdata: Vec<Group>,
    /// Extended data of the LAYOUT object, kept with the settings.
    pub xdata: Vec<Group>,
    /// The DXF handle of the block record of the paper space.
    pub space_source: Option<Handle>,
    /// The DXF handle of the LAYOUT object.
    pub source: Option<Handle>,
}

/// A sheet viewport to create in a layout; it shows the target model space.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewportSpec {
    /// The center on the sheet.
    pub center: Point2,
    /// The width on the sheet.
    pub width: f64,
    /// The height on the sheet.
    pub height: f64,
    /// The model point shown at the center.
    pub view_center: Point2,
    /// The paper length per model length in one unit.
    pub scale: f64,
    /// The turn of the model on the sheet in radians.
    pub rotation: f64,
    /// The closed boundary on the sheet when it is not the rectangle.
    pub clip: Option<Polyline2>,
    /// Whether the view is locked.
    pub locked: bool,
    /// The names of the layers frozen in the viewport.
    pub frozen: Vec<String>,
    /// Extended data of the entity.
    pub xdata: Vec<Group>,
    /// The DXF handle of the entity.
    pub source: Option<Handle>,
}

/// Where an entity goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Container {
    /// The target model space.
    Space,
    /// The block definition of that name.
    Block(String),
    /// The layout of that index among the layouts of the plan.
    Layout(usize),
}

/// One creation operation.
#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    /// A linetype.
    Linetype(LinetypeSpec),
    /// A layer.
    Layer(LayerSpec),
    /// A text style.
    TextStyle(TextStyleSpec),
    /// A dimension style.
    DimStyle(DimStyleSpec),
    /// A leader style.
    LeaderStyle(LeaderStyleSpec),
    /// A table style.
    TableStyle(TableStyleSpec),
    /// A block definition, without its entities.
    Block(BlockSpec),
    /// A layout, without its entities and viewports.
    Layout(Box<LayoutSpec>),
    /// A viewport of a layout.
    Viewport {
        /// The layout.
        container: Container,
        /// The viewport.
        spec: Box<ViewportSpec>,
    },
    /// An entity of a space or block.
    Entity {
        /// The container.
        container: Container,
        /// The entity.
        spec: Box<EntitySpec>,
    },
}

/// The most records of unmapped entities and objects one import keeps as foreign data rows;
/// further records are counted in the loss report (`draft.dxf.foreign_overflow`).
pub const MAX_FOREIGN_RECORDS: usize = 10_000;

/// The `source_format` of the foreign data rows of this crate.
pub const FOREIGN_FORMAT: &str = "dxf";

/// The `record_kind` of a preserved entity row; the row's object is the space or block that
/// holds the entity.
pub const FOREIGN_ENTITY: &str = "entity";

/// The `record_kind` of a preserved record of the OBJECTS section; the row's object is the
/// target space.
pub const FOREIGN_OBJECT: &str = "object";

/// The `record_kind` of a header variable the import does not consume. The row's record is the
/// variable (its name as the kind, its groups as the groups); the row's object is the target
/// space, and the export writes the rows back in their stored order.
pub const FOREIGN_HEADER: &str = "header";

/// The `record_kind` of a CLASS record of the CLASSES section. The row's object is the target
/// space; the record is the class with its groups in file order.
pub const FOREIGN_CLASS: &str = "class";

/// The `record_kind` of an APPID table entry (a registered application). The row's object is the
/// target space; the export writes the entry with its groups and adds the applications that
/// written extended data names.
pub const FOREIGN_APPID: &str = "appid";

/// The `record_kind` of a DICTIONARY object of the OBJECTS section, with its entries. The row's
/// object is the target space; the export writes the entries that name written objects.
pub const FOREIGN_DICTIONARY: &str = "dictionary";

/// The `record_kind` of the extended data of a created object. The row's object is that object,
/// its `data` a record of kind `XDATA` whose groups are the extended data as in the file.
pub const FOREIGN_XDATA: &str = "xdata";

/// The `record_kind` of the plot settings of a layout, as in the file without its handles, with
/// the tab order of the layout (group 71) first. The row's object is the layout space; the export writes the settings of the layout over them.
pub const FOREIGN_LAYOUT: &str = "layout";

/// The most header variables one import keeps as rows; further variables, and those beyond the
/// string bound of the limits, are counted in the loss report (`draft.dxf.foreign_overflow`).
pub const MAX_HEADER_VARIABLES: usize = 1_024;

/// A record of the file that has no drafting counterpart, kept as one foreign data row.
#[derive(Debug, Clone, PartialEq)]
pub struct ForeignSpec {
    /// The row's `record_kind`: [`FOREIGN_ENTITY`] or [`FOREIGN_OBJECT`].
    pub record_kind: &'static str,
    /// The space or block the row is attached to.
    pub container: Container,
    /// The DXF handle of the record, the row's `source_id` in hexadecimal.
    pub source: Option<Handle>,
    /// The record, encoded by [`encode_record`].
    pub data: Vec<u8>,
}

/// The result of planning an import.
#[derive(Debug, Clone)]
pub struct Plan {
    /// The operations in creation order: linetypes, layers, text styles, dimension styles,
    /// block definitions, layouts, then viewports and entities (blocks first, then the model space
    /// and the layouts, each in file order).
    pub ops: Vec<Op>,
    /// The rows kept as foreign data: the header variables first ([`FOREIGN_HEADER`], at most
    /// [`MAX_HEADER_VARIABLES`]), then the records of the entities and objects in file order (at
    /// most [`MAX_FOREIGN_RECORDS`]).
    pub foreign: Vec<ForeignSpec>,
    /// The format version name of the file, the rows' `source_version`.
    pub version: String,
    /// The `$INSUNITS` code of the file.
    pub source_unit: i64,
    /// The factor applied to model space lengths.
    pub factor: f64,
    /// The loss report of the mapping, including the report of the reader when given to
    /// [`plan_with_report`].
    pub report: LossReport,
    /// The source document label of [`ImportOptions::source_document`].
    pub source_document: String,
    /// The standard linetypes of the file, bound by [`crate::apply`] to existing objects of the
    /// same name (they are not created).
    pub standard_linetypes: Vec<NamedSource>,
}

/// Plans the import of `drawing`.
#[must_use]
pub fn plan(drawing: &Drawing, options: &ImportOptions) -> Plan {
    let mut mapper = Mapper::new(drawing, options);
    mapper.run();
    mapper.finish(None)
}

/// Plans the import of `drawing` and merges `reader` (the report of reading it) into the
/// plan's report.
#[must_use]
pub fn plan_with_report(drawing: &Drawing, options: &ImportOptions, reader: &LossReport) -> Plan {
    let mut mapper = Mapper::new(drawing, options);
    mapper.run();
    mapper.finish(Some(reader))
}

pub(crate) const DIRECTION: Direction = Direction::Import;

const RECORD_VERSION: u8 = 1;

/// The bytes of a preserved record, the `data` of a foreign data row: a version byte, the
/// record type and the groups, each as its code (two bytes), a tag and its value, all lengths
/// and integers little-endian. [`decode_record`] reads it back exactly.
#[must_use]
pub fn encode_record(record: &PreservedRecord) -> Vec<u8> {
    let mut out = vec![RECORD_VERSION];
    put_text(&mut out, &record.kind);
    put_len(&mut out, record.groups.len());
    for group in &record.groups {
        out.extend_from_slice(&group.code.to_le_bytes());
        match &group.value {
            Value::Text(text) => {
                out.push(0);
                put_text(&mut out, text);
            }
            Value::Double(v) => {
                out.push(1);
                out.extend_from_slice(&v.to_le_bytes());
            }
            Value::Int(v) => {
                out.push(2);
                out.extend_from_slice(&v.to_le_bytes());
            }
            Value::Bool(v) => out.extend_from_slice(&[3, u8::from(*v)]),
            Value::Bytes(bytes) => {
                out.push(4);
                put_len(&mut out, bytes.len());
                out.extend_from_slice(bytes);
            }
        }
    }
    out
}

fn put_len(out: &mut Vec<u8>, n: usize) {
    out.extend_from_slice(&u32::try_from(n).unwrap_or(u32::MAX).to_le_bytes());
}

fn put_text(out: &mut Vec<u8>, text: &str) {
    put_len(out, text.len());
    out.extend_from_slice(text.as_bytes());
}

/// Reads the bytes [`encode_record`] wrote; `None` for anything else (a hostile or damaged
/// row), never a panic and never more memory than the input is long.
#[must_use]
pub fn decode_record(bytes: &[u8]) -> Option<PreservedRecord> {
    let mut input = Input { bytes, at: 0 };
    if input.take(1)? != [RECORD_VERSION] {
        return None;
    }
    let kind = input.text()?;
    let n = input.len()?;
    let mut groups = Vec::new();
    for _ in 0..n {
        let code = i16::from_le_bytes(input.array()?);
        let value = match input.take(1)?.first()? {
            0 => Value::Text(input.text()?),
            1 => Value::Double(f64::from_le_bytes(input.array()?)),
            2 => Value::Int(i64::from_le_bytes(input.array()?)),
            3 => match input.take(1)?.first()? {
                0 => Value::Bool(false),
                1 => Value::Bool(true),
                _ => return None,
            },
            4 => {
                let n = input.len()?;
                Value::Bytes(input.take(n)?.to_vec())
            }
            _ => return None,
        };
        groups.push(Group { code, value });
    }
    (input.at == bytes.len()).then_some(PreservedRecord { kind, groups })
}

struct Input<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Input<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let taken = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(taken)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    /// A count or length, at most the bytes that remain (every element takes one byte or more).
    fn len(&mut self) -> Option<usize> {
        let n = usize::try_from(u32::from_le_bytes(self.array()?)).ok()?;
        (n <= self.bytes.len().saturating_sub(self.at)).then_some(n)
    }

    fn text(&mut self) -> Option<String> {
        let n = self.len()?;
        String::from_utf8(self.take(n)?.to_vec()).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_round_trip_and_damage_is_refused() {
        let record = PreservedRecord {
            kind: "HELIX".to_owned(),
            groups: vec![
                Group::text(5, "2A"),
                Group::double(10, -0.0),
                Group::int(70, i64::MIN),
                Group {
                    code: 290,
                    value: Value::Bool(true),
                },
                Group {
                    code: 310,
                    value: Value::Bytes(vec![0, 255]),
                },
            ],
        };
        let bytes = encode_record(&record);
        let back = decode_record(&bytes).expect("decodes");
        assert_eq!(back.kind, record.kind);
        assert_eq!(back.groups.len(), 5);
        assert_eq!(encode_record(&back), bytes);
        for cut in 0..bytes.len() {
            assert!(decode_record(&bytes[..cut]).is_none(), "{cut}");
        }
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(decode_record(&longer).is_none());
        // A huge declared count is refused before anything is allocated.
        assert!(decode_record(&[1, 0, 0, 0, 0, 255, 255, 255, 255]).is_none());
    }
}
