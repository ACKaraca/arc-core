# arc-io family

One crate per interchange format family, each exposing a neutral model of its format: `arc-io-dxf`,
`arc-io-dwg`, `arc-io-ifc`, `arc-io-step`, `arc-io-mesh`, `arc-io-usd`, `arc-io-pointcloud`,
`arc-io-geo`, `arc-io-pdf`, `arc-io-bcf`, `arc-io-exchange` (the Arc exchange package used by
connectors), `arc-io-3dm`, `arc-io-fbx`, `arc-io-dgn` and `arc-io-bridge` (licensed bridges). The
architecture, library choices and limits are specified in
[interchange.md](../architecture/interchange.md).

## Owns

- Readers and writers for each format, with limits profiles, cancellation and progress.
- The neutral model of each format, including source identifiers and preserved records.
- Loss-report items for format-level losses (unsupported versions, unknown records, approximations).
- The loss-report schema, the loss report types and their aggregator (`arc-io-common`, module `loss`),
  and the shared bounded readers for ZIP and XML used by the family.
- Fuzz targets, hostile-input tests and corpus runners for each format.
- Shared core mappings: drafting plot streams to PDF and SVG (`arc-io-pdf`).
- The Arc exchange package: container, schemas, validator, neutral model and fixtures
  (`arc-io-exchange`).
- The licensed-bridge host: descriptors, the `bridge.convert` worker job and output reading
  (`arc-io-bridge`).

## Stays in products

All mapping between neutral models (including the exchange package) and product domain models, the
element mapping tables that turn host categories into product object types, the fidelity level per format and
direction, product-specific export options and presets, and product-level loss items (what the
product could not map).

## Key concepts and types

| Concept | Description |
|---|---|
| Neutral model | Per crate: the format's own entities and structure as typed Rust values |
| `SourceId` | The format's identifier of an entity (DXF handle, IFC GlobalId, STEP entity name, USD path) |
| `PreservedRecord` | Format, version, source identifier, kind, data writable by the same crate |
| `ReadOptions`, `WriteOptions` | Limits profile, cancellation, progress, format options |
| `LossItem` | Outcome, severity, source identifier, record kind, reason code, message |
| `LossReport` | Header, summary counts and items, serializable to the published schema |

The loss report types and the aggregator are defined once, in the `loss` module of `arc-io-common`.
The format crates re-export them under their own paths (`arc_io_dxf::loss`, `arc_io_mesh::loss`,
`arc_io_ifc::loss`, `arc_io_pdf::loss`) and keep their reason codes and catalogs there. The aggregator
keeps one item per reason and record kind, with exact counts. Every format crate caps the
distinct items (`MAX_LOSS_ITEMS`, 1,024) plus one overflow item per reason, and folds the rest into
that overflow item. The overflow item keeps the arguments of the first folded occurrence, a record
kind is cut to 256 bytes, and a report that folded any occurrence is marked `truncated`; its counts
stay exact. The limit is the
same for every reader, so a file cannot grow a report without bound.

## Dependencies

| Crate | Arc | Third-party |
|---|---|---|
| `arc-io-dxf` | `arc-base`, `arc-io-common` (loss report types) | none |
| `arc-io-dwg` | `arc-base`, `arc-io-dxf` (neutral drawing model and reading options), `arc-io-common` (loss log) | `acadrust` (MPL-2.0, wrapped behind the byte-level reader; see below) |
| `arc-io-ifc` | `arc-base`, `arc-mesh`, `arc-io-common` (loss report types) | the STEP physical file reader and the typed views are implemented in the crate from ISO 10303-21 and the published IFC schemas, so no third-party parser is used; the ZIP archive reader is `arc-io-common` |
| `arc-io-step` | `arc-base`, `arc-brep`, `arc-command` (worker jobs) | none beyond the kernel tier |
| `arc-io-mesh` | `arc-base`, `arc-mesh`, `arc-io-common` (loss report types) | OBJ with MTL, STL and PLY are implemented in the crate; `gltf`, `threemf`, `image` and `exr` are for the formats that follow |
| `arc-io-usd` | `arc-base`, `arc-geom`, `arc-mesh` | `openusd` |
| `arc-io-pointcloud` | `arc-base`, `arc-geom`, `arc-doc` (asset storage of octrees) | `las`, `laz`, `e57` |
| `arc-io-geo` | `arc-base`, `arc-geom` | `proj`, `geo`, `geozero`, `shapefile`, `flatgeobuf`, `rusqlite`, `quick-xml` |
| `arc-io-pdf` | `arc-base`, `arc-geom`, `arc-draft`, `arc-command` (worker jobs), `arc-io-common` (loss report types), `arc-pdfium` (in `arc-worker` only) | `krilla`, `lopdf` |
| `arc-io-bcf` | `arc-base` | `quick-xml`, `zip`, `image` |
| `arc-io-exchange` | `arc-base`, `arc-geom`, `arc-mesh` | `zip`, `serde_json`, `jsonschema`, `blake3` |
| `arc-io-3dm` | `arc-base`, `arc-geom`, `arc-mesh`, `arc-command` (worker jobs), `arc-opennurbs` (in `arc-worker` only) | none beyond openNURBS |
| `arc-io-fbx` | `arc-base`, `arc-geom`, `arc-mesh` | `fbxcel`, `fbxcel-dom` |
| `arc-io-dgn` | `arc-base`, `arc-geom` | none |
| `arc-io-bridge` | `arc-base`, `arc-command` (worker jobs) | none |
| `arc-io-common` | `arc-base` | `miniz_oxide` (inflate), `quick-xml` (XML parsing), `serde` (loss report types) |

## Test strategy

Per crate: unit tests for every record kind; round-trip tests (read, write, re-read, compare neutral
models); a hostile-input test over malformed files asserting errors and no panics; a fuzz target per
reader; oracle comparison in the corpus job; determinism tests for writers (identical bytes for
identical input); limit tests that construct inputs exceeding each limit. Exchange package: fixtures for every released
schema version, one failing fixture per validation level and error code, a round trip through a
reference connector written in a second language, and a differential test of the Rust validator
against the independent validator. Bridge host: a test adapter that crashes, hangs, exceeds its
memory limit and emits an invalid package, each asserting that the document is untouched.

## Capabilities

### Shared

| ID | Capability | Behavior | Tier | Phase |
|---|---|---|---|---|
| CORE-IO-001 | Neutral models | Every reader produces a typed neutral model of its format with source identifiers on every entity and no product types. | T1 | 1 |
| CORE-IO-002 | Limits enforcement | Every reader enforces the `input_bytes`, `string_bytes`, `array_length` and `record_count` limits of the caller's profile and stops with `io.limit_exceeded` naming the limit before allocating beyond it. `nesting_depth` is enforced by every reader except DWG and PDF. `memory_bytes` and `wall_clock_seconds` are consulted by the IFC reader only. | T1 | 1 |
| CORE-IO-003 | Preserved records | Readers emit unmodeled records as preserved records; writers of the same format re-emit them with remapped references. | T1 | 1 |
| CORE-IO-004 | Loss reports | Every import and export returns a loss report conforming to the published schema, also when nothing was lost. | T1 | 1 |
| CORE-IO-005 | Deterministic writers | Writers produce identical bytes for identical neutral models and options. | T1 | 1 |
| CORE-IO-006 | Progress and cancellation | Readers and writers report progress and stop promptly on cancellation, returning `cancelled`. | T1 | 1 |
| CORE-IO-007 | Bounded ZIP and XML readers | Shared readers enforce entry counts, decompressed sizes, ratios, path safety and element depth for every ZIP- and XML-based format. | T1 | 1 |

### DXF and DWG

| ID | Capability | Behavior | Tier | Phase |
|---|---|---|---|---|
| CORE-IO-008 | DXF reading | Reads ASCII and binary DXF from R12 to 2018 into sections, tables, blocks, entities, objects and extended data; unknown groups are preserved. | T1 | 1 |
| CORE-IO-009 | DXF writing | Writes DXF versions 2000 to 2018, re-emitting preserved groups; files written re-read into an equal neutral model. | T1 | 1 |
| CORE-IO-010 | DXF encodings | Decodes legacy code-page text and Unicode escapes into UTF-8 and encodes back according to the target version. | T1 | 1 |
| CORE-IO-011 | DWG reading | Reads DWG R13 to R2018 through the byte-level wrapper into the same neutral drawing model as DXF, reporting unsupported objects as preserved or lost. | T1 | 1 |
| CORE-IO-012 | DWG writing | Writes DWG R2000 to R2018 from the neutral drawing model, validated by re-reading and by the out-of-process oracle. | T1 | 2 |
| CORE-IO-013 | DWG isolation | Runs DWG reading and writing in `arc-worker` when the caller requests isolation, with identical results. | T2 | 2 |

### IFC and BCF

| ID | Capability | Behavior | Tier | Phase |
|---|---|---|---|---|
| CORE-IO-014 | IFC reading | Reads IFC2x3, IFC4 and IFC4.3 files (STEP physical file and IFC-ZIP) into entity instances with GlobalIds, property sets, quantities, relationships and geometry representations. | T1 | 1 |
| CORE-IO-015 | IFC geometry | Evaluates IFC geometry representations (extrusions, swept solids, boolean results, tessellations, mapped items, B-rep faces) into meshes and curves with per-representation identifiers. | T1 | 1 |
| CORE-IO-016 | IFC writing | Writes IFC4 and IFC4.3 files from the neutral model; output passes schema validation by the out-of-process oracle. | T1 | 2 |
| CORE-IO-017 | IFC streaming | Reads large IFC files in a streaming pass with bounded memory for entity indexing and on-demand geometry evaluation. | T2 | 2 |
| CORE-IO-018 | IDS reading | Reads IDS files into neutral requirement specifications (applicability and requirement facets) for products to check. | T2 | 2 |
| CORE-IO-019 | BCF exchange | Reads and writes BCF 2.1 and 3.0 archives with topics, comments, viewpoints (camera, components, clipping planes) and snapshots. | T1 | 2 |

### STEP

| ID | Capability | Behavior | Tier | Phase |
|---|---|---|---|---|
| CORE-IO-020 | STEP product structure | Reads assembly structure, product names, colors, layers and units from STEP through the B-rep tier in `arc-worker`. | T1 | 1 |
| CORE-IO-021 | STEP writing | Writes product structure and shapes to STEP AP214 or AP242 with names and colors. | T1 | 3 |
| CORE-IO-022 | IGES exchange | Reads and writes IGES surfaces and solids through the same isolation path. | T2 | 3 |

### Meshes and USD

| ID | Capability | Behavior | Tier | Phase |
|---|---|---|---|---|
| CORE-IO-023 | glTF reading | Reads glTF 2.0 and GLB with scene hierarchy, meshes, PBR materials, textures, cameras, lights and the supported extensions; unsupported extensions are preserved. | T1 | 1 |
| CORE-IO-024 | glTF writing | Writes glTF and GLB with instancing, quantized attributes on request and embedded or external textures; output passes the validator out of process. | T1 | 1 |
| CORE-IO-025 | OBJ, STL and PLY | Reads and writes OBJ with MTL, ASCII and binary STL, and ASCII and binary PLY with vertex attributes. | T1 | 1 |
| CORE-IO-026 | 3MF | Reads and writes 3MF packages with meshes, materials, colors and build items. | T2 | 2 |
| CORE-IO-027 | USD reading | Reads USDA, USDC and USDZ with composition into a neutral stage model with prims, attributes, relationships and metadata. | T1 | 4 |
| CORE-IO-028 | USD writing | Writes USDA, USDC and USDZ stages from the neutral model; output passes the OpenUSD checker out of process. | T1 | 4 |

### Point clouds and geospatial

| ID | Capability | Behavior | Tier | Phase |
|---|---|---|---|---|
| CORE-IO-029 | LAS and LAZ | Reads and writes LAS 1.2 to 1.4 and LAZ with point formats, classifications, intensity, color and coordinate reference. | T1 | 3 |
| CORE-IO-030 | E57 | Reads and writes E57 with multiple scans, poses, color and intensity; embedded images are preserved. | T1 | 3 |
| CORE-IO-031 | Point-cloud octree cache | Builds a level-of-detail octree from point clouds of billions of points out of core, stored as document assets for streaming display. | T1 | 3 |
| CORE-IO-032 | Coordinate operations | Transforms coordinates between reference systems using the PROJ database, including vertical datums and grid shifts when grids are available, reporting accuracy. | T1 | 2 |
| CORE-IO-033 | GIS vector data | Reads Shapefile, GeoPackage, FlatGeobuf and GeoJSON features with attributes and reference system; writes GeoPackage and GeoJSON. | T1 | 3 |
| CORE-IO-034 | Elevation and imagery rasters | Reads GeoTIFF elevation grids and imagery with georeferencing for terrain and underlays. | T2 | 3 |
| CORE-IO-035 | LandXML | Reads and writes LandXML 1.2 surfaces, alignments, profiles, cross sections, parcels and pipe networks. | T1 | 3 |
| CORE-IO-036 | CityJSON | Reads and writes CityJSON city objects with semantics and levels of detail. | T3 | 3 |

### PDF and SVG

| ID | Capability | Behavior | Tier | Phase |
|---|---|---|---|---|
| CORE-IO-037 | PDF output | Writes plot streams to vector PDF with outline text as text over embedded subset TrueType fonts, layers as optional content groups and multiple pages. | T1 | 1 |
| CORE-IO-038 | SVG output | Writes plot streams to SVG with exact arcs, lineweights, linetypes and text. | T1 | 1 |
| CORE-IO-039 | PDF vector import | Reads vector content of PDF pages (paths, fills, text runs) into neutral 2D geometry with page transforms. | T2 | 2 |
| CORE-IO-040 | PDF raster underlays | Rasterizes PDF pages in `arc-worker` at requested resolution and region for underlay display. | T2 | 2 |

### Exchange package

| ID | Capability | Behavior | Tier | Phase |
|---|---|---|---|---|
| CORE-IO-041 | Exchange package reading | Reads an Arc exchange package into a neutral model of manifest, elements, types, parameters, relationships, materials, classifications, views, sheets and geometry definitions, with source identifiers on every record. | T3 | 5 |
| CORE-IO-042 | Exchange package writing | Writes deterministic packages from the neutral model with manifest hashes and counts; output passes all validation levels. | T3 | 5 |
| CORE-IO-043 | Exchange validation | Validates structure, schema, integrity, references and semantics in five levels and reports each failure with a stable `io.exchange.*` code in a loss report. | T3 | 5 |
| CORE-IO-044 | Exchange versioning | Reads every minor version of a supported major version, preserves unknown fields and optional extensions, and refuses unknown major versions and unimplemented required extensions without reading data. | T3 | 5 |
| CORE-IO-045 | Exchange geometry | Reads and writes B-rep bodies with analytic and NURBS geometry, indexed meshes, curves and shared definitions with `f64` placements, checking shell closure, orientation and index ranges. | T3 | 5 |
| CORE-IO-046 | Exchange drafting views | Reads and writes view definitions, sheets with viewports, schedules and 2D drafting geometry with styles and links to source elements. | T3 | 5 |
| CORE-IO-047 | Exchange incremental update | Reads packages that amend a base revision and writes change-only packages carrying the Arc `ObjectId` of each object, so a host update matches existing elements. | T3 | 5 |
| CORE-IO-048 | Producer report | Reads and writes the connector's producer report in the loss-report item shape and merges it into the import loss report. | T3 | 5 |

### Open readers for proprietary formats

| ID | Capability | Behavior | Tier | Phase |
|---|---|---|---|---|
| CORE-IO-049 | 3DM reading | Reads 3DM files through openNURBS in `arc-worker` into layers, objects with attributes, instance definitions, NURBS geometry, B-rep, meshes, materials and user strings, preserving unknown plug-in data. | T3 | 5 |
| CORE-IO-050 | FBX reading | Reads binary FBX 7.x into a neutral scene model with hierarchy, meshes, materials, cameras, lights, skeletons, skins, blend shapes and animation curves; ASCII files fail with `io.unsupported_version`. | T3 | 5 |
| CORE-IO-051 | DGN V7 reading | Reads DGN V7 files from the published specification into levels, 2D and 3D elements, cells, complex chains and shapes, text, color tables and reference attachments. | T3 | 5 |

### Licensed bridges

| ID | Capability | Behavior | Tier | Phase |
|---|---|---|---|---|
| CORE-IO-052 | Bridge descriptors | Loads user-installed bridge descriptors that name an adapter executable, accepted input formats and output format; every bridge is disabled until the user enables it, and none is searched for or downloaded. | T3 | 5 |
| CORE-IO-053 | Bridge conversion job | Runs `bridge.convert` in `arc-worker`: starts the adapter as a separate process with an empty output directory, limits and cancellation, then reads the result under the caller's limits profile; failures leave the document unchanged. | T3 | 5 |
| CORE-IO-054 | Bridge provenance | Records the bridge name and version in the loss report header and keeps the input file as the source of preserved records. | T3 | 5 |

### Constrained platforms

| ID | Capability | Behavior | Tier | Phase |
|---|---|---|---|---|
| CORE-IO-055 | Constrained limits profile | Provides the `constrained` limits profile for browser and tablet or phone builds, and reports `io.limit_exceeded` with a suggestion to submit the import to a worker. | T3 | 5 |

## DXF as implemented

The mapping of the neutral model to the drafting types, with the import and export commands, is
in [arc-draft-dxf.md](arc-draft-dxf.md).

`arc-io-dxf` is the first part of the family. It depends on `arc-base` only (the table above also
allows `arc-geom`; the neutral model stores coordinates as plain `f64` arrays and needs nothing
from it), reads and writes byte buffers and streams, and builds for `wasm32-unknown-unknown`.

### Reading

- `read(bytes, options)` and `read_stream(reader, options)` accept ASCII and binary files. A
  binary file starts with the binary sentinel; one-byte group codes (R12 binary) and two-byte
  group codes are told apart by the first group. A leading UTF-8 byte-order mark is skipped.
- `entity_from_records(records, limits)` and `entity_records(entity)` read and write one entity as its
  records, without a file.
- The version comes from `$ACADVER`: `AC1009` (R12), `AC1012`, `AC1014`, `AC1015`, `AC1018`,
  `AC1021`, `AC1024`, `AC1027` and `AC1032`. A file without the variable is read as R12; any other
  value fails with `io.unsupported_version`.
- Group values are typed by the published group-code ranges (`value_kind`). An ASCII group code
  outside the ranges keeps its value as text; in a binary file it fails with
  `io.dxf.group_code_invalid`. Numbers must be finite. 8-bit integers (codes 280–289) are stored
  as 0 to 255; negative ASCII values are taken as their unsigned byte. Comments (999) are skipped
  and counted.
- Errors carry the one-based line of the group-code line (ASCII) or the byte offset of the group
  (binary) as the detail `line` or `offset`; errors found while typing a record carry the position
  of the record's group 0.
- `ReadOptions` holds the limits profile (`constrained` by default), a `Cancel` token and a
  progress callback. Every limit is checked before the allocation it guards and fails with
  `io.limit_exceeded` whose argument `limit` names the field of `Limits`:

| Limit | Enforced on |
|---|---|
| `input_bytes` | The input length, before any parsing; `read_stream` reads at most one byte more |
| `record_count` | Records (groups 0) over the whole file |
| `string_bytes` | Every text value and binary chunk before decoding, and the joined content of multi-line text |
| `array_length` | Groups per record, and every count group of a hatch before its elements are read |
| `nesting_depth` | Section (1), record (2), table entry or block entity (3), vertex or attribute (one more), plus open `102` and `1002` braces |

  The decompression limits do not apply to DXF. The memory and wall-clock limits are not checked
  by the reader: memory is bounded by the limits above, and the caller ends a read by cancelling.
- Progress reports bytes read on the first record, every 1024 records and at the end; the token is
  checked before every record and a cancelled read returns `base.cancelled`.

### Text encodings

Files before 2007 are decoded with the code page of `$DWGCODEPAGE` (`ANSI_1252` when absent),
found by a first pass over the header before any text is decoded. The single-byte code pages 1250,
1251, 1252, 1253, 1254 and 1257 are implemented. A byte without a character in the page, and every
byte of 0x80 or above under any other page (including the East Asian multi-byte pages), becomes the
raw-byte character U+F700 + byte and is reported (`io.dxf.byte_unmapped` or
`io.dxf.code_page_unsupported`, outcome `approximated`); writing to the same code page restores the
byte. Files of 2007 and later are UTF-8; invalid UTF-8 fails with `io.dxf.text_invalid`. In every
version `\U+XXXX` escapes decode to their character, surrogate pairs combine, and malformed
escapes stay as written. `\M+` escapes are not decoded.

### The neutral model

`Drawing` holds the version, header variables (name and value groups typed by group code), classes,
the symbol tables, blocks, entities, objects and preserved sections. Every record starts with a
`Head`: its handle (the source identifier; group 5, or 105 for dimension styles), owner (the first
330 before the subclass markers) and application groups (`102` braces before the markers).
Entities carry `EntityProps`: paper space, layout name, layer, linetype, color in its three forms
(number, true color, color name), lineweight, transparency, linetype scale, visibility,
elevation, thickness and extrusion. Every record keeps groups the model does not type as `extras`
and extended data as `XData` per application.

| Kind | Typed |
|---|---|
| Tables | VPORT, LTYPE (with pattern elements), LAYER, STYLE, VIEW, UCS, APPID, DIMSTYLE (dimension variables stay groups by code), `BLOCK_RECORD` (with preview bytes) |
| Entities | POINT, LINE, RAY, XLINE, CIRCLE, ARC, ELLIPSE, LWPOLYLINE (bulges, widths, vertex ids), POLYLINE with VERTEX and SEQEND records, SPLINE (knots, weights, control and fit points), TEXT, MTEXT (raw content joined from its chunks), ATTRIB, ATTDEF, INSERT with ATTRIB and SEQEND records, DIMENSION (all kinds as data), LEADER, HATCH (polyline and edge loops with line, arc, ellipse and spline edges, source handles, pattern lines, seed points), SOLID, TRACE, 3DFACE, VIEWPORT, IMAGE, WIPEOUT, BLOCK, ENDBLK |
| Objects | DICTIONARY, XRECORD, LAYOUT (plot settings stay groups), GROUP |
| Preserved | Every other section, table, entity type and object type as `PreservedRecord`s with all groups in order; unknown groups of typed records as `extras`; groups after a `101` embedded-object marker as `extras` |

Subclass markers (100) of typed records are not stored; the writer writes the markers of each
typed kind. Table entry counts and list counts are derived. Preserved groups of a typed record are
written after its typed groups, so their position relative to typed groups is not kept.

### Writing

`write(drawing, options)` writes ASCII (or binary with `binary: true`) DXF of versions 2000 to
2018; earlier targets fail with `io.unsupported_version`. Output is deterministic: sections in the
order header, classes, tables (VPORT, LTYPE, LAYER, STYLE, VIEW, UCS, APPID, DIMSTYLE,
`BLOCK_RECORD`, then preserved tables), blocks, entities, objects, preserved sections; numbers in
the shortest decimal form that reads back to the same `f64`; integers in decimal; lines ending in
CR LF. Handles are kept; a record without a handle, or with the handle of a record written before
it, receives the next free handle above the highest handle of the model (`io.dxf.handle_assigned`),
a renumbered polyline or block reference has the owner of its vertex and attribute records
rewritten, a preserved record's group 5 is rewritten the same way, and `$HANDSEED`, when present,
is set to the next free handle. Before 2007, text is encoded in the drawing's code page and
characters outside it become `\U+XXXX` escapes; line breaks, NUL and a backslash that starts `U+`
are always escaped, so every string reads back unchanged. Multi-line text is split into chunks of
250 characters. Hatch spline fit data is written for 2010 and later and reported as dropped for
earlier targets. The writer does not create structure the model lacks (block records, model and
paper space blocks, the root dictionary); a model without a block record table is reported with
`io.dxf.structure_incomplete`. A value that does not fit its group code fails with
`io.dxf.write_value_invalid`.

### Loss reports

Every successful read and write returns a `LossReport` serializable to
`schemas/loss-report.schema.json`. Items are aggregated per reason and record kind; the argument
`count` gives the number of occurrences and `source_id` the handle of the first. `summary.mapped`
counts typed records. The crate leaves file name, hash, application and time empty for the caller.

| Reason | Outcome |
|---|---|
| `io.dxf.section_preserved` | `preserved` |
| `io.dxf.table_preserved` | `preserved` |
| `io.dxf.record_preserved` | `preserved` |
| `io.dxf.groups_preserved` | `preserved` |
| `io.dxf.comment_dropped` | `dropped` |
| `io.dxf.code_page_unsupported` | `approximated` |
| `io.dxf.byte_unmapped` | `approximated` |
| `io.dxf.fit_data_dropped` | `dropped` |
| `io.dxf.raw_bytes_written` | `approximated` |
| `io.dxf.handle_assigned` | `mapped` |
| `io.dxf.structure_incomplete` | `approximated` |

### Error codes

| Code | Category | Meaning |
|---|---|---|
| `io.limit_exceeded` | `limit_exceeded` | A limit of the profile was exceeded; the argument `limit` names it |
| `io.unsupported_version` | `unsupported` | The file's version is not read, or the target version is not written |
| `io.stream_failed` | `io` | Reading from a stream failed |
| `io.dxf.truncated` | `corrupt_data` | The input ends inside a group, section, table, block or sequence |
| `io.dxf.group_code_invalid` | `corrupt_data` | A group code is not a non-negative integer, or is unknown in a binary file |
| `io.dxf.value_invalid` | `corrupt_data` | A value does not parse as its code's type, is out of range or is not finite |
| `io.dxf.structure_invalid` | `corrupt_data` | Sections, tables, blocks, records or hatch data are not arranged as the format requires |
| `io.dxf.text_invalid` | `corrupt_data` | Text of a 2007 or later file is not valid UTF-8 |
| `io.dxf.write_value_invalid` | `invalid_input` | A model value cannot be written |

The `io.*` codes without a format segment are registered here because this is the first crate of
the family; they move to a shared registry when a second format crate needs them.

## DWG reading as implemented

`arc-io-dwg` is the first DWG part (CORE-IO-011). It reads DWG files of versions R13 to R2018 from
bytes and returns the neutral drawing model of `arc-io-dxf` with a loss report. The file is read by
the library `acadrust` 0.6.8 (MPL-2.0, used unmodified), which is wrapped so that no type of the
library appears in a signature, a result or an error. The layer amendment and the reasons for the
same-layer edge to `arc-io-dxf` are in [ADR-0001](../adr/0001-enforced-layering.md#amendment-dwg-reader-over-a-wrapped-library).
The crate is in the WebAssembly set; its build for `wasm32-unknown-unknown` succeeds with the
library's default features off. Reading DWG files that are not trusted is experimental until
parsing runs in a separate worker process (CORE-IO-013).

### Reading

- `read(bytes, options)` takes the options of the DXF reader (`ReadOptions`: limits profile,
  cancellation token and progress callback) and returns `ReadOutput`. The DWG file is never read by
  path.
- Before the library is called, two checks run in this order. The input size is compared with
  `input_bytes`. The first six bytes must be `AC` followed by four digits, and the version they name
  must be one of the signatures below.

| Signature | Release |
|---|---|
| `AC1012` | R13 |
| `AC1014` | R14 |
| `AC1015` | R2000 |
| `AC1018` | R2004 |
| `AC1021` | R2007 |
| `AC1024` | R2010 |
| `AC1027` | R2013 |
| `AC1032` | R2018 |

  Four-digit signatures outside the table, such as R12 (`AC1009`), are refused with
  `io.dwg.version_unsupported`. Input that does not begin with `AC` and four digits, including the
  `AD` prefix, is refused with `io.dwg.signature_invalid`. The release names follow the version
  families the library documents.
- The library reads the bytes through a cursor. Its decompression budget is the profile's
  `decompressed_bytes`. The failsafe mode of the library is off: a damaged file is an error, not a
  repaired drawing. A budget refusal of the library is reported as `io.limit_exceeded` with the
  argument `limit` set to `decompressed_bytes`; the refusal is recognized by the library's message
  text, and a test of this crate fails if that text changes.
- The read, the whole mapping and the drop of the library's document run inside one
  `catch_unwind` (the isolation boundary of `library.rs`), in native builds only. A panic anywhere
  in that span, including in a library accessor, a destructor or the progress callback, becomes
  `io.dwg.library_failed`. Only the neutral drawing and report leave the boundary. Cancellation and
  limit errors are not panics and keep their own codes. The WebAssembly build has no such boundary:
  there a panic aborts the module, so the library's panics are not contained. The boundary also does
  not protect against aborts, stack overflows or unbounded memory use inside the library; running the
  read in `arc-worker` is the intended hardening, and it is required before untrusted files are read
  (CORE-IO-013).
- The library bounds some per-record allocations only by the record length times the size of the
  element, so a small multiline, table or mesh record can make the library reserve memory far larger
  than the record. This crate cannot prevent that; untrusted files are read only in the worker
  process (CORE-IO-013).
- The library's mesh budget is set to zero faces and zero face indices (`with_mesh_limits(0, 0)`):
  a MESH record is read without its faces and reported as not carried. The library still probes host
  memory for its default budget, which reserves nothing.
- The library's decompression budget is the profile's `decompressed_bytes`, as above.
- After the library returns, the model is checked against the profile. `record_count` counts every
  entity, block entity, table entry, polyline vertex and insert attribute, as the DXF reader counts
  its records; vertices and attributes count when they are mapped. `array_length` bounds the
  vertices, control and fit points, knots, boundary paths, the edges of a boundary path, boundary
  handles, pattern lines and dashes, linetype elements and preview bytes of each record.
  `string_bytes` bounds every text value and name, including layer, linetype and color names of
  entities, and the names of dimension blocks, styles and text. A failure is `io.limit_exceeded`
  naming the field. These limits bound the mapped model; the library has already allocated the file
  when they apply.
- Cancellation is checked before the library call, after it, and before every record of the mapping.
  The library call cannot be cancelled once it has started. Progress is reported while the drawing is
  mapped, every 1024 records and at the end; the total is the number of entities.
- A number that is not finite is not passed through. The record or field that holds it is skipped and
  counted in `io.dwg.value_skipped`: a header variable with a number that is not finite (the report names it, for example `$LTSCALE`), a linetype with a length that is
  not finite, a text style with a number that is not finite, and the base point of a block (which
  becomes the origin). An entity with such a number is invalid and is skipped, and an insert with an
  attribute whose number is not finite is skipped as a whole.

### Writing

`write(drawing, options)` returns the bytes of a DWG file of version 2000, 2004, 2007, 2010, 2013 or
2018 and a loss report with the direction `export` (CORE-IO-012). It never touches a file.

1. `arc-io-dxf` writes the drawing as DXF text of version R2018 in memory, bounded by
   `decompressed_bytes`. A spline that has control points and fit points is written with its control
   points only, because a DWG file holds one of the two, and is reported as `io.dwg.fit_points_dropped`.
2. The wrapped library reads the text and writes the DWG file, inside the same isolation boundary as a
   read.
3. `read` reads the file again, and the result is compared with the text of step 1. A file that cannot
   be read again is an error, and its bytes are not returned.

The comparison finds each entity of the spaces and of the blocks by its handle. An entity that is
missing is `io.dwg.entity_not_written`; one with another value in a group code is
`io.dwg.entity_changed`. Numbers may differ by 1e-9 of their size, letter case in names does not count,
and neither do handles, class markers, the names of anonymous dimension blocks and flags that follow
from the rest of the record. A value that only the file states is a default made explicit. Layers,
linetypes, text styles, dimension styles and block records are compared by name
(`io.dwg.table_entry_not_written`), and objects by their number per type (`io.dwg.object_not_written`).
An entity on a layer that the layer table lacks is written on layer `0` and reported as changed.

The values of table entries and objects, extended data and header variables are not compared yet, and
the out-of-process check with an independent reader is not part of CI.

### Test fixtures

The `testing` feature (off by default, not part of the WebAssembly build) exposes
`arc_io_dwg::testing::sample_dwg_bytes`, which builds a small R2018 drawing in memory, writes it with
the library's writer and returns the DWG bytes. The drawing has a layer, a line, a block with a circle
whose record units are inches, an insert of the block and a fixed fingerprint and version identifier.
Products enable the feature in their dev-dependencies to read the fixture in their own tests. The
library's writer is the only writer used; no file from another product is involved.

### Mapping

The library reports angles in radians, and the neutral model holds the degrees of the file format
(the DXF text convention; see [arc-io-dxf](#dxf-as-implemented) and the drafting spec's
[header variables](arc-draft-dxf.md#header-variables-of-the-export)). The mapping converts them, so a
drawing means the same thing whichever file it came from.

What the mapping below has no row for comes from the detail: the library writes its document as DXF
text of version R2018 in memory, and the [DXF reader](#dxf-as-implemented) reads that text under the
same limits, with `decompressed_bytes` as the limit of the text. The records keep the handles of the
DWG file. The mapper takes from the detail the entities it has no mapping for, every dimension, the
extended data of the mapped entities, the dimension styles, the view tables, the objects and the
classes; records the DXF model does not type are kept as preserved records, as from a DXF file. A
drawing the library cannot write as text, or whose text the DXF reader refuses, is mapped without the
detail, and the loss report counts what is missing. The detail costs the memory and time of a second
read of the drawing as DXF.

| Library data | Neutral model |
|---|---|
| Header variables | Header variables under their DXF names and group codes, the same names the DXF reader keeps. Mapped: the identity values `$FINGERPRINTGUID` and `$VERSIONGUID` (group 2), `$HANDSEED` (group 5, hexadecimal text of the library's handle seed), `$DWGCODEPAGE`, `$MENU`, `$PROJECTNAME`, `$LASTSAVEDBY` and `$HYPERLINKBASE`; units and measurement (`$INSUNITS`, `$MEASUREMENT`, `$LUNITS`, `$LUPREC`, `$AUNITS`, `$AUPREC`, `$ANGBASE`, `$ANGDIR`); model space limits, extents and insertion base (`$LIMMIN`, `$LIMMAX`, `$LIMCHECK`, `$EXTMIN`, `$EXTMAX`, `$INSBASE`); current layer, text style, linetype, dimension style and multiline style by name; and the drafting settings `$LTSCALE`, `$CELTSCALE`, `$TEXTSIZE`, `$TRACEWID`, `$ELEVATION`, `$THICKNESS`, `$PDSIZE`, `$PDMODE`, `$ORTHOMODE`, `$FILLMODE`, `$PSLTSCALE`, `$PLINEGEN`, `$LWDISPLAY`, `$CELWEIGHT`, `$USRTIMER` and the creation and editing times `$TDCREATE`, `$TDUPDATE` and `$TDINDWG`. A real value that is not finite is skipped and reported. Every other header variable, including the dimension system variables (`DIM*`) and the view, camera, render, UCS and spline settings, is counted as one item of `io.dwg.header_dropped`. The R12 view, snap and grid state (`legacy`) is not mapped |
| Layers | LAYER entries: color number (negative when the layer is off), true color, linetype name, plot flag, lineweight; flags frozen (1), frozen in new viewports (2) and locked (4). A layer that is off with the by-block color cannot carry the off state in a color number of 0, so the color 7 is used, negated, and the layer is partial (`color`) |
| Linetypes | LTYPE entries: description, alignment, pattern length and element lengths; complex elements are partial. A linetype with a length that is not finite is skipped |
| Text styles | STYLE entries: height, width factor, oblique angle in degrees (the library stores radians), last height, font names, generation flags. A style with a number that is not finite is skipped |
| Application names, dimension styles | APPID entries by name; DIMSTYLE entries with their variables from the detail, or by name with the variables partial without it |
| Block records | BLOCK_RECORD entries: insertion units in the flags (group 70, as the DXF reader keeps them), layout handle, explodable and scalable flags, preview bytes; the xref load state is partial (`xref_load_state`) |
| Block definitions | One block for each block record that is not a layout. A layout is a record with a layout handle, or a record named `*Model_Space` or `*Paper_Space`, whatever its handle; the record of every sheet but `*Paper_Space` is a block too when the detail holds the layouts, as in a DXF file. The definition holds the block flags (anonymous 1, has attributes 2, xref 4, xref overlay 8, external 16), the base point, and its entities. Block members named by a handle that names no entity of the file are counted in `io.dwg.handle_unresolved` |
| Model space and paper space | Top-level entities; paper space entities carry the paper-space flag |
| LINE, RAY, XLINE, CIRCLE, ARC, ELLIPSE, POINT | The same kinds; angles of arcs and points are converted from radians to degrees; ellipse parameters stay in radians, as the DXF model stores them |
| Lineweight of an entity | The lineweight is absent when the entity takes the layer's or the default lineweight, as an entity without the lineweight group has none in the DXF reader; by-block is the code -2 and a value is kept |
| LWPOLYLINE | Vertices with bulges, widths and ids; closed and plinegen flags; the elevation of the entity is the common elevation |
| POLYLINE (two-dimensional) | Polyline with its vertices, which take the layer and paper-space flag of the polyline. Flags closed (1), curve fit (2), spline fit (4) and linetype generation (128) are kept, and the other flags are partial (`polyline_flags`). The smoothing type is kept as the smooth type. The elevation is the z of the origin point, as the DXF reader keeps it, and not a common property |
| SPLINE | Knots, weights, control points, fit points, tangents, degree and flags |
| TEXT, MTEXT | Text with height, rotation, width factor, oblique angle, style, alignments and attachment; the line spacing style and factor are kept; MTEXT columns and background are partial |
| INSERT | Block reference with scales, rotation, array counts and spacings, and its ATTRIB entities. Each attribute takes the paper-space flag of its insert and its own normal, which must be finite |
| HATCH | Pattern name, solid and associative flags, pattern angle, scale and type, boundary paths, pattern lines and seed points. The elevation is the z of the elevation point, not a common property. A path made of one polyline keeps the polyline form, with the bulge of each vertex and `has_bulge` set when a bulge is not zero. Other paths keep line, arc, ellipse and spline edges. Elliptic edges store the circular angle of each end, in degrees, as the file does: the library's ellipse parameter `t` converts to `atan2(ratio sin t, cos t)`. Rational spline edges take their weights from the z of their control points. A polyline inside a multi-edge path becomes line edges, and an arc edge for each bulged segment, and is partial (`hatch_polyline_edges`). Gradient fills are partial (`hatch_gradient`) |
| DIMENSION | The dimension of the detail, with its measured points and angles. Without the detail: definition, text and insertion points, type, text, style and block names; the geometry beyond these is partial |
| Other entity types, objects, classes, VPORT, VIEW and UCS entries | The records of the detail |

The library exposes about 300 header variables as typed fields, each documented with its DXF name.
The mapping above reads the identity, units, limits and current-name fields and the drafting
settings listed in the header row. Not exposed by the library: the raw fixed-layout header of
R12 files (crate-private in the library), and any DXF header variable that has no typed field. The
variable list was taken from the library's field documentation, not from a DXF specification, so a
variable missing from that list may also be absent from the library.

Entities outside any block or layout, meshes, and entity types that the detail lacks are counted in
`io.dwg.entity_dropped` by type name. Notifications, and objects and classes that the detail lacks,
are counted in `io.dwg.object_dropped`. The VX table, and entries of the view port, view and user
coordinate system tables that the detail lacks, are counted in `io.dwg.table_dropped`. Block members
named by a handle that names no entity of the file are counted in `io.dwg.handle_unresolved`. An
entity kept as a preserved record is counted in `io.dxf.record_preserved`.

Data of a mapped record that the model does not carry is named in the argument `properties` of the
partial item for the record kind: `color`, `transparency`, `graphic_data`, `extended_data`,
`references`, `knot_parameterization`, `dimension_detail`, `mtext_columns`,
`mtext_background`, `annotative`, `attribute_mtext`, `hatch_mpolygon`, `hatch_polyline_edges`,
`hatch_gradient`, `polyline_flags`, `plot_style`, `xref`, `xref_load_state`, `true_type_font`,
`shape_file`, `vertical`, `complex_elements`, `xref_path`, `description`, `insert_handles`,
`dimension_variables`, `large_radial` and `alignment`. The names of all records of a group are
merged, in alphabetical order; at most 32 names are listed and any others are summarized as
`and more`. The count covers the whole group.

### Loss reports

Every successful read returns a `LossReport` in the form of `schemas/loss-report.schema.json`. The
header has format `dwg`, the release name as version and the direction `import`. `summary.mapped`
counts the records the model carries, as the DXF reader counts its kept records: the entities (the
top-level and block members), the BLOCK and ENDBLK record of each block definition, the six symbol
tables, every table entry, the objects and the classes.

| Reason | Outcome |
|---|---|
| `io.dwg.header_dropped` | `dropped` |
| `io.dwg.table_dropped` | `dropped` |
| `io.dwg.table_entry_partial` | `approximated` |
| `io.dwg.object_dropped` | `dropped` |
| `io.dwg.entity_dropped` | `dropped` |
| `io.dwg.entity_partial` | `approximated` |
| `io.dwg.value_skipped` | `dropped` |
| `io.dwg.handle_unresolved` | `dropped` |
| `io.dwg.entity_not_written` | `dropped` |
| `io.dwg.entity_changed` | `approximated` |
| `io.dwg.table_entry_not_written` | `dropped` |
| `io.dwg.object_not_written` | `dropped` |
| `io.dwg.fit_points_dropped` | `approximated` |
| `io.dxf.record_preserved` | `preserved` |

### DWG header variables

Angle-valued header variables, in degrees in the neutral model:

| Variable | Library field | Status |
|---|---|---|
| `$ANGBASE` (angle base) | `angle_base` (radians) | Mapped in degrees |
| `VIEWTWIST`, `LOFTANG1`, `LOFTANG2`, `CHAMFERD`, `DIMJOGANG` | `view_twist`, `loft_angle1`, `loft_angle2`, `chamfer_angle`, `dim_jog_angle` (radians) | Not mapped; counted in `io.dwg.header_dropped` |
| `SNAPANG` (snap angle), polar angle | not exposed by the library | Not available from DWG input |

The flag `$LWDISPLAY` (group 290) carries a Boolean, as the DXF format does, not an integer; a Boolean
in an integer group would be refused by the writer.

The angle base is the only angle variable the mapping carries; the others would convert the same way
when they are mapped. The DXF reader keeps header angles as the file writes them, so no conversion is
needed on that path.

### Error codes

| Code | Category | Meaning |
|---|---|---|
| `io.dwg.signature_invalid` | `corrupt_data` | The input does not start with `AC` and four digits |
| `io.dwg.version_unsupported` | `unsupported` | The signature names a version outside R13 to R2018, or a write asks for a version before 2000; the argument `version` is the signature |
| `io.dwg.truncated` | `corrupt_data` | The library reached the end of the input inside a structure it needs |
| `io.dwg.structure_invalid` | `corrupt_data` | The library reports malformed structures, unknown handles or unsupported content |
| `io.dwg.checksum_mismatch` | `corrupt_data` | A checksum stored in the file does not match its data |
| `io.dwg.library_failed` | `internal` | The read or the mapping of the wrapped library panicked (native builds only; a WebAssembly panic aborts instead), or the library could not write the drawing; no file is returned |

The shared codes `io.limit_exceeded` (`limit_exceeded`) and `base.cancelled` (`cancelled`) apply as
in the DXF reader. The limit code names the field of the profile in the argument `limit`.

### Tests

The tests are in `crates/arc-io-dwg/tests` and in the modules of the crate. A sample drawing is built
in the test with the library's own writer, for each version from R13 to R2018, with layers, lines,
an arc, text, a polyline, an mtext, a hatch, a solid and a block with an insert and an
attribute. Its mapped values, the dropped and partial items, the limit errors, the signature and
version checks, the truncation and the cancellation are asserted. Further tests build one feature
with the library's writer (an off layer, a text style with an oblique angle, a two-dimensional
polyline, a bulged hatch polyline, an elliptic hatch edge with ratio 0.5, a rotated dimension, a mesh,
a model space in the R13 version) and assert the mapped value. A writer refusal fails the test. Inputs the writer
cannot produce, such as a block member that names no entity or a linetype with a number that is not
finite, are tested on the mapping functions with constructed library values. The isolation boundary
is tested with a closure that panics and one that panics in a destructor (native builds). Property tests read
arbitrary bytes, bytes that start with a supported signature, and up to 128 mutations of a valid
file at any position, and assert that no read unwinds or reports a library panic. No sample file is
part of the repository.

## SVG and PDF output as implemented

`arc-io-pdf` writes plot streams (`arc_draft::plot::PlotStream`, see [arc-draft.md](arc-draft.md),
"Plotting as implemented") to SVG (CORE-IO-038) and PDF (CORE-IO-037). It depends on `arc-base`,
`arc-geom`, `arc-draft` and `arc-command` and on no third-party crate beyond the ones those use
(`serde`, `serde_json`, `schemars`): both writers are Arc-owned, written from the published SVG 1.1
and PDF 1.7 file structures, so `krilla` and `lopdf` of the dependency table are not used by this
part. The writers read and write byte buffers, never paths; the only code that touches files is the
command `core.draft.plot` (see "The plot command"), which goes through the command context. The
crate builds for `wasm32-unknown-unknown`, where the context denies every file access. The
stream's units are millimeters from the lower left corner of the page.

### Entry points and options

- `write_svg(stream, options)` writes one page as one SVG document. A caller with several pages
  calls it once per page; one document with nested page groups was rejected because viewers show
  only one page of it.
- `write_pdf(streams, options)` writes one page per stream, in the order given; no stream is
  `io.pdf.option_invalid` (argument `option` is `streams`).
- Both return `Output { bytes, report }`. `WriteOptions` holds the limits profile (`constrained`
  by default), a `Cancel` token, a progress callback, `chord_mm`, `title`, `creation_date` and `outline` (PDF bookmarks).
  `chord_mm` is the chord tolerance in millimeters (0.000001 to 100, default 0.005) and `Tolerance`
  of `arc-base` is not used, because its chord is in meters of model space and a plot needs
  page-space values.
- Limits, as for an export: `input_bytes` bounds the file size (the largest file a reader with the
  same profile accepts), `record_count` the plot items plus pages (and, for SVG, viewport clips), `array_length` the vertices of
  one polyline, flattened curve or list of pieces, `string_bytes` the title. Counts are checked
  before any work, the file size before every item and at the end, and each failure is
  `io.limit_exceeded` whose argument `limit` names the field. The PDF writer counts page content before
  it is compressed; its streams are deflated and a pen is written only when it changes. `nesting_depth` and the decompression
  limits do not apply. The caller ends a write by cancelling; the token is checked before every
  item and a cancelled write returns `base.cancelled`. Progress reports items done and in total
  (plot items plus one per page, and per clip in SVG) on the first item, every 256 items and at the end.
- Hostile values: a `chord_mm` outside its range, a title with a control character, a creation
  date that is not a valid `YYYY-MM-DDTHH:MM:SSZ`, are `io.pdf.option_invalid` (argument
  `option`). A stream with a page edge that is not finite and positive, larger than 1,000,000
  millimeters (SVG) or 14400 points (PDF), a plotted area that is not finite and ascending, an
  item whose clip index is out of range, or any written coordinate that is not finite or beyond
  1,000,000,000 millimeters is `io.pdf.stream_invalid` (argument `what`).

### What both writers draw

- **Order and clips.** Items are written in stream order. Everything is clipped to the plotted
  area; an item with a clip index is also clipped to that viewport region (a closed polyline,
  exact arcs kept). Consecutive items with the same clip share one clip group.
- **Paper.** The page is first filled with the paper color, opaque, as the raster output does, so
  masks (wipeouts) written as fills in the paper color hide what is beneath them.
- **Strokes.** A stroke without pieces draws the whole curve; with pieces it draws exactly those
  pieces, each a separate subpath, so dashes are the stream's and no dash pattern is written.
  A piece that is a point is a dot, a disc of the pen width. A point item is a dot. Pen width 0
  draws a line of width 0 in PDF (the thinnest line) and of 0.05 mm (`HAIRLINE_MM`) in SVG, and
  dots use the same minimum. End and join styles come from the pen; the miter limit is 4, as in
  the raster output.
- **Fills and masks.** A region is a closed polyline with exact arcs; it is filled with the
  nonzero rule (the stream carries one boundary and no rule; the raster output also fills nonzero).
  A region fill (parts with holes) is one path of all its loops, each one closed sub-path of its
  exact curves, filled with the even-odd rule (`fill-rule="evenodd"` in SVG, `f*` in PDF).
- **Polyline widths.** A polyline with vertex widths is stroked with the larger of the pen width
  and the mean vertex width, as the raster output does; the taper is not drawn
  (`io.pdf.polyline_width_approximated`).
- **Color.** The pen's linear color is converted to 8-bit sRGB; alpha is written as stroke and
  fill opacity (SVG) or an extended graphics state (PDF). Masks and the paper are opaque.
- **Text.** Stroke text is stroke items and is written like any stroke. Outline glyph runs are
  written as text over embedded subset fonts (see Fonts below) and count as mapped items. A run
  whose font forbids embedding, or whose outlines are not TrueType glyph data, is not written and
  is a loss item (`io.pdf.font_restricted` or `io.pdf.font_unsupported`, `dropped`); a run whose
  font bytes cannot be read is `io.pdf.font_invalid` (`failed`). PDF/A-2b is not provided; PDF/A is
  not requestable. The SVG writer writes no outline glyph runs: each is a loss item
  (`io.pdf.glyphs_dropped`, `dropped`).
- **Images.** An image with pixels is written with its brightness, contrast, fade and opacity
  applied and cut to its boundary: embedded as PNG in SVG, as an image object with a soft mask in
  PDF. Each written image holds its own pixels. An image without pixels is a loss item
  (`io.pdf.items_failed`, `failed`).
- **Curves.** Segments are lines, polylines are lines and arcs, circles and ellipses are arcs
  (a full turn is split in half arcs), NURBS curves are flattened with `chord_mm` and a turning
  angle of 15 degrees (`io.pdf.nurbs_flattened`, argument `tolerance_mm`). A ray or line without
  pieces, and a curve that cannot be flattened for a reason other than the vertex limit, is not
  written and is a loss item (`io.pdf.items_failed`, `failed`).
- **Numbers.** Every number is written with at most four decimals (0.1 micrometer in SVG
  millimeters, 0.0001 point in PDF), trailing zeros removed, no exponent and no negative zero.
  Output depends on the stream, the options and the platform's trigonometric functions only:
  no timestamp, identifier or random value is written.

### SVG

The document is sized in millimeters (`width="210mm"`) with a view box in paper millimeters
(`viewBox="0 0 210 297"`). The y axis is flipped in the coordinates (y is the page height minus
the stream's y), so no transform is written and a counterclockwise arc has sweep flag 0.

- Strokes are `path` elements with `fill="none"`, stroke color, width, cap, join and miter limit;
  lines are `L` commands; circular and elliptical arcs are `A` commands with exact radii and the
  rotation of the major axis (0 for a circle), split into pieces of at most a half turn. Fills
  are `path` elements with `fill-rule="nonzero"` (`evenodd` for region fills); dots are `circle` elements.
- The plotted area and each viewport clip are `clipPath` elements (`a`, `c0`, `c1`, ...) applied
  by `g` elements.
- A title is the `title` element, XML-escaped. Layers have no SVG form: the writer reports their
  number (`io.pdf.layers_dropped`, `dropped`, information).

### PDF

The file is PDF 1.7: a header, indirect objects, a cross-reference table with 20-byte entries,
a trailer without an identifier, and the start of the table. Object order is fixed: catalog,
page tree, information dictionary, optional content groups, then page and content stream per page,
then the five objects of each embedded font in the order of its family name and face index, and last
the images.

- **Pages.** The media box is the page in points (1 mm = 72 / 25.4 pt) from the lower left
  corner, the origin of the stream.
- **Content.** Content streams are not compressed (no encoder is added; the vector content is
  compact and a deflate stream would add a dependency for no capability). Operators are `m`, `l`,
  `c`, `h`, `re`, `W n`, `S`, `f`, `w`, `J`, `j`, `M`, `RG`, `rg`, `gs`, `q`, `Q`, `BDC`, `EMC`,
  and for outline text `BT`, `ET`, `Tf`, `Tm`, `Tj`.
- **Arcs.** PDF has no arc operator. An arc or ellipse is cubic Bezier pieces with control points
  from the tangents (factor 4/3 tan(a/4) for a piece of angle a). The piece count is the least
  that keeps the radial error of a circle of radius r below `chord_mm`, using the error
  0.00027 r (a / 90 degrees)^6 of a piece and at most 90 degrees per piece, at most 1024 pieces
  per arc; for an ellipse r is the larger semi-axis, which bounds the error. The count of arcs
  written this way is a loss item (`io.pdf.arcs_approximated`, `approximated`, argument
  `tolerance_mm`).
- **Fonts.** Each font that an outline glyph run draws with is embedded once for the document, in
  the order of its family name, face index, byte length and digest, as five objects: a composite
  font (`Type0`, `Identity-H`), its `CIDFontType2` descendant with `CIDToGIDMap /Identity` and the
  `W` array of the drawn glyphs' advances, the font descriptor, the `FontFile2` stream, and a
  `ToUnicode` CMap that maps each drawn glyph to the lowest Unicode scalar value the font's character
  map gives it; code points that are not scalar values (surrogates) are skipped, and a glyph with no
  such value has no entry. Two files under one family name are two embedded fonts. The font file is
  a TrueType subset with the font's glyph identifiers: drawn glyphs and the components of composite
  glyphs keep their outlines, every other glyph is empty. The copied outline bytes never exceed the
  length of the font's glyph data, so overlapping glyph ranges cannot grow the file. Its tables are
  `head`, `hhea`, `maxp`, `hmtx`, `loca`, `glyf`, and `cvt `, `fpgm` and `prep` when present. The base
  font name is a six-letter tag, a digest of the subset bytes, `+`, and the family name in ASCII
  letters and digits, cut so that the name stays within 127 bytes (the family part at 120
  characters). The descriptor takes its bounding box, ascent, descent and italic angle from `head`,
  `hhea` and `post`, and its cap height from `OS/2` (`sCapHeight`), in 1/1000 em. The `W` entries and
  the descriptor values are rounded half away from zero, not truncated. Each glyph is one text object
  (`BT`, `Tf`, `Tm`, `Tj`, `ET`) whose text matrix carries the placement, the size and the pen
  position. The embedding permission is the `OS/2` `fsType` field: a font with the restricted-license
  bit (`0x0002`), the no-subsetting bit (`0x0100`) or the bitmap-only bit (`0x0200`) is not embedded
  (`io.pdf.font_restricted`); an `OS/2` table too short to hold `fsType` is malformed
  (`io.pdf.font_invalid`). A font with CFF outlines is `io.pdf.font_unsupported`. Every other problem
  is `io.pdf.font_invalid`: bytes that do not parse, a size above `input_bytes` or a glyph count above
  `array_length` of the limits profile, a glyph identifier the font lacks, a missing glyph table, more
  than 1,000,000 component references followed for one subset (`COMPONENT_BUDGET`), or more than
  2,000,000 character map entries read for one ToUnicode map (`MAPPING_BUDGET`). A malformed font
  is a loss item for its runs, not an error of the document. A run whose glyphs are not drawn is
  neither written nor lost.
- **Layers.** Each distinct layer of the items of all pages is an optional content group named
  by the layer's object identifier, listed in the catalog (`OCProperties`, all on), ordered by
  identifier, and used per page through `Properties`. Consecutive items with the same clip and
  layer form one `q ... BDC ... EMC ... Q` run; items without a layer are outside any group.
  The stream carries identifiers, not layer names; a product maps the names (a gap).
- **Information.** `Producer` is `Arc arc-io-pdf`; `Title` is a literal string for printable
  ASCII and UTF-16 hexadecimal otherwise; `CreationDate` is written only when
  `creation_date` is set.
- **Outline.** `WriteOptions::outline` is a list of `OutlineEntry { title, page, children }`
  written as the document outline (bookmarks): each entry opens the page at the zero-based index
  `page` of the streams written, fit to the window, and the catalog asks viewers to show the panel
  (`PageMode /UseOutlines`). Entries nest through `children`; every entry is open. Bounds:
  all entries count against `record_count`, the nesting against `nesting_depth` (and 16 at most),
  a title against `string_bytes` (each is `io.limit_exceeded`); an empty title, a control
  character or a page index without a page is `io.pdf.option_invalid` (argument `option` is
  `outline`). No outline writes no outline objects. SVG ignores it.
- Not written: hyperlinks, PDF/A-2b, compression, a file identifier.

### The plot command

`register_commands` adds `core.draft.plot` (CORE-DRAFT-033). Permission classes `read` and
`file_write`, not undoable, on every surface; it needs no display and runs headless. Files are
written only through `Context::create_write`, so the session's write roots decide where it may
write, and every file is encoded before the first one is created: a failing page leaves no file.

| Parameter | Meaning |
|---|---|
| `layouts` | Layout space identifiers, in page order, at most 256 |
| `model` | Instead of `layouts`: `space`, `window` (`[min x, min y, max x, max y]`), `scale` (paper length per model length) and optional `paper` (`[width, height]` in millimeters, default 210 by 297); the window is centered on the paper without margins |
| `format` | `pdf`, `svg` or `png` |
| `path` | The output file, inside the write roots |
| `dpi` | Pixels per inch of PNG output, 1 to 10000, default 300 |
| `options` | Overrides of the plot settings: `area` (`layout`, `extents`, `window`), `window`, `scale`, `fit`, `center`, `origin`, `rotation`, `lineweights`, `styles`, `style_table`, `paper_color` (linear RGBA), `chord_mm`, `title` |

Exactly one of `layouts` and `model` is given. Each layout is plotted with `PlotOptions::from_layout`
(its sheet, window, scale, origin and plot style table) and the overrides applied on top; a
`window` alone implies `area` `window`; `fit` excludes `scale` and `center` excludes `origin`.

- **PDF.** All pages go into one file at `path`, in the order of `layouts`.
- **SVG and PNG.** One file per page. With one page the file is `path`; with several, `-N` (N from
  1, no padding) is inserted before the extension of the file name: `sheet.svg` gives
  `sheet-1.svg`, `sheet-2.svg`; a name without an extension gets the suffix at its end. The
  extension of `path` is not changed or checked.
- **PNG** needs the cargo feature `raster` of `arc-io-pdf`, which enables the feature of
  `arc-draft`. Without it the command fails with `io.pdf.raster_unavailable` before any work.
- **Result.** `paths` (the files written, as given or numbered), `pages`, and `reports`, one loss
  report per file in the order of `paths`, with `header.file_name` set. The PNG report has the
  format `png`, version `1.2`; it counts the plot items drawn (`io.pdf.items_written`), those the
  raster output skipped (`io.pdf.items_skipped`: outline glyph runs and curves that cannot be
  flattened) and the entities the stream left out (`io.pdf.sources_failed`).
- **Errors.** An inconsistent or out of range parameter is `io.pdf.plot_params_invalid` (argument
  `what` names it: `layouts`, `model`, `model.window`, `model.scale`, `model.paper`, `dpi`,
  `options.window`, `options.scale`, `options.origin`); a path outside the roots, a missing
  permission class and an input/output failure are the codes of `arc-command`; the plot and
  writer errors are passed through.
- **Paper rule.** Pens equal to the paper color plot in the contrasting extreme (see the plot
  style rules in [arc-draft.md](arc-draft.md)), so the default white entities show on white paper
  in every format.

### Loss reports

Every write returns a `LossReport` (header format `svg` or `pdf`, version `1.1` or `1.7`,
direction `export`) valid against `schemas/loss-report.schema.json`, also when nothing was lost.
Items are aggregated per reason and plot item kind (`point`, `stroke`, `fill`, `mask`, `glyphs`);
`source_id` is the source object of the first occurrence. `summary.mapped` counts items written
without any approximation. The type is the same shape as that of `arc-io-dxf`, defined again
because the layer table does not allow one format crate to depend on another.

| Reason | Outcome |
|---|---|
| `io.pdf.items_written` | `mapped` |
| `io.pdf.glyphs_dropped` | `dropped` |
| `io.pdf.font_restricted` | `dropped` |
| `io.pdf.font_unsupported` | `dropped` |
| `io.pdf.font_invalid` | `failed` |
| `io.pdf.items_skipped` | `dropped` |
| `io.pdf.layers_dropped` | `dropped` |
| `io.pdf.nurbs_flattened` | `approximated` |
| `io.pdf.arcs_approximated` | `approximated` |
| `io.pdf.polyline_width_approximated` | `approximated` |
| `io.pdf.items_failed` | `failed` |
| `io.pdf.sources_failed` | `failed` |

`io.pdf.sources_failed` counts the entities the stream itself lists in `failed`.

### Error codes of the output

| Code | Category | Meaning |
|---|---|---|
| `io.limit_exceeded` | `limit_exceeded` | A limit of the profile was exceeded; the argument `limit` names it (the same code as in the DXF table; it moves to a shared registry) |
| `io.pdf.option_invalid` | `invalid_input` | An option is out of range or malformed; the argument `option` names it |
| `io.pdf.stream_invalid` | `invalid_input` | A page size, area, clip index or coordinate of the stream cannot be written; the argument `what` names it |

| `io.pdf.raster_unavailable` | `unsupported` | The format is PNG and the crate has no `raster` feature enabled |
| `io.pdf.plot_params_invalid` | `invalid_input` | A parameter of `core.draft.plot` is missing, inconsistent or out of range; the argument `what` names it |

`base.cancelled` is returned when the token is cancelled.

## Shared bounded readers as implemented

`arc-io-common` holds the bounded ZIP and XML readers that CORE-IO-007 names, so that every
ZIP- and XML-based format reads them the same way. It depends on `arc-base`, on `miniz_oxide` for
inflation and deflation and on `quick-xml` for XML parsing; it reads byte buffers only, has no product type and
builds for `wasm32-unknown-unknown`. Format crates depend on it through same-layer edges that are
added when each one starts using it (ADR-0001, amendment "Shared bounded ZIP and XML readers").
The limits are `arc_base::Limits`, used directly: the crate defines no limits type of its own, so
the field names and profile values are those of [interchange.md](../architecture/interchange.md#hostile-input-limits).

- `ReadOptions` holds the limits profile (`constrained` by default) and a `Cancel` token. The token
  is checked every 1024 XML events, before every 32 KiB of inflate output and every 64 KiB of CRC
  computation, and a cancelled read returns `base.cancelled`.
- Every limit fails with `io.limit_exceeded` whose argument `limit` names the field of `Limits`:

| Limit | Enforced on |
|---|---|
| `input_bytes` | The buffer length, before any parsing |
| `record_count` | ZIP entries (before the directory is allocated); XML parser events |
| `string_bytes` | A ZIP entry name; an XML name, the bytes of one element's attributes, one text node |
| `array_length` | XML attributes of one element; namespace declarations in scope |
| `nesting_depth` | XML open elements |
| `decompressed_bytes` | Each declared size and the sum of declared sizes at open; the output of all reads together, failed reads included |
| `decompression_ratio` | Each declared size against the compressed size times the ratio, at open; the output of an inflate call |

### ZIP archives

- `ZipArchive::open(bytes, options)` validates the archive before any entry is inflated and returns
  the entries in directory order. `read_entry(index)` inflates one entry and returns its bytes after
  its CRC-32 is checked.
- Validation order: the input size; the end record, found by a backward search over at most 65,558
  offsets for a signature whose comment length ends at the end of the buffer; the ZIP64 locator and
  end record when the locator sits immediately before the end record; the disk fields (all zero,
  otherwise `io.zip.multi_disk`); every central record, with the count checked against
  `record_count` and against the directory size before the directory is allocated; for each entry,
  the name, the encryption flags, the method, the declared sizes and the ratio, and the uniqueness
  of the name; the names of all entries together, for file and folder conflicts; then, in the order
  of their local headers, each entry's local header (signature, name, method, the agreed flags, and
  CRC and sizes unless a descriptor follows the data) and its data descriptor when the central record
  sets bit 3. The directory and the end records must not share a byte with an entry, and no two
  entries may either. A local header that starts inside the directory, the end records or an
  earlier entry, or whose data reaches one of those ranges, is `io.zip.overlap`; the check happens
  before any later header is parsed.
- Supported methods are stored (0) and deflate (8). Encrypted entries (flags bit 0, bit 6) are refused
  with `io.zip.encrypted`; other methods with `io.zip.method_unsupported`.
- ZIP64 is read when the ZIP64 locator sits immediately before the end record. A field of the end
  record that holds its marker (`0xFFFF` for the count, `0xFFFFFFFF` for the size and the offset) takes
  the ZIP64 value; a field that does not hold a marker must equal the ZIP64 value, or the archive is
  refused with `io.zip.structure_invalid`. A marker without the locator is `io.zip.structure_invalid`;
  without the locator, an entry count of 65,535 is an ordinary count. In a central record, a 32-bit
  field that holds `0xFFFFFFFF` takes its value from the ZIP64 extension, in the order size, compressed
  size, offset. The values are then checked like any others.
- The local header and its central record must agree on the encryption (bits 0 and 6), UTF-8 (bit 11)
  and data descriptor (bit 3) flags; otherwise `io.zip.header_mismatch`.
- A data descriptor is accepted when its CRC and sizes equal the central record's (the signature is
  optional). Its sizes are 8 bytes wide when the local header carries a ZIP64 extra field and 4 bytes
  otherwise; a mismatch is `io.zip.data_descriptor_unverified`.
- Offsets are absolute. Data before the first entry (for example a self-extracting stub) makes the
  local headers disagree with the directory and is refused as `io.zip.header_mismatch`.
- Names: the bytes are UTF-8 when flag bit 11 is set. Otherwise each byte maps to the code point of
  the same value (ISO 8859-1), which names the bytes without claiming a code page. A name is refused
  (`io.zip.name_invalid`) when it is empty, contains a control character or an empty component, or
  is not valid UTF-8. It is refused (`io.zip.path_unsafe`) when it starts with `/`, contains a
  backslash, a colon or one of the characters `< > " | ? *`, or has a `.` or `..` component. It is
  refused with the same code when a component ends with a dot or a space, or when the stem of a
  component (the part before its first dot, without trailing spaces) is a Windows device name (`CON`,
  `PRN`, `AUX`, `NUL`, `COM1` to `COM9`, `LPT1` to `LPT9`), compared without regard to case. The
  errors for these Windows rules name the reason in their details. A trailing `/` marks a directory. Two names are duplicates
  (`io.zip.name_duplicate`) when their paths are equal after lowercasing every character by its simple
  Unicode mapping; canonical equivalence of Unicode forms is not considered. A file whose path is also
  a folder that another entry needs, such as `a` with `a/b`, is `io.zip.name_conflict`, under the same
  comparison.
- While inflating, the output is capped by the declared size, by the ratio and by the remaining
  budget, and the stream is stopped one byte past the cap. The output vector grows toward the declared
  size in bounded steps and never holds more than the declared size plus one byte of capacity. A stream
  that produces a different number of bytes from its declared size, or leaves compressed bytes unread
  (for example trailing bytes inside the entry's compressed range), is `io.zip.size_mismatch`.
- The budget is the archive's: every call to `read_entry` charges the bytes it produced against
  `decompressed_bytes`, whether the entry then passes its CRC-32 check or not. Reading an entry again
  uses budget again, and an entry that fails its checks cannot be inflated without limit.
- `write_archive(entries, method)` writes an archive of (name, data) entries in the given order, all
  stored or all deflated with `miniz_oxide` at level 6. Names are checked like the reader's names and
  for duplicates, and flagged as UTF-8; folder conflicts are not checked. The output is deterministic:
  every entry carries the DOS time 1980-01-01 00:00 and no extra fields. ZIP64 is not written: an
  entry, an offset or the directory of 4 GiB or more, or more than 65,534 entries, is
  `io.limit_exceeded`.

### XML documents

- `XmlReader::new(bytes, options)` returns a pull reader; `next_event()` returns `Event::Start`
  (name and attributes), `Event::End` (name) or `Event::Text`, and `None` at the end. An empty
  element yields a start and an end. Adjacent character data, CDATA sections and references form one
  text node. A comment ends a text node: text on either side of a comment is delivered as two
  `Event::Text` events. Comments are consumed without an event.
- The XML declaration is consumed without an event when it is the first event of the document. Any
  other declaration is a processing instruction and is refused.
- Attribute values are normalized as XML requires (white space becomes a space; character references
  are kept). Text line ends become line feeds. Names and values are UTF-8.
- Element and attribute names follow the `Name` production of XML 1.0 (fifth edition), checked by
  character ranges; a name that breaks it is `io.xml.syntax`. A qualified name has at most one colon,
  which is neither its first nor its last character; otherwise it is `io.xml.structure_invalid`. An
  empty namespace prefix (`xmlns:`) is therefore refused.
- Markup characters are refused where XML forbids them: a raw `<` in an attribute value and the
  sequence `]]>` in character data are `io.xml.syntax`. Write `&lt;` and `]]&gt;` instead.
- Outside the root element only white space is allowed, and it is not delivered. Character data,
  CDATA sections and references outside the root are `io.xml.structure_invalid`.
- Refused: a document type declaration (`io.xml.doctype_refused`), a processing instruction, including
  an XML declaration that is not the first event (`io.xml.processing_instruction_refused`), any entity
  reference other than the five predefined entities and character references (`io.xml.entity_refused`),
  a character reference to a value that XML does not allow (`io.xml.reference_invalid`), and a declared
  encoding other than UTF-8 or US-ASCII, or a UTF-16 byte-order mark (`io.xml.encoding_unsupported`).
  Entity expansion and external entities therefore cannot occur.
- Namespace declarations stay as attributes named `xmlns` or `xmlns:prefix`. `resolve_prefix(prefix)`
  returns the URI in scope (the innermost declaration wins; `xml` is bound to the XML namespace) and
  `split_qualified_name(name)` splits a qualified name. The declarations in scope are bounded by
  `array_length`.

### Error codes

| Code | Category | Meaning |
|---|---|---|
| `io.limit_exceeded` | `limit_exceeded` | A limit of the profile was exceeded; the argument `limit` names it |
| `io.zip.truncated` | `corrupt_data` | The archive ends inside a record, a header, a name or an entry's data |
| `io.zip.end_missing` | `corrupt_data` | No end record matches the end of the buffer |
| `io.zip.structure_invalid` | `corrupt_data` | A signature, count, offset or size of the archive's structures is inconsistent, including a ZIP64 record that disagrees with the end record |
| `io.zip.multi_disk` | `unsupported` | The archive spans several disks |
| `io.zip.encrypted` | `unsupported` | An entry is encrypted |
| `io.zip.method_unsupported` | `unsupported` | An entry uses a method other than stored or deflate |
| `io.zip.data_descriptor_unverified` | `corrupt_data` | A data descriptor does not agree with its central record |
| `io.zip.header_mismatch` | `corrupt_data` | A local header does not agree with its central record |
| `io.zip.overlap` | `corrupt_data` | Two parts of the archive share a byte |
| `io.zip.name_invalid` | `corrupt_data` | An entry name is empty, malformed or not valid UTF-8 |
| `io.zip.path_unsafe` | `corrupt_data` | An entry name is absolute, contains a backslash, a colon, a character Windows does not allow or a `.` or `..` component, or names a Windows device or ends a component with a dot or a space |
| `io.zip.name_duplicate` | `corrupt_data` | Two entry names are equal after normalization |
| `io.zip.name_conflict` | `corrupt_data` | A file has the name of a folder that another entry needs |
| `io.zip.size_mismatch` | `corrupt_data` | Compressed data does not produce its declared size, or leaves bytes unread |
| `io.zip.inflate_failed` | `corrupt_data` | A deflate stream is malformed |
| `io.zip.crc_mismatch` | `corrupt_data` | The data of an entry does not match its CRC-32 |
| `io.zip.entry_missing` | `not_found` | The index names no entry |
| `io.xml.truncated` | `corrupt_data` | The document ends inside a tag, a text node or an open element, or has no root |
| `io.xml.syntax` | `corrupt_data` | The markup is not well formed, including a name outside the XML grammar, a raw `<` in an attribute value and `]]>` in character data |
| `io.xml.structure_invalid` | `corrupt_data` | Elements do not nest, a second root starts, content other than white space appears outside the root, a qualified name has a misplaced colon, or an attribute repeats |
| `io.xml.text_invalid` | `corrupt_data` | A name, value or text is not UTF-8, or a value or text contains a character XML does not allow |
| `io.xml.doctype_refused` | `unsupported` | The document has a document type declaration |
| `io.xml.processing_instruction_refused` | `unsupported` | The document has a processing instruction, or an XML declaration that is not its first event |
| `io.xml.entity_refused` | `unsupported` | An entity reference is not one of the five predefined entities |
| `io.xml.reference_invalid` | `corrupt_data` | A character reference names no valid character or is not terminated |
| `io.xml.encoding_unsupported` | `unsupported` | The document is not encoded in UTF-8 |

## Mesh formats as implemented

`arc-io-mesh` is the OBJ, STL, PLY and glTF part of the family. It depends on `arc-base` and `arc-mesh`,
and on `serde` and `serde_json` for the loss report and the glTF JSON. The four formats are implemented in the
crate from their published descriptions; none needs a third-party crate. Its readers take byte buffers and never paths, and it builds for
`wasm32-unknown-unknown`. The neutral model is `MeshScene`: named `arc_mesh::TriMesh` parts, each
with an optional material name, and the materials of an MTL library. Per-vertex normals, texture
coordinates and colors are the attribute channels `Normal`, `Uv(0)` and `Color` of the mesh.

### Reading

- `obj::read(obj, mtl, options)` takes the OBJ bytes and, as an optional second buffer, the MTL
  bytes. The `mtllib` statement is ignored. Vertices (`v`), texture coordinates (`vt`) and normals
  (`vn`) are referred to by one-based indices, or by negative indices counted back from the end of
  the pool read so far. A part holds one vertex per distinct corner (position, texture coordinate
  and normal together), so attributes stay per vertex. Polygons are fan-triangulated. Each `o` or
  `g` statement starts a part, and a `usemtl` statement after faces starts a part too, so every
  part has one material. A `usemtl` stays in effect across following `o` and `g` statements, so a
  new object or group starts with the material in effect. Smoothing groups (`s`)
  and `mtllib` are not kept. A backslash at a line end joins the next line, and `#` starts a
  comment. Other statements (`l`, `p`, curves and surfaces) are skipped and reported. Every statement
  that is not blank counts against `record_count`, and every part that holds faces counts against
  `array_length`; a part without faces creates no mesh.
- MTL: `newmtl` starts a material. `Ka`, `Kd` and `Ks` take three colors; other forms (spectral or
  CIE curves) are skipped and reported. `d` (after an optional `-halo`) and `Tr` give the opacity.
  The statements `map_*`, `bump`, `disp`, `decal`, `refl` and `norm` keep the text after their
  name as written. Other statements are skipped and reported.
- `stl::read(bytes, options)` takes a file as binary when its length is 84 bytes plus 50 bytes for
  each facet, the count being the little-endian `u32` at bytes 80 to 84. Any other file is read as
  ASCII, one part for each `solid`. Corners with equal coordinates share a vertex. Facet normals
  and attribute bytes are not kept; a non-zero one is reported.
- `ply::read(bytes, options)` reads ASCII, binary little-endian and binary big-endian files. The
  first `vertex` and first `face` elements are read. Positions come from `x y z`, normals from
  `nx ny nz`, texture coordinates from `s t`, `u v`, `texture_u texture_v` or `texture_s
  texture_t`, and colors from `red green blue` with an optional `alpha`; integer colors are divided
  by 255. Faces come from the list `vertex_indices` (or `vertex_index`), are fan-triangulated, and
  are fan-triangulated; their triangles count against `array_length` as each face is read, and
  indices are checked against the vertex count after every element is read. Integer values are
  checked against the range of their declared type. A binary element without properties takes no
  bytes: it counts once against `record_count` and is skipped. Vertices keep their order. Other
  elements and properties are skipped and reported. The result is one part with an empty name.
- Every count, line and total size is checked before it is used. The limits of the profile are
  enforced as follows:

| Limit | Enforced on |
|---|---|
| `input_bytes` | Each input buffer, before any parsing |
| `string_bytes` | Each line, and each joined OBJ statement |
| `record_count` | OBJ statements that are not blank, MTL statements, STL facets and PLY records over all elements |
| `array_length` | Corners of a polygon, vertices and triangles of a part, parts of an OBJ file, triangles of a PLY file, PLY list lengths and header elements |

  A count that the remaining bytes cannot hold fails with `io.mesh.truncated` before any record is
  read, so a declared count does not drive an allocation.
- A loss report keeps at most 1024 distinct items. Further record kinds join one item per reason
  with the record kind `(overflow)`, and the counts stay exact.

### Writing

- `obj::write(scene, options)` writes ASCII. Each part writes `o`, then `usemtl` when it has a
  material, then its positions, normals and texture coordinates when present, then faces with
  one-based indices. Parts without triangles are skipped and reported. With `mtl_name` set and
  materials present, the file begins with `mtllib`. The result carries the MTL bytes when the scene
  has materials; the caller stores them under the name it chose. Names may not contain `#`, a
  backslash or a line break. Texture statements of the MTL file are written only for the slots the
  reader keeps (`map_*`, `bump`, `disp`, `decal`, `refl`, `norm`); other slots are skipped and
  reported as dropped texture references.
- `stl::write(scene, options)` writes ASCII, one solid for each part, or little-endian binary with
  one solid for all parts; binary drops the part names and the division into parts, and both are
  reported. Positions are rounded to single precision, and each rounded position is reported. Facet
  normals are the unit normals of the facets, or zero where they are not representable. Big-endian
  binary fails with `io.mesh.encoding_unsupported`.
- `ply::write(scene, options)` writes ASCII, binary little-endian or binary big-endian with one
  `vertex` element for all parts and one `face` element. Positions are `double`; normals are `float`
  `nx ny nz`; texture coordinates are `float` `s t`; colors are `uchar` `red green blue alpha`,
  rounded to 8 bits, and each value that changes is reported. An attribute that not every written
  part has is dropped. Part names and materials have no place in the format and are reported.

Numbers are written in the shortest form that reads back to the same value: plain decimal for
magnitudes from 0.0001 up to, not including, 10^15, and exponent form otherwise. Output depends
only on the scene and the options; a writer never writes a timestamp or an identifier.

### glTF reading

- `gltf::read(bytes, resolver, options)` takes the bytes of a glTF JSON file or of a GLB container.
  The `resolver` maps a URI, as the file writes it (percent-encoding is not decoded), to the bytes
  of the resource, or to `None`; the crate never opens a file. The GLB magic selects the container:
  the header version must be 2, the first chunk must be JSON, and the first binary chunk is the
  buffer that has no URI. Unknown and repeated chunks are skipped and reported. The nesting depth
  of the JSON is checked before it is parsed.
- Buffers come from the binary chunk, from `data:` URIs in base64 (decoded by a bounded decoder in
  the crate), or from the resolver. Decoded and resolved bytes count against
  `Limits::decompressed_bytes`. The decoder accepts padding only at the end of the data, and only
  as many `=` as the length of the data requires.
- Accessors read every component type (5120 to 5126) and element type (`SCALAR` to `MAT4`).
  `byteStride` may not be shorter than an element. `normalized` applies to integer components.
  Sparse accessors replace the listed elements; `min` and `max` are not read. Matrix layouts pad
  each column to four bytes. Matrix accessors are not read into geometry, and the mesh attributes
  must have the element types named below.
- Primitives in modes triangles, triangle strip and triangle fan become triangles. A strip's odd
  triangles swap their first two corners to keep one orientation; a fan keeps its first corner.
  Points, lines and line strips are skipped and reported. Attributes read: `POSITION` (required,
  `VEC3`), `NORMAL` (`VEC3`), `TEXCOORD_0` (`VEC2`) and `COLOR_0` (`VEC3`, with alpha 1, or
  `VEC4`), kept as the channels `Normal`, `Uv(0)` and `Color`. Other attributes are skipped and
  reported. Each primitive is a `MeshPart`; each glTF mesh is a `MeshGroup` that names its parts.
- Nodes keep their file order and their transforms. A node gives a matrix, or translation, rotation
  and scale, where a missing component takes its glTF default; giving both forms is an error. A node
  names a mesh group, a camera and a light, and lists its children. The roots are the nodes of the
  default scene (the scene named by `scene`, or the first one). A node reached twice, a cycle, or a
  node deeper than `Limits::nesting_depth` is an error. A node outside the default scene that no
  node names as a child is validated as a root of its own, but it is not a root of the scene; a
  cycle that nothing outside it reaches is an error. Nodes that name one mesh group share its
  parts; the parts are stored once. Every number stored as `f32`, such as a transform, camera,
  light or material value, must be finite after conversion to `f32`; `1e39` is refused.
- Materials keep the `pbrMetallicRoughness` factors, the base color texture as
  `ImageSource::Uri` or `ImageSource::BufferView` (images are not decoded), `alphaMode`,
  `alphaCutoff` and `doubleSided`. A material keeps its name when the name is present and unused;
  otherwise it is named `material-<index>`, with `#<n>` added when that name is taken. A value the
  file does not give stays absent. Other material textures and factors are skipped and reported.
- Cameras (perspective and orthographic) and `KHR_lights_punctual` lights (directional, point and
  spot) are plain data; a light with no color or intensity takes the extension's defaults.
- Extensions: `KHR_lights_punctual` is interpreted. Every other extension object of an element, and
  each `extras` value, is kept on that element as canonical JSON text (`Preserved`) and reported as
  preserved. An entry of `extensionsRequired` other than `KHR_lights_punctual` is an error.
- Limits: `record_count` counts every node, mesh, primitive, accessor, buffer view, material,
  camera and light; `array_length` bounds accessor counts and vertex and index counts;
  `input_bytes` bounds the file; `string_bytes` bounds each name and each URI given to the resolver
  (a `data:` URI is bounded by `decompressed_bytes` instead); `nesting_depth` bounds the JSON and
  the node hierarchy; `decompressed_bytes` bounds the decoded and resolved buffers and the primitive
  data. Each primitive is charged before any of its data is decoded: 24 bytes per vertex for the
  positions, 12 for normals, 8 for texture coordinates and 16 for colors (kept as `Vec4`), 4 bytes
  per index, 12 per triangle, and the lengths of the mesh group name and the material name. The
  charges of all primitives are added, so an accessor shared by many primitives counts for each of
  them. The limit that refuses is `decompressed_bytes`. A view or accessor is checked against its
  buffer before any element is read, so a declared count cannot drive an allocation. An accessor
  without a view is zero-filled up to `array_length`, and its zeros are charged the same way.

### glTF writing

- `gltf::write(scene, options)` writes three layouts. `Encoding::Ascii` writes JSON with the buffer
  embedded as a base64 data URI. `Encoding::Ascii` with `WriteOptions::buffer_name` writes JSON that
  refers to the buffer by that URI and returns the bytes in `WriteOutput::buffer`.
  `Encoding::BinaryLittleEndian` writes one GLB with the buffer in its binary chunk. Big-endian
  binary, and a buffer name with binary encoding, fail with `io.mesh.encoding_unsupported`. The
  output is deterministic: the asset is `{"version": "2.0"}`, and the writer writes no generator
  name and no time.
- A mesh group becomes a glTF mesh with one primitive for each part, and a group shared by several
  nodes is written once. A part that no group names is written as a mesh under a root node of its
  own, and a group that no node names gets a root node. Parts without triangles are skipped and
  reported.
- A primitive writes `POSITION` as `f32` `VEC3` with its minimum and maximum; `NORMAL`, `TEXCOORD_0`
  and `COLOR_0` as `f32` when the mesh has them; and `indices` as `u16` when the mesh has at most
  65 535 vertices, so that no index is 65 535, and as `u32` otherwise. Each buffer view starts on a
  four-byte boundary and is padded with zeros. A GLB pads its JSON chunk with spaces.
- Positions are rounded to single precision, and each value that changes is reported as
  approximated. Tangents, texture coordinate sets after the first, and user channels are dropped
  and reported.
- Materials write the PBR fields that are present, and the names. A base color texture with a URI
  is written as an image and a texture. A buffer view reference cannot be written, because the
  image bytes are not kept; it is dropped and reported. The OBJ and MTL fields (`Ka`, `Kd`, `Ks`,
  `d` and the texture maps) are dropped and reported.
- Cameras and lights are written from their fields. Preserved extension objects and extras are
  written back. `extensionsUsed` lists every extension the output contains.
- A reference to a missing mesh group, material, camera, light or child, a node reached twice or on
  a cycle, and a value that is not finite fail with `io.mesh.write_value_invalid`.
- Not written: quantized attributes, image bytes (images are referenced only), sparse accessors,
  morph targets, skins and animations (the reader skips them and reports them), and the run of an
  external glTF validator.

### Loss reports

| Reason | Outcome |
|---|---|
| `io.mesh.element_skipped` | `dropped` |
| `io.mesh.property_skipped` | `dropped` |
| `io.mesh.polygon_triangulated` | `approximated` |
| `io.mesh.attribute_dropped` | `dropped` |
| `io.mesh.attribute_incomplete` | `dropped` |
| `io.mesh.precision_reduced` | `approximated` |
| `io.mesh.material_inherited` | `approximated` |
| `io.mesh.extension_preserved` | `preserved` |
| `io.mesh.texture_dropped` | `dropped` |

The record kind of an item names the element, property, statement or attribute it concerns. The
argument `attribute` of the attribute items names the attribute in the words of the report.

### Error codes

| Code | Category | Meaning |
|---|---|---|
| `io.mesh.truncated` | `corrupt_data` | The input ends inside a line, record, list or declared element |
| `io.mesh.value_invalid` | `corrupt_data` | A value does not parse as its type, or is not finite |
| `io.mesh.index_out_of_range` | `corrupt_data` | A face refers to a vertex that does not exist |
| `io.mesh.face_invalid` | `corrupt_data` | A face has fewer than three corners |
| `io.mesh.structure_invalid` | `corrupt_data` | Statements, records or blocks are not arranged as the format requires |
| `io.mesh.header_invalid` | `corrupt_data` | The PLY header or the GLB header is malformed, or names an unknown format or version |
| `io.mesh.reference_invalid` | `corrupt_data` | A glTF index names no element, or a node is reached twice |
| `io.mesh.extension_unsupported` | `unsupported` | A glTF file requires an extension this reader does not support; the argument `extension` names it |
| `io.mesh.resource_unavailable` | `not_found` | A buffer stored outside the file was not supplied by the resolver; the argument `uri` names it |
| `io.mesh.text_invalid` | `corrupt_data` | Text of the file is not valid UTF-8 |
| `io.mesh.encoding_unsupported` | `unsupported` | The writer was asked for an encoding the format does not have |
| `io.mesh.write_value_invalid` | `invalid_input` | A value or name cannot be written in the format |

`io.limit_exceeded` is the limit code of the family defined in the DXF section above; its argument
`limit` names the field of the profile.

## IFC reading as implemented

`arc-io-ifc` is the first part of CORE-IO-014. It reads IFC2X3, IFC4 and IFC4X3 files, given as the
STEP physical file of ISO 10303-21 (clear text encoding) or as an IFC-ZIP archive holding one, into a
neutral entity model and typed views of the spatial structure, the element types, the property sets
and the quantity sets. It depends on `arc-base`, on `arc-io-common` for the ZIP archive reader (the
same-layer edge of the ADR-0001 amendment "Shared bounded ZIP and XML readers"), on `arc-mesh` for the
triangle meshes of the geometry evaluation (a lower-layer edge) and on `serde` for the loss report. Its
readers take byte buffers and never paths, and the crate builds for `wasm32-unknown-unknown`. The
geometry evaluation (CORE-IO-015) is described in [Geometry evaluation as implemented](#geometry-evaluation-as-implemented).
The first part of writing (CORE-IO-016) is described in [IFC writing as implemented](#ifc-writing-as-implemented).
The alignment part of geometry evaluation is described in [Alignments and linear placement as implemented](#alignments-and-linear-placement-as-implemented). Streaming (CORE-IO-017) is described in [Streaming read as implemented](#streaming-read-as-implemented). IDS (CORE-IO-018) is described in [IDS as implemented](#ids-as-implemented).

### Reading

- `read(bytes, options)` takes the bytes of a physical file or of an archive. Bytes that begin with the
  ZIP local header signature are an archive. It is opened with `arc-io-common` under the same limits,
  except that `decompressed_bytes` is lowered to the smaller of `decompressed_bytes` and `input_bytes`,
  so no entry inflates beyond the input bound. Directory entries are ignored. Entries that hold
  resource-fork or metadata data (a path with a `__MACOSX` component, or a base name that starts with
  `._`) are skipped and counted as `io.ifc.archive_entry_skipped`. The one remaining entry whose name
  ends in `.ifc` (compared in lower case) is read. An archive with no such entry fails with
  `io.ifc.archive_entry_missing`, and one with several fails with `io.ifc.archive_entry_ambiguous`.
  Any other bytes are read as a physical file.
- The physical file is `ISO-10303-21;`, the `HEADER;` section, one or more `DATA;` sections, and
  `END-ISO-10303-21;`. Between the header and the end, `ANCHOR`, `REFERENCE` and `SIGNATURE` sections
  may appear in any order; each is parsed, dropped as a whole and counted as `io.ifc.section_skipped`.
  A data section may carry a parenthesized parameter list (`DATA('x');`), which is parsed and not
  used. The instances of all data sections form one list with one name space, so a name repeated in
  two sections is refused. Section keywords are case-sensitive.
- A UTF-8 byte order mark before `ISO-10303-21;` is skipped and counted as `io.ifc.bytes_ignored`.
  After `END-ISO-10303-21;`, white space is ignored without a report, NUL and 0x1A bytes are ignored
  and counted as `io.ifc.bytes_ignored`, and any other byte (a comment included) is ignored and counted
  as `io.ifc.trailing_bytes`.
- White space (space, tab, carriage return, line feed) and comments `/* ... */` are accepted between
  any two tokens and not inside a string. An unterminated comment is truncation.
- Words (entity type names, identifiers and parameter type names) are a letter, then letters, digits or
  `_`. A word is at most 255 bytes; a longer one is `io.ifc.syntax`, and a word longer than
  `string_bytes` is a `string_bytes` limit error. `-` is not part of a word, except in the section names
  `ISO-10303-21` and `END-ISO-10303-21`. A user-defined word starts with `!`; the `!` is kept in the
  type name. Entity type names are stored in upper case.
- Header records are kept in file order (`FILE_DESCRIPTION`, `FILE_NAME`, `FILE_SCHEMA` and others);
  only the first identifier of `FILE_SCHEMA` is read, as the schema. An identifier with a suffix such as
  `_ADD2` or `_TC1` names the schema without it. Any other identifier is `Schema::Other`, with its
  identifier in upper case, and is read without a schema-specific reading.
- Instances are `#n=TYPE(parameters);` for a simple instance and `#n=(TYPE(parameters)TYPE(parameters));`
  for a complex instance, which keeps one record per part. A complex instance with no record, `#n=();`,
  is a syntax error. The instance name is a decimal number up to `u64::MAX`. Instance names are unique;
  a second instance with the same name is refused. Instances may refer to instances declared later;
  references are resolved after the data section is read.
- Parameters: an integer (a sign and digits; the value must fit `i64`); a real (a point is required, the
  sign and the digits before the point are optional, and an exponent `E` with a sign is allowed; the
  value must be finite; an exponent without a point is refused; a lowercase `e` is a syntax error); a
  string (below); an enumeration such as `.T.` (kept as written, without the dots); a binary literal
  (`"`, a digit from 0 to 3, hexadecimal digits, `"`; kept as written); a reference `#n`; `$` (omitted);
  `*` (derived); a typed parameter `TYPE(value)`, whose type name is stored in upper case; and a list
  `(...)`, which may be empty.
- Strings: `''` stands for one apostrophe; `\\` for one backslash; `\S\c` for the character `c` with its
  upper half set, in ISO 8859-1, and only while page `A` is selected; `\X\hh` for the character U+00hh,
  whatever page is selected; `\X2\...\X0\` holds UTF-16 code units in four hexadecimal digits each, and a
  surrogate pair is combined; `\X4\...\X0\` holds code points in eight hexadecimal digits each. Both
  `\X2\` and `\X4\` denote Unicode characters whatever page is selected. `\P?\` selects the ISO 8859
  page whose letter is given (`A` to `I`); pages other than `A` have no table, so `\S\` after one of them
  is refused. A decoded U+0000, from any form, is refused as a raw NUL is. Raw bytes are UTF-8, except
  that a byte that starts no well-formed UTF-8 sequence is read as ISO 8859-1 and counted
  (`io.ifc.text_latin1`). A raw tab, carriage return or line feed is kept and counted
  (`io.ifc.text_control_kept`). Any other raw control byte below 0x20 is refused.
- What is not read: the content of the header beyond `FILE_SCHEMA` is not interpreted. Reading does
  not check the parameter count or types of an entity against the schema; an entity keeps the values
  its file gives, whatever the schema says of them. The [conformance checker](#schema-aware-access-and-conformance)
  checks them, and the `WHERE` and global rules, on request.
- Memory estimate: the parser charges an estimate of the memory it allocates against `memory_bytes`:
  48 bytes per parameter, 64 bytes per record plus its type name, 120 bytes per instance (its span included), and the raw
  length of each string, binary literal, enumeration and type name. The constants are in
  `crates/arc-io-ifc/src/step.rs`. The estimate is kept on the file as `IfcFile::parsed_bytes`.

### The neutral model

`IfcFile` holds the schema, the header records and the instances in file order. `instance(name)` finds
an instance by name with a binary search over an index built once when the file is read, and
`instances_of(type)` iterates over the instances of a type through a second index, without a scan of
all instances per query. `Instance` holds its name and its records; `Record` holds its type name and its
parameters; `Parameter` is the enumeration of the parameter kinds above. `parsed_bytes()` is the memory
estimate of the parser.

### Round trip and editing

The parser records the byte span of every header record and every instance, from its first byte to
its `;`, and the offset of the `ENDSEC` that closes the last data section. `IfcFile` keeps one shared
copy of the physical file (for an IFC-ZIP archive, the inflated entry) and the spans as offsets into
it, part of the 120 bytes per instance of the parser's estimate; no instance holds a copy of its text.
`span(name)` returns the span of an unchanged instance and `source_text(name)` its bytes. Because
spans are offsets, the streaming reader (CORE-IO-017) keeps them into a seekable source instead
of a buffer.

`write_step(limits)` writes the file back. Every byte that no edit touched is copied from the source:
the header, white space, line breaks, comments between statements, skipped sections and the bytes
after `END-ISO-10303-21;`. A file read and written without edits is therefore identical to its source
byte for byte. Comments are not semantic in ISO 10303-21; they are kept where they lie between
statements and inside unchanged instances, and dropped inside an edited instance, which is written
whole in the canonical form of [Encoding and determinism](#encoding-and-determinism) on its own
span, a complex instance as `#n=(A(...)B(...));`. An edit thus changes only the lines of the edited
instances. A removed instance drops its text, the spaces after it and one line break. Added
instances are written one per line, in the order they were added, before the `ENDSEC` of the last
data section, with the line break the file uses there (`\r\n` or `\n`).

`header` is public and editable: `FILE_DESCRIPTION` (view definition and implementation level),
`FILE_NAME` and `FILE_SCHEMA` are kept as read. A header record that differs from the one read is
written in the canonical form in its place, records beyond those read follow the last one, and an
edited header must start with `FILE_DESCRIPTION`, `FILE_NAME` and `FILE_SCHEMA`, otherwise
`io.ifc.edit_value_invalid`. Editing `FILE_SCHEMA` does not change `schema`, which stays the one read.

The edit API keeps instance names: no edit renumbers, and `add(records)` returns a name above every
name the file has held, so a removed name is not reused. `replace(name, records)` keeps the name and
the place in the file; `set_attribute(name, record, index, value)` sets one parameter (record 0 of a
simple instance); `remove(name)` returns the removed instance. Every value is checked before it is
stored, so that the file stays writable: reals finite, texts without NUL, enumerations of letters,
digits and `_`, binaries of the reader's form, type names in upper case, nesting at most 64. No edit
leaves a dangling reference: a value that refers to an instance not in the file (other than the edited
instance itself) and the removal of an instance another instance still refers to are refused with
`io.ifc.edit_reference_dangling`; a missing instance, record or parameter is
`io.ifc.edit_target_missing`. References that were already dangling in the file read are kept as
read, but a replacement that carries one is refused. A removal scans every instance for references
and rebuilds the indexes, so it costs time in proportion to the file; the other edits update the
indexes in place.

`ifc_zip(entry_name, bytes)` packs a physical file as an IFC-ZIP archive of one deflated entry with
`arc_io_common::zip::write_archive`; the entry name must end in `.ifc` and not name metadata, so that
`read` finds it, or the call fails with `io.ifc.archive_entry_missing`.

The tests write every edge case of the clear text encoding back byte for byte (the minimal project in
each schema, CR LF line breaks, comments inside and between instances, a byte order mark, trailing
padding and garbage, a skipped section and a second data section with a complex instance, a file on
one line), check that one changed attribute changes one line, that every parameter kind is written
canonically and reads back equal, the name policy, every refusal, header edits and IFC-ZIP output.
Truncating each edge-case file at every byte and flipping random bytes of the project either fails
with an `io.*` error or reads a file that writes back byte for byte; the hostile-input tests also
rewrite the first instance canonically and read it back equal. With `ARC_IFC_ROUNDTRIP_DIR` set,
`tests/roundtrip.rs` round-trips every `.ifc` file under that directory, such as the output of
`ARC_IFC_DUMP` or a sample corpus outside the repository.

### Typed views

`IfcFile::typed_views(limits, cancel)` returns `TypedViews`: the spatial structure, the type
assignments, the property sets, the quantity sets and a loss report of the views.

- Sharing: each distinct instance is materialized once per `TypedViews`. Entities, properties and
  quantities are held in `Arc` values, and the spatial nodes, assignments and sets refer to them. A
  name listed many times costs one value and a loss count for the repeats.
- Lists: every list of related instance names is deduplicated while it is read; a repeated name in a
  list, or a repeated pair in a relationship, is dropped and counted once per relationship and reason as
  `io.ifc.duplicate_placement`.
- Budget: the views charge the bytes they allocate (copied strings, values, the fixed size of each
  struct and each shared reference) against `memory_bytes` minus `IfcFile::parsed_bytes()`, before the
  allocation. They count the entries they emit against `record_count`. A failure is `io.limit_exceeded`
  naming `memory_bytes` or `record_count`.
- Rooted attributes are read from the positions `GlobalId` (0), `Name` (2) and `Description` (3) of any
  entity that has them. A wrongly typed value is read as absent and counted as dropped.
- Spatial structure: `IfcProject`, `IfcSite`, `IfcBuilding`, `IfcBuildingStorey`, `IfcSpace`,
  `IfcSpatialZone`, `IfcFacility`, `IfcFacilityPart`, `IfcRoad`, `IfcBridge`, `IfcRailway` and
  `IfcMarineFacility`. The aggregation relationships `IfcRelAggregates` (`RelatingObject` 4,
  `RelatedObjects` 5) link spatial elements. A child whose parent or whose own type is not spatial is
  kept as a generic instance and counted as `io.ifc.not_mapped`; a name that is not in the file is
  counted as `io.ifc.target_missing`. The roots are the spatial elements that no spatial element
  aggregates, in file order, and the children are in the order of the relationships. The elements
  contained in a spatial structure come from `IfcRelContainedInSpatialStructure` (`RelatedElements` 4,
  `RelatingStructure` 5), in file order; a structure that is not spatial is `io.ifc.not_mapped`.
- A child placed a second time, under a second parent or through a repeated pair, is not placed again
  and is counted as `io.ifc.duplicate_placement`. A child on the path from its own root is a cycle, cut
  and counted as `io.ifc.cycle_cut`; a spatial element that no root reaches is cut the same way. The
  depth of the tree is bounded by `nesting_depth` of the profile and by 64 whatever the profile says,
  and a deeper tree fails with `io.limit_exceeded` naming `nesting_depth`.
- Element types: `IfcRelDefinesByType` (`RelatedObjects` 4, `RelatingType` 5) gives a type assignment for
  each element.
- Property sets: `IfcRelDefinesByProperties` (`RelatedObjects` 4, `RelatingPropertyDefinition` 5) assigns
  an `IfcPropertySet` (`HasProperties` 4) to objects. The definition may be one reference or the IFC4 form
  `IFCPROPERTYSETDEFINITIONSET((#a,#b))`, whose members are read as the definitions. A definition that is
  missing, or that is neither a property set nor an element quantity, is `io.ifc.target_missing`. The
  properties read are `IfcPropertySingleValue` (`NominalValue` 2, `Unit` 3), `IfcPropertyEnumeratedValue`
  (`EnumerationValues` 2, `EnumerationReference` 3), `IfcPropertyListValue` (`ListValues` 2, `Unit` 3) and
  `IfcPropertyBoundedValue` (`UpperBoundValue` 2, `LowerBoundValue` 3, `Unit` 4, `SetPointValue` 5), with
  `Name` 0 and `Description` 1 on each. `SetPointValue` exists in IFC4 and IFC4X3 only, so IFC2X3 gives no
  set point. A property of another type, and a complex property, are `io.ifc.not_mapped`; another kind
  of member is `io.ifc.target_missing`. A nominal value is kept with its wrapping type when the file wraps
  it (`IFCLABEL('x')`) and is a text, a real, an integer or an enumeration; `IFCBOOLEAN(.T.)` is the
  enumeration `T`. A unit is kept as the instance name of its unit. Any other value kind is dropped and
  counted.
- Quantity sets: `IfcElementQuantity` (`Quantities` 5) with `IfcQuantityLength`, `IfcQuantityArea`,
  `IfcQuantityVolume`, `IfcQuantityCount`, `IfcQuantityWeight` and `IfcQuantityTime`. Each quantity reads
  `Name` 0, `Description` 1, `Unit` 2, its value at 3 and `Formula` 4. `Formula` exists in IFC4 and
  IFC4X3 only, so IFC2X3 gives no formula. A count is an integer, the others are reals; a measure wrapper
  such as `IFCAREAMEASURE(12.5)` is read through. Another quantity type is `io.ifc.not_mapped`.
- Schemas: the views read every attribute by name through the
  [schema tables](#schema-aware-access-and-conformance) of the file's schema; the positions given above
  are those of the tables. An attribute the schema does not declare is absent: `Formula` and
  `SetPointValue` in IFC2X3. The description of a property is `Description` in IFC2X3 and IFC4 and
  `Specification` in IFC4X3. Without the tables, or for a schema or entity they do not declare, the
  positions above are used; a test checks each of them against the tables of all three schemas. The
  minimal project is tested in each schema identifier, with an IFC2X3 layout of its quantities and
  bounded value; the schema of a file is available as `IfcFile::schema`.
- A relationship member of the wrong kind drops that member only; the other members of the list are kept.
- Entity types the views do not read stay generic instances and are not part of the views.

### Import views

`TypedViews::import` (`ImportViews`) is the neutral model an importer maps to its own: it holds no
product mapping. It is built from the schema tables by attribute name, so IFC2X3, IFC4 and IFC4X3 share
one code path; without the tables of the file's schema (`IfcFile::tables` is `None`) it is empty and
the coverage lists every instance as not read; through the IFC4X3 fallback the records that are not
mapped are not read and are reported. It shares the budget, the cancellation checks and the
inverse index (`IfcFile::inverse_index`) with the views above.

- Objects: `ImportViews::objects` holds an `ObjectView` for every `IfcObjectDefinition` that is not a
  group, in ascending instance name (`ImportViews::object(instance)`), with `ObjectKind` product,
  type or other. An object has `GlobalId`, `Name`, `Description`, `ObjectType` (`ElementType` of a type
  object), `Tag`, `PredefinedType` and the effective predefined type: the type object's value wins, as
  the type defines it, unless the type says `NOTDEFINED` (or `USERDEFINED` without an `ElementType`), in
  which case the occurrence's own value stays; `user_defined_type` names the kind of an effective
  `USERDEFINED`. The type object is the `IfcRelDefinesByType` target, the container the
  `IfcRelContainedInSpatialStructure` structure, `aggregate_parent` and `parts` come from
  `IfcRelAggregates` for every object and `nest_parent` and `nested` from `IfcRelNests`. Spatial
  elements are the `IfcSpatialElement` (IFC2X3: `IfcSpatialStructureElement`) subtypes of the schema, so
  the parts of the IFC4X3 facilities are in the spatial tree.
- Placements: `placement` is the world transform of `ObjectPlacement` (row-major 4x4, translation in
  meters). An `IfcLocalPlacement` chain is walked iteratively, bounded by the nesting limit, with every
  result kept for the chains that share a parent. A chain that meets `IfcGridPlacement` or
  `IfcLinearPlacement` stops there with `PlacementState::NotResolved` naming the entity (reported as
  `io.ifc.not_mapped`); a repeated placement or a chain deeper than the limit is `Cut`
  (`io.ifc.cycle_cut`). Storeys, buildings and sites give `elevation` in meters; a site gives
  `latitude_longitude` in decimal degrees.
- Sets: property and quantity sets are merged with those of the type object by set name and then by
  property name; the occurrence's value wins (`Origin::Occurrence`, `Origin::Type` for what is
  inherited). The sets of a type object are those of `HasPropertySets`. A set is built once and its
  properties are shared.
- Units: `UnitSystem` holds the project's unit assignment (`IfcSIUnit` with prefix, `IfcConversionBasedUnit`
  with or without offset, `IfcDerivedUnit` as the product of its elements' factors to the power of their
  exponents, `IfcMonetaryUnit`) with the factor of each to the SI base unit of its type (meter, kilogram,
  second, radian); `GRAM` is 0.001. An SI prefix scales the unit once. A conversion that refers to itself,
  or whose factor is not positive, has no factor. `length_to_meters` is applied to every length the views
  report; without a length unit meters are assumed (`io.ifc.unit_assumed`). A property or quantity value
  stays as the file states it; `ResolvedProperty::scale_to_si` and `ResolvedQuantity::si_value` carry the
  conversion with the unit that applies, the explicit one or else the project's unit of the measure's
  type (`IFCLENGTHMEASURE` is `LENGTHUNIT`). A unit with an offset, such as a temperature scale, has
  no factor for values.
- Materials: `IfcRelAssociatesMaterial` gives `IfcMaterial`, `IfcMaterialList`, a layer set with its
  usage (direction, sense, offset, reference extent) and the layers' thicknesses in meters, a profile
  set with its usage, or a constituent set. An object without a material takes the type's
  (`Origin::Type`). A material's surface styles come from its `IfcMaterialDefinitionRepresentation`.
- Styles: the `IfcStyledItem`s of a product's representation items, followed through `IfcMappedItem` to
  three levels, give surface style colors and transparency. Styles on deeper items stay unread.
- Representations: `bodies` holds the items of a product's own representations that are not mapped
  items, and `mapped` its `IfcMappedItem`s. A mapped item gives its `IfcRepresentationMap`, the
  `IfcTypeProduct` whose `RepresentationMaps` lists the map (`type_object`) and a `transform` from the
  map's coordinates to the product's placement: `MappingTarget` composed with `MappingOrigin`, translation
  in meters, with the axes orthogonalized as the geometry evaluator does; `None` when it is not
  evaluable. A type object gives its maps in `representation_maps`. The geometry itself is evaluated by
  `IfcFile::geometry`; the bodies are not read here.
- Classification: `IfcRelAssociatesClassification` gives references with identification (`ItemReference`
  in IFC2X3), name, location and the system found through `ReferencedSource`. A reference of the type is
  inherited unless the occurrence has one of the same system.
- Openings and fills: `IfcRelVoidsElement` and `IfcRelFillsElement` give `openings` and `voids` and
  `filled_by` and `fills`.
- Connections and boundaries: `IfcRelConnectsElements` and its subtypes give `Connection` entries with
  the connection types of a path connection and the realizing elements; `IfcRelSpaceBoundary` and its
  first and second level subtypes give `SpaceBoundary` entries with level, parent and corresponding
  boundary. Objects refer to them by index.
- Groups: `IfcRelAssignsToGroup` gives `GroupView` entries (groups, systems and zones) with their
  members, and `groups` on each member.
- Georeferencing: `IfcMapConversion` and its `IfcProjectedCRS` (IFC4 and IFC4X3); in IFC2X3, or when no
  map conversion exists, the `ePSet_MapConversion` and `ePSet_ProjectedCRS` property sets of the project
  or a site. Values are in the units of the map, `map_unit_to_meters` converts them.
- Owner history: `OwnerHistory` of each object, with state, change action, dates and the names of the
  user, the organization and the application.
- Coverage: `ImportViews::coverage` lists every entity class of the file (a complex instance under its
  part names joined by `+`) with the instances read completely (`interpreted`), read in part
  (`partial`, with a loss item for what was unusable) and not read (`preserved`: kept in the file
  model, written back unchanged by `IfcFile::write_step`). The three add up to `total`. Geometry items
  are read by `IfcFile::geometry`, not by these views, and so count as `preserved` here.
- Bounds: every list is deduplicated, every chain (placements, units, classification sources, mapped
  representations) is bounded and cycle-checked, and the objects' copies of shared sets, materials and
  styles are charged against `memory_bytes`. The inverse index is charged against the same budget.

The oracle comparison of these views with IfcOpenShell is `tools/ifc-oracle/views_compare.py` (see
`tools/ifc-oracle/README.md`).

### Loss reports

`read` returns a loss report of the read; `typed_views` returns a loss report of the views. Both are
`LossReport` values in the form of `schemas/loss-report.schema.json`. Items are aggregated per reason and
record kind, and the number of distinct items is capped (the overflow is one item per reason, with exact
counts). The read reports every record of an entity type that the views do not read
(`io.ifc.entity_preserved`), every reference to an instance that is not in the file
(`io.ifc.reference_unresolved`), a schema the reader does not know (`io.ifc.schema_unrecognized`), and the
leniency and skipping rules of the reading section. The views report values of the wrong kind
(`io.ifc.value_unexpected`), placements and members they do not use, and cut relationships. This unit
reports no mapped records, so the `mapped` count is zero.

| Reason | Outcome |
|---|---|
| `io.ifc.entity_preserved` | `preserved` |
| `io.ifc.reference_unresolved` | `preserved` |
| `io.ifc.schema_unrecognized` | `preserved` |
| `io.ifc.schema_fallback` | `approximated` |
| `io.ifc.fallback_entity_unmapped` | `preserved` |
| `io.ifc.fallback_attribute_count` | `preserved` |
| `io.ifc.fallback_attribute_appended` | `approximated` |
| `io.ifc.fallback_value_shape` | `preserved` |
| `io.ifc.value_unexpected` | `dropped` |
| `io.ifc.cycle_cut` | `dropped` |
| `io.ifc.duplicate_placement` | `dropped` |
| `io.ifc.target_missing` | `dropped` |
| `io.ifc.not_mapped` | `preserved` |
| `io.ifc.section_skipped` | `dropped` |
| `io.ifc.archive_entry_skipped` | `dropped` |
| `io.ifc.text_latin1` | `approximated` |
| `io.ifc.text_control_kept` | `preserved` |
| `io.ifc.bytes_ignored` | `dropped` |
| `io.ifc.trailing_bytes` | `dropped` |
| `io.ifc.geometry_not_evaluated` | `dropped` |
| `io.ifc.geometry_degenerate` | `dropped` |
| `io.ifc.index_invalid` | `dropped` |
| `io.ifc.opening_not_subtracted` | `approximated` |
| `io.ifc.unit_assumed` | `approximated` |
| `io.ifc.geometry_approximated` | `approximated` |
| `io.ifc.not_written` | `dropped` |
| `io.ifc.write_attribute_unrepresentable` | `dropped` |
| `io.ifc.write_value_unrepresentable` | `approximated` |
| `io.ifc.write_entity_unrepresentable` | `dropped` |
| `io.ifc.write_default_supplied` | `approximated` |
| `io.ifc.write_set_renamed` | `approximated` |
| `io.ifc.write_self_check_skipped` | `failed` |

### Limits

Every limit of the profile is checked before the element it bounds is stored, and a failure names the
limit in the argument `limit` of `io.limit_exceeded`.

| Limit | Enforced on |
|---|---|
| `input_bytes` | The input, before any parsing; each buffer of an archive entry is the same input, and no archive entry inflates beyond it |
| `decompressed_bytes`, `decompression_ratio` | The archive entry, through `arc-io-common` |
| `record_count` | Instances of the data section; the entries the views emit |
| `array_length` | Parameters of a record, elements of a list, records of a complex instance, header records |
| `nesting_depth` | Open parentheses (lists and typed parameters), and the depth of the spatial tree; at most 64 whatever the profile |
| `string_bytes` | The raw content of a string, a binary literal, an enumeration and a word |
| `memory_bytes` | The parser's estimate of its allocations, then the bytes the views copy, from the share the parser left; `None` leaves the budget to the caller and nothing is checked |
| `wall_clock_seconds` | The time between the start of the read and a check every 1024 parser steps, through the injected clock; `None` is unlimited |

### Cancellation and time

Cancellation is checked before each instance and each list element of the parser, after parsing and
before the file is built, before each instance of the loss report, before each instance and each node of
the views; a cancelled read returns `base.cancelled`.

`ReadOptions::clock` supplies the monotonic time for the wall-clock limit (`Clock`, milliseconds from an
origin of the source's choosing). The default is `SystemClock`, whose origin is its creation. On
`wasm32-unknown-unknown` there is no default clock, because the system clock is not available there, so
the wall-clock limit is not enforced unless the caller supplies a clock. The views do not check time.

### Geometry evaluation as implemented

`IfcFile::geometry(limits, cancel)` evaluates the geometry of the products of the file;
`IfcFile::geometry_with_tolerance` takes the `arc_base::Tolerance` to use, and `geometry` uses
`Tolerance::DEFAULT`. `IfcFile::geometry_with_options` adds `GeometryOptions` (`subtract_openings`,
true by default). The output is a `Geometry`: the items, the units and a loss report of the
evaluation. The representation items that are not listed below are not evaluated and are reported.

- Products: an instance whose sixth attribute `Representation` (position 6) refers to an
  `IfcProductDefinitionShape`. Its `ObjectPlacement` (position 5) is the placement; an omitted
  placement is the identity. The representations are the `Representations` (position 2) of the
  shape, each read once, and the items of a representation are its `Items` (position 3), each
  evaluated once. The representation identifier and type (positions 1 and 2) are kept as text: the
  items of one representation share them (`Arc<str>`), and each is charged once per representation.
  A representation whose type is not `IfcShapeRepresentation` (a topology representation, for
  example) is not evaluated: it is reported as `io.ifc.geometry_not_evaluated` with its type as the
  record kind, and nothing is emitted for it. The representation context and its world coordinate
  system are not read: the coordinates of a representation are world coordinates.
- Output: a `GeometryItem` per evaluated piece of a representation item, with `product` and `item`
  (the instance names of the product and of the representation item, or of the product's mapped item
  for an item of a mapped representation), `representation_identifier`, `representation_type`, `shape`
  and `transform`. The `shape` is `Shape::Mesh` (a `TriMesh` whose counterclockwise triangles face
  outward for a closed solid) or `Shape::Polylines` (polylines of at least two points). The
  `transform` maps shape coordinates to world coordinates. The shape and the transform are in meters;
  a point in world coordinates is `transform * point`. A transform may be a reflection, which
  `GeometryItem::world_mesh(limits)` applies while reversing the winding of the triangles; that method
  returns `None` for polylines. Items are in product order, then in the order of the representations
  and of their items.
- Units: the unit assignment of the project (`IfcProject` attribute `UnitsInContext`, position 8), or
  else the first `IfcUnitAssignment` of the file. Length units are `IfcSIUnit` with `LENGTHUNIT`,
  `METRE` and an optional prefix, and `IfcConversionBasedUnit` whose `ConversionFactor` is an
  `IfcMeasureWithUnit` referring to an `IfcSIUnit`; its value times the factor of that unit is the
  length unit. A factor that is zero, negative or not finite makes the unit unusable and it is ignored.
  Plane angle units (`RADIAN`, or a conversion-based unit such as a degree) give
  `Units::radians_per_angle_unit`; no evaluated item reads an angle. Each length read (point
  coordinates, placement locations, profile dimensions, radii, depths) is multiplied by the length unit
  in meters, and a product that is not finite after the multiplication skips its item. With no usable
  length unit, meters and radians are assumed and reported once as `io.ifc.unit_assumed`;
  `Units::length_assumed` is then `true`.
- Placement: `IfcAxis2Placement3D` (`Location` 0, `Axis` 1, `RefDirection` 2) and `IfcAxis2Placement2D`
  (`Location` 0, `RefDirection` 1, placed in the plane `z = 0`). An absent axis is (0, 0, 1). An absent
  reference direction is the first of (1, 0, 0) and (0, 1, 0) that is not parallel to the axis. The
  reference direction is orthogonalized against the axis, and the second axis is the cross product of
  the axis and the reference direction. A zero or parallel direction skips the item. `IfcLocalPlacement`
  (`PlacementRelTo` 0, `RelativePlacement` 1, an `IfcAxis2Placement3D` or an `IfcAxis2Placement2D`) is
  composed from the top of the chain down. The chain is walked iteratively with a visited set and the
  depth bound; a repeated placement is cut and reported as `io.ifc.cycle_cut` with the record kind
  `IFCLOCALPLACEMENT`. Another placement kind, such as `IfcGridPlacement`, is not evaluated and skips
  the product's items.
- Evaluated representation items, with the attribute positions of IFC2X3, IFC4 and IFC4X3:

| Item | Output | Notes |
|---|---|---|
| `IfcExtrudedAreaSolid` (`SweptArea` 0, `Position` 1, `ExtrudedDirection` 2, `Depth` 3) | mesh | Caps and sides. The direction is normalized and may be skew to the profile plane. A depth that is not positive, and a direction parallel to the profile plane, skip the item. |
| Parameterized profiles: rectangle, rounded rectangle, rectangle hollow, circle, circle hollow, ellipse, I, L, T, U, C, Z, asymmetric I, trapezium | loops | Attributes are read by name through the schema tables, so each schema's layout reads as declared. See Profiles below. |
| `IfcArbitraryClosedProfileDef` (`OuterCurve` 2) | loop | The curve is any curve of the curve rows. |
| `IfcArbitraryProfileDefWithVoids` (`OuterCurve` 2, `InnerCurves` 3) | loops | Holes are bridged to the outer loop. |
| `IfcCompositeProfileDef`, `IfcDerivedProfileDef`, `IfcMirroredProfileDef`, `IfcCenterLineProfileDef` | loops | See Profiles below. |
| `IfcPolyline`, `IfcIndexedPolyCurve` (line and arc segments), `IfcCircle`, `IfcEllipse`, `IfcTrimmedCurve` (on a line, circle or ellipse), `IfcCompositeCurve` | loop, or polyline as a representation item | In 2D or 3D. See Curves below. |
| `IfcExtrudedAreaSolidTapered` (`EndSweptArea` 4) | mesh | The end profile must have the loops of the start profile with equal point counts. |
| `IfcRevolvedAreaSolid` (`SweptArea` 0, `Position` 1, `Axis` 2, `Angle` 3) and `IfcRevolvedAreaSolidTapered` (`EndSweptArea` 4) | mesh | See Swept solids below. |
| `IfcSweptDiskSolid`, `IfcSweptDiskSolidPolygonal`, `IfcSurfaceCurveSweptAreaSolid`, `IfcFixedReferenceSweptAreaSolid` | mesh | See Swept solids below. |
| `IfcBooleanResult`, `IfcBooleanClippingResult` | mesh | A half space or a solid as the second operand. See Booleans below. |
| `IfcBlock`, `IfcRectangularPyramid`, `IfcRightCircularCone`, `IfcRightCircularCylinder`, `IfcSphere`, `IfcCsgSolid` | mesh | Built in the frame of `Position` (0); an `IfcCsgSolid` is its `TreeRootExpression`. See `geometry/csg.rs`. |
| `IfcBSplineCurveWithKnots`, `IfcRationalBSplineCurveWithKnots` | polyline | De Boor on homogeneous coordinates, bisected at the chord tolerance per knot span. |
| `IfcBSplineSurfaceWithKnots`, `IfcRationalBSplineSurfaceWithKnots` | open mesh | A grid per knot span, refined at the chord tolerance. |
| `IfcOffsetCurve2D`, `IfcOffsetCurve3D`, `IfcOffsetCurveByDistances` (IFC4X3) | polyline | The mitered offset of the basis polyline. See `geometry/offset.rs`. |
| `IfcGeometricSet`, `IfcGeometricCurveSet`, `IfcCartesianPoint` | polylines | Curves and points, never bodies; a point is a polyline of two equal points. |
| `IfcAdvancedBrep`, `IfcAdvancedBrepWithVoids` | mesh | Advanced faces on planes, quadrics, swept surfaces and B-spline surfaces, trimmed by their edge loops. See Advanced B-reps below. |
| `IfcSectionedSpine`, `IfcSectionedSolidHorizontal` (IFC4X3) | mesh | Lofts of cross sections. See `geometry/sectioned.rs`. |
| `IfcTriangulatedFaceSet` (`Coordinates` 0, `CoordIndex` 3, `PnIndex` 4) | mesh | `Coordinates` is an `IfcCartesianPointList3D`. |
| `IfcPolygonalFaceSet` (`Coordinates` 0, `Faces` 2, `PnIndex` 3) with `IfcIndexedPolygonalFace` (`CoordIndex` 0) and `IfcIndexedPolygonalFaceWithVoids` (`InnerCoordIndices` 1) | mesh | Each face is triangulated in its plane. |
| `IfcFacetedBrep` (`Outer` 0), `IfcFacetedBrepWithVoids` (`Voids` 1) | mesh | The outer `IfcClosedShell` (`CfsFaces` 0). The faces of the void shells are added as they are, wound outward from the material. |
| `IfcFaceBasedSurfaceModel` (`FbsmFaces` 0) and `IfcShellBasedSurfaceModel` (`SbsmBoundary` 0) | mesh | The shells and connected face sets are `IfcClosedShell`, `IfcOpenShell` or `IfcConnectedFaceSet`. |
| `IfcFace` (`Bounds` 0), `IfcFaceOuterBound` and `IfcFaceBound` (`Bound` 0, `Orientation` 1), `IfcPolyLoop` (`Polygon` 0) | part of a mesh | The outer bound is the first `IfcFaceOuterBound`, or else the first bound. `Orientation` `.F.` reverses the loop. Any other loop type is not evaluated. |
| `IfcMappedItem` (`MappingSource` 0, `MappingTarget` 1) | the pieces of the mapped representation | `IfcRepresentationMap` (`MappingOrigin` 0, `MappedRepresentation` 1). `MappingTarget` is an `IfcCartesianTransformationOperator3D` or its `...3DnonUniform` form (`Scale` 3, `Scale2` 5, `Scale3` 6, which default to `Scale`). The map's items are composed with `MappingTarget * MappingOrigin`. |
| `IfcPolyline` (`Points` 0) and `IfcIndexedPolyCurve` (`Points` 0, `Segments` 1) as representation items | polylines | Two or three coordinates per point; a two-dimensional point is at `z = 0`. Line segments only. |

- Cartesian transformation operators (`MappingTarget` of an `IfcMappedItem`): the third axis is `Axis3`
  (default (0, 0, 1)), normalized. The first axis is `Axis1` (default (1, 0, 0)) made orthogonal to the
  third and normalized. The second is `Axis2` (default: the third crossed with the first) made
  orthogonal to the third and to the first and normalized, so the basis has no shear. A given axis
  that is parallel to an axis it must be orthogonal to is replaced by a perpendicular direction (the
  projection of (1, 0, 0), or else of (0, 1, 0)), and the mapped item is reported as
  `io.ifc.geometry_approximated` with the record kind `IFCMAPPEDITEM`. A `Scale`, `Scale2` or `Scale3`
  that is not positive skips the item as `io.ifc.geometry_degenerate`; a mirror is expressed through
  the axes, not through a negative scale.
- Profiles: the shapes have their origin at the center of their bounding box, `Depth` along y. I has equal
  flanges; T has its flange at the top; U and C open toward +x with the web at -x; Z has its top flange
  toward -x and its bottom flange toward +x and measures `FlangeWidth` from the center line of the web to the
  tip; L has its vertical leg at -x and its horizontal leg at the bottom; the trapezium has its bottom edge
  centered and its top edge starting `TopXOffset` from the bottom edge's left end. Each fillet and edge
  radius the shape declares rounds the corner as a tangent arc (a radius larger than half of an adjacent
  edge is reduced and reported as `io.ifc.geometry_approximated`); a flange, leg or web slope is not
  applied and a slope that is not zero is reported the same way. A composite profile is the parts of its
  profiles side by side (overlapping profiles give overlapping solids). A derived profile applies its 2D
  operator (`Axis1`, `Axis2`, `LocalOrigin`, `Scale`, `Scale2`) to the parent; a mirrored profile negates x.
  A center line profile is the strip of `Thickness` around a polyline, mitered at the corners.
- Curves: arcs of an `IfcIndexedPolyCurve` (`IfcArcIndex`: start, a point on the arc, end) are the circle
  through the three points, in 2D or 3D. A trimmed curve takes each trim as a parameter value (a length in
  units of the vector on a line, an angle in the plane angle unit on a circle or ellipse) or a cartesian
  point; `MasterRepresentation` `.CARTESIAN.` takes the point and any other value the parameter when both
  are given. `SenseAgreement` `.T.` runs with increasing parameter from `Trim1` to `Trim2`, `.F.` against it.
  A composite curve joins its parent curves, reversing those with `SameSense` `.F.`. Arcs and conics are
  discretized with the chord tolerance: the segment count of an arc of sweep `s` is
  `ceil(s / (2 acos(1 - c / r)))` (at least one segment per 120 degrees, at most 512 per turn; an ellipse uses
  its larger semi-axis as `r`).
- Swept solids: a revolved solid turns the profile about `Axis` (an `IfcAxis1Placement` in the coordinates
  of `Position`) in steps that keep the chord deviation of the outermost point within the chord tolerance;
  a magnitude of a full turn or more has no end caps and a profile point on the axis is one vertex. A
  swept disk (hollow with `InnerRadius`) and the two directrix sweeps are swept along the directrix
  polyline with each interior vertex mitered (the section lies in the bisecting plane), so the volume is the
  section area times the directrix length. A turn of more than about 154 degrees at a vertex is not evaluated. `StartParam` and `EndParam`
  limit the directrix to the part between them, in the parameter of the curve: the index of a polyline point, an
  angle on a circle, an ellipse or a trimmed circle (in the plane angle unit of the file), the basis parameter
  on a trimmed line, the knot parameter of a B-spline curve; another curve with parameters is not evaluated.
  The tapered revolution moves each profile point linearly from its start to its end position over the turn
  and requires the loops and point counts of the two profiles to match. The profile of a directrix sweep is placed with its plane
  perpendicular to the first segment; the reference surface and the fixed reference direction are not read.
- Booleans: the operator is `.DIFFERENCE.`, `.INTERSECTION.` or `.UNION.`, the first operand is any item and
  the second is an `IfcHalfSpaceSolid` or `IfcPolygonalBoundedHalfSpace` on an `IfcPlane`, or any evaluated solid
  (an extrusion, a CSG primitive, a B-rep, a sweep, another boolean). A half space is the side opposite the
  plane normal when `AgreementFlag` is `.T.` and the side of the normal when `.F.`. The triangles are cut
  exactly by the plane (vertices within the linear tolerance are on it) and the section is closed by a cap
  triangulated in the plane, holes included; a result that keeps nothing emits nothing. A polygonal
  boundary is applied as the whole half space when it is convex and every point of the removed part lies
  inside it. A solid second operand is combined with the first by `arc_mesh::boolean::boolean` (see the
  specification of `arc-mesh`) in the coordinates of the representation, piece by piece, at most
  100,000 triangles in both operands. An operand that is not a closed oriented mesh (an open surface
  model, a shell wound inward), a result that cannot be closed at the tolerance, a half space that is
  not on a plane, a boundary that clips the solid and an unknown operator leave the first operand
  unchanged and are reported as `io.ifc.geometry_approximated` with the record kind of the boolean.
- Openings: with `subtract_openings` (the default) the bodies of the opening elements of an element
  (`IfcRelVoidsElement`) are subtracted from its body. When each body item of the element is an untapered
  `IfcExtrudedAreaSolid` of one profile part and the opening body is an `IfcExtrudedAreaSolid` whose
  direction is perpendicular to its profile, the exact subtraction of
  `arc_geom::Polyhedron::subtract_prism` is used; a rectangular body that it refuses along its extrusion
  axis is tried along its two other axes, which handles a window body extruded along the height that passes
  through the thickness of the wall. A prism that starts or ends on a face of the solid, and spans the solid,
  is extended past it by a millimeter. A round edge is the inscribed polygon of the chord tolerance. Every
  other pair (an element body that is not an extrusion, an opening body of any other kind of solid or
  several of them, a prism that is refused along every axis) is done by the mesh boolean on the meshes of
  both in world coordinates (the opening bodies are the `Body` items of the opening element); the item is then
  in world coordinates with the identity transform. An opening that neither path subtracts (its body is not a
  solid or not a closed one, or the result cannot be closed) is reported as `io.ifc.opening_not_subtracted`
  with the record kind `IFCRELVOIDSELEMENT` and the opening as source; an opening that does not meet the
  solid is skipped without a report. Without the option the report holds one `io.ifc.opening_not_subtracted`
  item whose count is the number of relationships and the elements are emitted solid.
- Advanced B-reps: the faces are `IfcAdvancedFace`s (and plain `IfcFace`s) of the closed shell and, with voids,
  of the void shells; see `geometry/advanced.rs`. The edges of a loop are sampled once per edge curve with
  the chord tolerance from the start to the end vertex in the sense of the edge, so faces share the points of
  an edge. A planar face is triangulated in its plane; a face on another surface is mapped into the
  parameter space of the surface and triangulated there with a constrained Delaunay triangulation
  with interior points where flat triangles would leave the surface by more than the chord tolerance. A loop
  that winds once around a periodic parameter is closed by the seam of the period (two such loops) or by the
  pole of a sphere or the apex of a cone (one such loop); the points of a seam and of the loops are shared by
  the two sides. A face that cannot be evaluated skips the item.
- Sectioned solids: sections must have equal loop and point counts; `geometry/sectioned.rs` states the
  placement of each section. `IfcSectionedSolidHorizontal` is reported as approximated because the default
  orientation of its profile is an interpretation.

- Not evaluated: every other representation item, profile, curve, loop, shell or placement kind. Each
  is reported as `io.ifc.geometry_not_evaluated` with the record kind of the entity, one item per kind
  with its count, and nothing is emitted for it. This covers the coverage table's "not evaluated" rows.
  An item is emitted as a whole or not at all: a shell with a face that cannot be evaluated is not
  emitted, except a face of a faceted B-rep whose outer loop has no area (its area is at most the linear
  tolerance times its extent): that face is left out, reported as `io.ifc.geometry_degenerate` with the record
  kind `IFCFACE`, and the item is reported as `io.ifc.geometry_approximated`.
- Skips: an attribute of the wrong type skips its item and is reported as `io.ifc.value_unexpected`. An
  index outside its list, or a value that is not an index, is `io.ifc.index_invalid`. A degenerate item
  (zero or negative depth, a loop with zero area, a zero direction, a scale that is not positive, a
  region whose holes are not valid, or a result that is not finite) is `io.ifc.geometry_degenerate`. A
  mapped item whose representation reaches the same mapped item again is cut and reported as
  `io.ifc.cycle_cut` with the record kind `IFCMAPPEDITEM`. Each reason is reported once per record kind
  with its count.
- Repeats: a list where order and multiplicity are the geometry keeps its repeats: the points of an
  `IfcPolyline` and of an `IfcPolyLoop`, the point indices of a face and the bounds of an `IfcFace`. A
  polyline keeps a point that comes back, so `(p1, p2, p1, p3)` has four points. A closing repeat of a
  loop (its last point the same instance as its first) is dropped. The segments of an
  `IfcIndexedPolyCurve` drop only a repeated join point. A face loop may reuse a point instance, as a
  face with a keyhole does. The other lists are read once, in the order of first occurrence: the
  representation items of a representation (a representation item listed twice is evaluated once and
  its repeat is counted as `io.ifc.duplicate_placement`), the representations of a product, the faces of
  a face set or shell, the shells of a model and the inner curves of a profile. Those lists drop their
  repeats without a report.
- Shared geometry: the pieces of a representation item are computed once per file and cached by the
  item's instance name. A mapped item does not copy the pieces of its representation: each piece keeps
  its `Arc<Shape>` and receives the transform composed from the mapping. Products that map one
  representation hold the same `Arc`, and the vertices are stored once. The alternative, a copy of the
  mesh with the transform applied for each use, multiplies the stored geometry by the number of uses.
  An item whose evaluation cut a mapping cycle is not cached: its pieces depend on the items being
  evaluated around it, so a later reference evaluates it again.
- Decisions: planar polygons (profiles and faces) are triangulated by an ear-clipping triangulation with
  hole bridging, implemented in the crate. The flattening triangulation of `arc-geom` was not used,
  because it drops every segment no longer than the chord tolerance; two faces that share such an edge
  could then keep different vertices and the shell would open. The triangulation keeps the input
  vertices, and every loop point is a corner of some triangle. Before bridging, a region is refused
  unless every hole vertex is strictly inside the outer loop and in no other hole, and no edge of one
  loop touches an edge of another loop; the edge test is quadratic in the number of points. The holes
  are bridged to the outer loop in order of decreasing maximum x, each from its rightmost vertex. The
  output is checked: a ring of `n` points gives `n - 2` triangles, each counterclockwise. A loop that
  crosses itself is not detected. Collinear points are kept in faces, so that a neighbouring face that
  keeps the same point meets it; the profiles of extrusions drop them, and their caps and sides use the
  same prepared ring. Vertices of face sets are welded by their coordinates (the bit pattern, with the
  sign of zero normalized). A face that is not planar within the linear tolerance is triangulated in the
  projection onto the mean plane of its outer loop, with the original vertices, and reported as
  `io.ifc.geometry_approximated`.

#### Coverage of the representation items

Every subtype of `IfcRepresentationItem` in IFC4 and IFC4X3 by support: *supported* (evaluated as
defined), *approximated* (evaluated with a stated approximation: a discretization at the chord
tolerance, or the stated simplification) and *not evaluated* (reported as
`io.ifc.geometry_not_evaluated`). *Abstract* kinds have no instances; their subtypes are listed.
A kind that is only a part of another item (a placement, a loop, a face surface) is listed with the
item it serves; it is not emitted by itself. Counts: 49 supported, 37 approximated, 42 not evaluated
and 26 abstract of the 155 kinds.

| Kind | Schemas | Support | Notes |
|---|---|---|---|
| `IfcAdvancedBrep` | IFC4, IFC4X3 | approximated | chord tolerance; faces on plane, cylinder, cone, sphere, torus, linear extrusion, revolution and B-spline surfaces |
| `IfcAdvancedBrepWithVoids` | IFC4, IFC4X3 | approximated | chord tolerance; faces on plane, cylinder, cone, sphere, torus, linear extrusion, revolution and B-spline surfaces |
| `IfcAdvancedFace` | IFC4, IFC4X3 | supported | part of an advanced face |
| `IfcAnnotationFillArea` | IFC4, IFC4X3 | not evaluated |  |
| `IfcAxis1Placement` | IFC4, IFC4X3 | supported | parameter of other items |
| `IfcAxis2Placement2D` | IFC4, IFC4X3 | supported | parameter of other items |
| `IfcAxis2Placement3D` | IFC4, IFC4X3 | supported | parameter of other items |
| `IfcAxis2PlacementLinear` | IFC4X3 | supported | placement of a section of a horizontal sectioned solid |
| `IfcBSplineCurve` | IFC4, IFC4X3 | abstract | see the subtypes |
| `IfcBSplineCurveWithKnots` | IFC4, IFC4X3 | approximated | knot-span bisection at the chord tolerance (curves); grid of cells at the chord tolerance (surface items) |
| `IfcBSplineSurface` | IFC4, IFC4X3 | abstract | see the subtypes |
| `IfcBSplineSurfaceWithKnots` | IFC4, IFC4X3 | approximated | knot-span bisection at the chord tolerance (curves); grid of cells at the chord tolerance (surface items) |
| `IfcBlock` | IFC4, IFC4X3 | supported |  |
| `IfcBooleanClippingResult` | IFC4, IFC4X3 | supported | as `IfcBooleanResult` |
| `IfcBooleanResult` | IFC4, IFC4X3 | supported | half space on a plane, or a solid second operand by the mesh boolean; otherwise the first operand is kept (approximated) |
| `IfcBoundaryCurve` | IFC4, IFC4X3 | not evaluated |  |
| `IfcBoundedCurve` | IFC4, IFC4X3 | abstract | see the subtypes |
| `IfcBoundedSurface` | IFC4, IFC4X3 | abstract | see the subtypes |
| `IfcBoundingBox` | IFC4, IFC4X3 | not evaluated |  |
| `IfcBoxedHalfSpace` | IFC4, IFC4X3 | not evaluated | the first operand is kept (reported) |
| `IfcCartesianPoint` | IFC4, IFC4X3 | supported | as an item: a polyline of two equal points; a point of every other item |
| `IfcCartesianPointList` | IFC4, IFC4X3 | abstract | see the subtypes |
| `IfcCartesianPointList2D` | IFC4, IFC4X3 | supported | parameter of other items |
| `IfcCartesianPointList3D` | IFC4, IFC4X3 | supported | parameter of other items |
| `IfcCartesianTransformationOperator` | IFC4, IFC4X3 | abstract | see the subtypes |
| `IfcCartesianTransformationOperator2D` | IFC4, IFC4X3 | not evaluated | not used by an item |
| `IfcCartesianTransformationOperator2DnonUniform` | IFC4, IFC4X3 | not evaluated | not used by an item |
| `IfcCartesianTransformationOperator3D` | IFC4, IFC4X3 | supported | mapping target |
| `IfcCartesianTransformationOperator3DnonUniform` | IFC4, IFC4X3 | supported | mapping target |
| `IfcCircle` | IFC4, IFC4X3 | approximated | chord tolerance |
| `IfcClosedShell` | IFC4, IFC4X3 | supported | part of a mesh |
| `IfcClothoid` | IFC4X3 | not evaluated |  |
| `IfcCompositeCurve` | IFC4, IFC4X3 | supported |  |
| `IfcCompositeCurveOnSurface` | IFC4, IFC4X3 | not evaluated |  |
| `IfcCompositeCurveSegment` | IFC4, IFC4X3 | supported | part of a composite curve |
| `IfcConic` | IFC4, IFC4X3 | abstract | see the subtypes |
| `IfcConnectedFaceSet` | IFC4, IFC4X3 | supported | part of a mesh |
| `IfcCosineSpiral` | IFC4X3 | not evaluated |  |
| `IfcCsgPrimitive3D` | IFC4, IFC4X3 | abstract | see the subtypes |
| `IfcCsgSolid` | IFC4, IFC4X3 | supported | its root expression |
| `IfcCurve` | IFC4, IFC4X3 | abstract | see the subtypes |
| `IfcCurveBoundedPlane` | IFC4, IFC4X3 | not evaluated |  |
| `IfcCurveBoundedSurface` | IFC4, IFC4X3 | not evaluated |  |
| `IfcCurveSegment` | IFC4X3 | not evaluated |  |
| `IfcCylindricalSurface` | IFC4, IFC4X3 | approximated | face surface of an advanced face (chord tolerance); not an item |
| `IfcDirection` | IFC4, IFC4X3 | supported | parameter of other items |
| `IfcDirectrixCurveSweptAreaSolid` | IFC4X3 | abstract | see the subtypes |
| `IfcDirectrixDerivedReferenceSweptAreaSolid` | IFC4X3 | not evaluated |  |
| `IfcEdge` | IFC4, IFC4X3 | approximated | an edge without geometry is the straight line between its vertices |
| `IfcEdgeCurve` | IFC4, IFC4X3 | supported | part of an advanced face |
| `IfcEdgeLoop` | IFC4, IFC4X3 | supported | part of an advanced face |
| `IfcElementarySurface` | IFC4, IFC4X3 | abstract | see the subtypes |
| `IfcEllipse` | IFC4, IFC4X3 | approximated | chord tolerance |
| `IfcExtrudedAreaSolid` | IFC4, IFC4X3 | supported |  |
| `IfcExtrudedAreaSolidTapered` | IFC4, IFC4X3 | approximated | chord tolerance; faces of a taper may be skew |
| `IfcFace` | IFC4, IFC4X3 | supported | part of a mesh |
| `IfcFaceBasedSurfaceModel` | IFC4, IFC4X3 | supported |  |
| `IfcFaceBound` | IFC4, IFC4X3 | supported | part of a mesh |
| `IfcFaceOuterBound` | IFC4, IFC4X3 | supported | part of a mesh |
| `IfcFaceSurface` | IFC4, IFC4X3 | supported | part of an advanced face |
| `IfcFacetedBrep` | IFC4, IFC4X3 | supported |  |
| `IfcFacetedBrepWithVoids` | IFC4, IFC4X3 | supported |  |
| `IfcFillAreaStyleHatching` | IFC4, IFC4X3 | not evaluated |  |
| `IfcFillAreaStyleTiles` | IFC4, IFC4X3 | not evaluated |  |
| `IfcFixedReferenceSweptAreaSolid` | IFC4, IFC4X3 | approximated | mitered polyline sweep; `StartParam` and `EndParam` on a polyline, circle, ellipse, trimmed line or circle and B-spline curve |
| `IfcGeometricCurveSet` | IFC4, IFC4X3 | supported | as `IfcGeometricSet` |
| `IfcGeometricRepresentationItem` | IFC4, IFC4X3 | abstract | see the subtypes |
| `IfcGeometricSet` | IFC4, IFC4X3 | supported | curves and points as polylines, never a body; a surface element is reported |
| `IfcGradientCurve` | IFC4X3 | not evaluated |  |
| `IfcHalfSpaceSolid` | IFC4, IFC4X3 | approximated | as the second operand of a boolean: a plane only |
| `IfcIndexedPolyCurve` | IFC4, IFC4X3 | supported | line and arc segments |
| `IfcIndexedPolygonalFace` | IFC4, IFC4X3 | supported | part of a mesh |
| `IfcIndexedPolygonalFaceWithVoids` | IFC4, IFC4X3 | supported | part of a mesh |
| `IfcIntersectionCurve` | IFC4, IFC4X3 | approximated | its 3D curve, as an edge curve of an advanced face |
| `IfcLightSource` | IFC4, IFC4X3 | not evaluated |  |
| `IfcLightSourceAmbient` | IFC4, IFC4X3 | not evaluated |  |
| `IfcLightSourceDirectional` | IFC4, IFC4X3 | not evaluated |  |
| `IfcLightSourceGoniometric` | IFC4, IFC4X3 | not evaluated |  |
| `IfcLightSourcePositional` | IFC4, IFC4X3 | not evaluated |  |
| `IfcLightSourceSpot` | IFC4, IFC4X3 | not evaluated |  |
| `IfcLine` | IFC4, IFC4X3 | supported | as the basis of a trimmed curve and as an edge curve |
| `IfcLoop` | IFC4, IFC4X3 | abstract | see the subtypes |
| `IfcManifoldSolidBrep` | IFC4, IFC4X3 | abstract | see the subtypes |
| `IfcMappedItem` | IFC4, IFC4X3 | supported | uniform and non-uniform operators |
| `IfcOffsetCurve` | IFC4X3 | abstract | see the subtypes |
| `IfcOffsetCurve2D` | IFC4, IFC4X3 | approximated | `Distance` along the mitered normal of the basis polyline; `SelfIntersect` not applied |
| `IfcOffsetCurve3D` | IFC4, IFC4X3 | approximated | `Distance` along the mitered normal of the basis polyline; `SelfIntersect` not applied |
| `IfcOffsetCurveByDistances` | IFC4X3 | approximated | lateral and vertical offsets interpolated along the basis polyline; longitudinal offsets not applied |
| `IfcOpenShell` | IFC4, IFC4X3 | supported | part of a mesh |
| `IfcOrientedEdge` | IFC4, IFC4X3 | supported | part of an advanced face |
| `IfcOuterBoundaryCurve` | IFC4, IFC4X3 | not evaluated |  |
| `IfcPath` | IFC4, IFC4X3 | not evaluated |  |
| `IfcPcurve` | IFC4, IFC4X3 | not evaluated |  |
| `IfcPlacement` | IFC4, IFC4X3 | abstract | see the subtypes |
| `IfcPlanarBox` | IFC4, IFC4X3 | not evaluated |  |
| `IfcPlanarExtent` | IFC4, IFC4X3 | not evaluated |  |
| `IfcPlane` | IFC4, IFC4X3 | supported | face surface; not an item |
| `IfcPoint` | IFC4, IFC4X3 | abstract | see the subtypes |
| `IfcPointByDistanceExpression` | IFC4X3 | supported | placement of an offset curve or a section |
| `IfcPointOnCurve` | IFC4, IFC4X3 | not evaluated |  |
| `IfcPointOnSurface` | IFC4, IFC4X3 | not evaluated |  |
| `IfcPolyLoop` | IFC4, IFC4X3 | supported | part of a mesh |
| `IfcPolygonalBoundedHalfSpace` | IFC4, IFC4X3 | approximated | whole half space when the boundary does not clip |
| `IfcPolygonalFaceSet` | IFC4, IFC4X3 | supported |  |
| `IfcPolyline` | IFC4, IFC4X3 | supported |  |
| `IfcPolynomialCurve` | IFC4X3 | not evaluated |  |
| `IfcRationalBSplineCurveWithKnots` | IFC4, IFC4X3 | approximated | knot-span bisection at the chord tolerance (curves); grid of cells at the chord tolerance (surface items) |
| `IfcRationalBSplineSurfaceWithKnots` | IFC4, IFC4X3 | approximated | knot-span bisection at the chord tolerance (curves); grid of cells at the chord tolerance (surface items) |
| `IfcRectangularPyramid` | IFC4, IFC4X3 | supported |  |
| `IfcRectangularTrimmedSurface` | IFC4, IFC4X3 | not evaluated |  |
| `IfcReparametrisedCompositeCurveSegment` | IFC4, IFC4X3 | not evaluated |  |
| `IfcRevolvedAreaSolid` | IFC4, IFC4X3 | approximated | chord tolerance; faces of a taper may be skew |
| `IfcRevolvedAreaSolidTapered` | IFC4, IFC4X3 | approximated | chord tolerance; each profile point moves linearly to its end position |
| `IfcRightCircularCone` | IFC4, IFC4X3 | approximated | chord tolerance (inscribed polygon) |
| `IfcRightCircularCylinder` | IFC4, IFC4X3 | approximated | chord tolerance (inscribed polygon) |
| `IfcSeamCurve` | IFC4, IFC4X3 | approximated | its 3D curve, as an edge curve of an advanced face |
| `IfcSecondOrderPolynomialSpiral` | IFC4X3 | not evaluated |  |
| `IfcSectionedSolid` | IFC4X3 | abstract | see the subtypes |
| `IfcSectionedSolidHorizontal` | IFC4X3 | approximated | default orientation of the profile is an interpretation; no longitudinal offsets |
| `IfcSectionedSpine` | IFC4, IFC4X3 | approximated | the spine is not used; sections of equal point counts, joined by quads |
| `IfcSectionedSurface` | IFC4X3 | not evaluated |  |
| `IfcSegment` | IFC4X3 | abstract | see the subtypes |
| `IfcSegmentedReferenceCurve` | IFC4X3 | not evaluated |  |
| `IfcSeventhOrderPolynomialSpiral` | IFC4X3 | not evaluated |  |
| `IfcShellBasedSurfaceModel` | IFC4, IFC4X3 | supported |  |
| `IfcSineSpiral` | IFC4X3 | not evaluated |  |
| `IfcSolidModel` | IFC4, IFC4X3 | abstract | see the subtypes |
| `IfcSphere` | IFC4, IFC4X3 | approximated | chord tolerance (inscribed polygon) |
| `IfcSphericalSurface` | IFC4, IFC4X3 | approximated | face surface of an advanced face (chord tolerance); not an item |
| `IfcSpiral` | IFC4X3 | abstract | see the subtypes |
| `IfcStyledItem` | IFC4, IFC4X3 | not evaluated | presentation; not geometry |
| `IfcSubedge` | IFC4, IFC4X3 | approximated | the straight line between its vertices |
| `IfcSurface` | IFC4, IFC4X3 | abstract | see the subtypes |
| `IfcSurfaceCurve` | IFC4, IFC4X3 | approximated | its 3D curve, as an edge curve of an advanced face |
| `IfcSurfaceCurveSweptAreaSolid` | IFC4, IFC4X3 | approximated | mitered polyline sweep; `StartParam` and `EndParam` on a polyline, circle, ellipse, trimmed line or circle and B-spline curve |
| `IfcSurfaceOfLinearExtrusion` | IFC4, IFC4X3 | approximated | face surface of an advanced face (chord tolerance); not an item |
| `IfcSurfaceOfRevolution` | IFC4, IFC4X3 | approximated | face surface of an advanced face (chord tolerance); not an item |
| `IfcSweptAreaSolid` | IFC4, IFC4X3 | abstract | see the subtypes |
| `IfcSweptDiskSolid` | IFC4, IFC4X3 | approximated | mitered polyline sweep; `StartParam` and `EndParam` on a polyline, circle, ellipse, trimmed line or circle and B-spline curve |
| `IfcSweptDiskSolidPolygonal` | IFC4, IFC4X3 | approximated | mitered polyline sweep; `StartParam` and `EndParam` on a polyline, circle, ellipse, trimmed line or circle and B-spline curve |
| `IfcSweptSurface` | IFC4, IFC4X3 | abstract | see the subtypes |
| `IfcTessellatedFaceSet` | IFC4, IFC4X3 | abstract | see the subtypes |
| `IfcTessellatedItem` | IFC4, IFC4X3 | abstract | see the subtypes |
| `IfcTextLiteral` | IFC4, IFC4X3 | not evaluated |  |
| `IfcTextLiteralWithExtent` | IFC4, IFC4X3 | not evaluated |  |
| `IfcThirdOrderPolynomialSpiral` | IFC4X3 | not evaluated |  |
| `IfcTopologicalRepresentationItem` | IFC4, IFC4X3 | abstract | see the subtypes |
| `IfcToroidalSurface` | IFC4, IFC4X3 | approximated | face surface of an advanced face (chord tolerance); not an item |
| `IfcTriangulatedFaceSet` | IFC4, IFC4X3 | supported |  |
| `IfcTriangulatedIrregularNetwork` | IFC4X3 | not evaluated |  |
| `IfcTrimmedCurve` | IFC4, IFC4X3 | approximated | on a line, circle or ellipse; chord tolerance |
| `IfcVector` | IFC4, IFC4X3 | supported | parameter of other items |
| `IfcVertex` | IFC4, IFC4X3 | abstract | see the subtypes |
| `IfcVertexLoop` | IFC4, IFC4X3 | supported | ignored as a bound (a pole) |
| `IfcVertexPoint` | IFC4, IFC4X3 | supported | part of an advanced face |

The agreement with an independent geometry engine is measured per product with
`tools/ifc-oracle/geometry_compare.py` (volume, area and bounding box, tolerance 0.1 % relative or 1e-6 absolute).
At an equal chord tolerance every product agrees except where the engine differs: its tapered extrusion repeats
its end caps (volume and area too large); its derived profile applies the local origin of the operator twice and
scales in another way; it produces no geometry for `IfcFacetedBrepWithVoids` or `IfcCenterLineProfileDef`; with its
subtraction on it does not iterate the opening elements; and a polygonal bounded half space whose boundary clips
the solid is not evaluated here (the first operand is kept and reported). The tubes of a swept disk differ by
their polygon (0.1 to 0.2 % at a 0.1 mm chord) and every curved profile by its discretization. Waves 2 and 3
add these differences of the engine (IfcOpenShell 0.9.0.post1): it produces no geometry for
`IfcRightCircularCone` and `IfcRightCircularCylinder`, so a boolean or an opening whose operand is one of
them keeps the other operand; it evaluates `IfcRevolvedAreaSolidTapered` as `IfcRevolvedAreaSolid` (the
`EndSweptArea` is ignored); it produces no geometry for a sweep with `StartParam` or `EndParam`, for
`IfcOffsetCurveByDistances`, for a B-spline surface as an item, or for the
`IfcAdvancedBrepWithVoids` of the fixtures; it tessellates the face of a spherical
cap or triangle with a pole vertex differently (the cap is on the other side of the equator, or the
face is missing, so the shell is open); and the rule runner of its validator fails with a Python error on
`IfcSurfaceWeightsPositive` of every rational B-spline surface, and holds `VoidsHaveAdvancedFaces` of
the published schema, whose predicate is inverted (`= 0` where `> 0` is meant), against every
B-rep with voids whose void shells have only advanced faces. A sphere, cone or cylinder differs by its
discretization at the default chord tolerance (0.2 to 0.4 %) and agrees at 0.1 mm.

#### Bounds

Every allocation is charged to one budget of the call before it is made, against `memory_bytes` minus
`IfcFile::parsed_bytes()`: 24 bytes per vertex, 12 per triangle, 48 per entry of the vertex index, 96 per
shape, 160 per mapped piece, 128 per placement, 32 per reference of a list, the size of one emitted
`GeometryItem` per item, the length of each representation text once per representation, and 48 per point
copy and 48 per triangle of a triangulation, charged before the triangulation runs. Each evaluated
representation item, each mapped piece and each emitted item counts one record against `record_count`. A
mesh, a polyline or a point list longer than `array_length` is refused, and a face set is refused by its
declared list length before its points are read. Exceeding a limit returns `io.limit_exceeded` with the
argument `limit` naming `memory_bytes`, `record_count` or `array_length`.

- A circle has `n = ceil(pi / acos(1 - c / r))` segments (arcs and ellipses as in Curves above) for the chord tolerance `c` (`tessellation_chord`)
  and radius `r`, at least 3 and at most 512 (`MAX_CIRCLE_SEGMENTS`). A circle that needs more is
  tessellated with 512 segments and reported as `io.ifc.geometry_approximated`.
- A loop of more than 4096 points (`MAX_LOOP_VERTICES`) is not evaluated and is reported as
  `io.ifc.geometry_not_evaluated`, with the record kind of the curve, loop or solid that holds it; the
  list is refused before its points are built. The loops of one face or profile are capped in total as
  well: the outer loop and every hole, each hole's two bridge points counted, together at most 4096
  points, or the face or profile is not evaluated and is reported the same way. Polylines are not
  triangulated and have no point limit beyond `array_length`.
- Placement chains and mapped nesting share one depth counter, capped at the `nesting_depth` of the
  profile and at 64. A deeper nesting returns `io.limit_exceeded` with `limit` set to `nesting_depth`.
- Cancellation is checked before each product and every 1024 steps. A step is taken per face, row, point,
  bound, representation item, mapped item and piece of a loop over a list, and per candidate of the ear
  search; a cancelled evaluation returns `base.cancelled`. `wall_clock_seconds` is checked by the parser
  only.
- The evaluation adds no error codes. Its loss reasons are listed in the table of the loss reports.

### Schema tables

`arc_io_ifc::schema` holds tables of the IFC schemas IFC2X3 TC1, IFC4 ADD2 TC1 and IFC4X3 ADD2
([ADR-0018](../adr/0018-ifc-schema-tables-from-express.md)). The typed views, the geometry
evaluation and the conformance checker use them; the writer does not yet.

- `SchemaTables::of(&Schema)` returns the tables of a schema. Each table (`entities`,
  `defined_types`, `enumerations`, `selects`, `functions`, `rules`) is sorted by the upper-case name;
  `find`, `entity_index`, `entity`, `defined_type`, `enumeration`, `select`, `function` and `rule`
  look a name up by binary search ignoring ASCII case. Cross references are `u16` indexes into the
  tables of the same schema (`Named::{Entity, Defined, Enumeration, Select}`).
- An `Entity` has its name, supertype index, abstract flag, the subtypes of its `ONEOF` supertype
  expression, its declared explicit attributes in order (name, `TypeRef`, optional flag), its derived
  attributes (type, expression text and tree and, for a re-declaration such as `SELF\IfcNamedUnit.Dimensions`,
  the `AttributeRef` of the inherited attribute), its inverse attributes (source entity, source
  attribute, `SET` or `BAG` with bounds), its `UNIQUE` rules and its `WHERE` rules.
- A `TypeRef` is a simple type (`INTEGER`, `REAL`, `NUMBER`, `BOOLEAN`, `LOGICAL`, `STRING` and
  `BINARY` with width), a named type or an aggregate (`ARRAY`, `LIST`, `SET`, `BAG` with lower and
  upper `Bound`, `OPTIONAL` and `UNIQUE` flags and the element type, nested for aggregates of
  aggregates). A bound is a value, unbounded (`?`) or an expression kept as text.
- Defined types carry the underlying type and `WHERE` rules, enumerations their items in order,
  selects their members. Functions and global rules carry their declaration text; global rules also
  the entities they range over and their `WHERE` rules.
- Every `WHERE` rule and derived attribute has its expression as a static tree
  (`schema::tree::Expr`), and every function and global rule its parameters, local variables with their
  initializers, aggregate kinds and array lower bounds, and statements (`Algorithm`: assignment,
  `IF`, `CASE`, `REPEAT` with increment, `WHILE` and `UNTIL`, `RETURN`, `ESCAPE`, `SKIP`, compound). The
  generator resolves every name: parameters, locals and query and loop variables become slots, `SELF`
  and the attributes of the entity in an entity rule become attribute accesses on `SELF`, the entities a
  global rule ranges over become populations, `Type.ITEM` and bare items become enumeration items
  (checked against the enumerations), `PI` and `CONST_E` their values, calls become built-in functions,
  schema functions, entity constructors or defined type conversions by table index; group qualifiers
  (`e\Entity`) are checked and dropped, as attributes are found by name. A name that resolves to
  nothing, an encoded string literal or a procedure call fails the generation; none occurs in the three
  schemas.
- `positions(entity)` lists the attributes of a record of the entity in STEP order, inherited ones
  first, each marked `derived` where the entity or a supertype re-declares it, so the record holds `*`
  there. `supertypes` and `is_subtype_of` walk the supertype chain, bounded by the table size.

The tables are generated by `cargo xtask ifc-schema --schema-dir <dir> [--check]` into
`crates/arc-io-ifc/src/schema/generated/`. Only `ifc4x3.rs` is stored in the repository: IFC4X3 ADD2 is
published under CC BY-ND 4.0 and the file is a generated, format-shifted lookup table with its
attribution and source in the header and in `THIRD_PARTY_NOTICES.md` (ADR-0018, Licensing). The
IFC2X3 TC1 and IFC4 ADD2 TC1 releases are published under non-commercial terms, so `ifc2x3.rs` and
`ifc4.rs` are generated locally and ignored by git. The build script of the crate sets one cfg per
schema (`arc_ifc_tables_ifc2x3`, `arc_ifc_tables_ifc4`, `arc_ifc_tables_ifc4x3`) when its file exists;
`SchemaTables::of` returns `None` for a schema without one. `--check` compares the stored file and
any local file that is present. The IFC2X3 and IFC4 tables are never committed or distributed; a
distributed build reads those files through the IFC4X3 tables (next section).

To regenerate, place the published files in one directory and run the task; it reads nothing else,
never downloads and refuses a file whose BLAKE3 digest differs:

| File | Published at (standards.buildingsmart.org) | BLAKE3 |
|---|---|---|
| `IFC2X3_TC1.exp` | `/IFC/RELEASE/IFC2x3/TC1/EXPRESS/IFC2X3_TC1.exp` | `459180dfdf194d1ebad81ae641d4472e8bbf65aac503d4d45369f08ca18859f1` |
| `IFC4.exp` | `/IFC/RELEASE/IFC4/ADD2_TC1/EXPRESS/IFC4.exp` | `cd04dc1bf2db3f88947a7be1b9cfdea14229be69cb15cdcc743d4b266c29789e` |
| `IFC4X3_ADD2.exp` | `/IFC/RELEASE/IFC4_3/HTML/IFC4X3_ADD2.exp` | `57a975a98ce9402c06d3702de93d32175a79de7bb923a7e8488286bce93fa6b0` |

The generator (`xtask/src/ifc_schema/`) is a lexer and recursive-descent parser of ISO 10303-11
written from the standard's grammar, and an emitter. It parses the whole schema, including function
and rule bodies, statements and expressions (`QUERY`, intervals, aggregate initializers, group
qualifiers, nested remarks, `--` remarks, doubled quotes in strings); input is limited to 16 MiB and
nesting to 128 levels, and errors give the line and column. Interface specifications, procedures,
subtype constraints and `ALIAS` are refused as unsupported, and so are constructs the tables cannot
hold: multiple inheritance, supertype expressions other than one `ONEOF`, extensible or based-on
types and re-declared explicit or inverse attributes. None occurs in the three schemas.

With `ARC_IFC_SCHEMA_DIR` set to the schema directory, the tests of `xtask` check the declaration
counts of [ifc-schema-support.md](../architecture/ifc-schema-support.md#schema-size) (entities, explicit
and inverse attributes, entity and type `WHERE` rules plus global rules, functions, enumerations,
selects, abstract entities and derived re-declarations; all equal) and that the generated files are
current, and `tests/schema_tables.rs` requires the tables. Without it these tests skip.
`ARC_IFC_SCHEMA_DUMP=<file>` makes `tests/schema_tables.rs` write the tables as JSON for
`tools/ifc-oracle/schema_diff.py`.

### Schema-aware access and conformance

Where the file's own tables are absent, an IFC4 or IFC2X3 file is read through the IFC4X3 tables
(ADR-0018), which extend IFC4. `IfcFile::tables` returns the tables the file is read through and
`IfcFile::tables_source` says where they come from (`TablesSource::{Absent, Own, Ifc4x3Fallback}`);
`SchemaTables::of` still returns only the tables of that schema. With the file's own tables nothing
changes. `IfcFile::set_ifc4x3_fallback(true)` makes a file use the IFC4X3 tables even where its own are
present, to test or reproduce what a distributed build does. The mapping is not exact, so a record is
read through it only when it has the layout IFC4X3 declares for its entity; every other record is kept
as a generic instance (the views do not read it, the checks do not evaluate it) and each place where
the mapping is not exact is a `FallbackMismatch` (`IfcFile::fallback_mismatches`, bounded to 1000
distinct entries with exact counts), reported by the typed views as a loss item:

| Code | Cause | Record |
|---|---|---|
| `io.ifc.fallback_entity_unmapped` | IFC4X3 does not declare the entity (in IFC4 for example `IfcBuildingElement`, which IFC4X3 renames, `IfcDoorStyle`, `IfcWindowStyle`, `IfcProxy` and the `...StandardCase` entities other than the wall's; in IFC2X3 more than a hundred) | not mapped |
| `io.ifc.fallback_attribute_count` | the record has a different number of values than the IFC4X3 entity has attributes (the usual case of IFC2X3 elements, which lack `PredefinedType`) | not mapped |
| `io.ifc.fallback_attribute_appended` | an IFC4 record lacks optional attributes IFC4X3 appended at the end (for example the `TagList` of a point list) | mapped; the attributes read as omitted |
| `io.ifc.fallback_value_shape` | a value is not of the kind IFC4X3 declares at its position: another kind, `*` where it is not derived, or an enumeration item IFC4X3 does not list; a renamed or moved attribute of the same count shows itself this way | not mapped |

The views also report `io.ifc.schema_fallback` once for such a file. The check is by count and by the
kind of each value, because the IFC4 and IFC2X3 tables that would give the exact layout are not there;
an IFC2X3 record whose attributes differ in meaning but not in count or kind is read as IFC4X3
declares it. `IfcFile::conformance` also runs through the fallback: `Conformance::source` is
`Ifc4x3Fallback`, the checks hold for the declarations and `WHERE` rules of IFC4X3, which may differ
from those of the file's schema, and an instance the mapping does not cover is not evaluated
(`Conformance::mismatches` lists it) instead of failing. A pass is not a statement of conformance to
IFC4 or IFC2X3. The writer and its self-check use the tables of the output schema only.

Access by name, over the tables the file is read through (`IfcFile::tables`):

- `SchemaTables::attribute_position(entity, name)` gives the record position of an explicit attribute
  over the supertype chain and the attribute; names ignore ASCII case. `underlying` follows defined
  types to their underlying type; `select_contains` and `select_accepts_entity` resolve select members
  through nested selects; `decode(type, parameter)` reads a parameter by a declared type as a `Typed`
  value (integer, real, boolean, logical, string, binary, entity reference, enumeration item, select
  member with its typed parameter, aggregate, `$`, `*`), or `None` when the value is not of that type.
- `IfcFile::attribute(record, name)` and `typed_attribute(record, name)` read an attribute of a simple
  instance at the position the tables give; `instance_attribute(instance, name)` also reads a part of a
  complex instance, whose record holds only the attributes its entity declares. All return `None` without
  tables, for an entity or attribute the schema does not declare, and, through the fallback, for a
  record that is not mapped.
- The typed views and the geometry evaluation read each attribute they use by name in the same way.
  Without tables, or for an entity the schema does not declare, they use the attribute's position in
  IFC2X3, IFC4 and IFC4X3; a test checks every such position against the tables of the three schemas.
- `IfcFile::inverse_index(limits, cancel)` builds, on demand, the referrers of every instance (referring
  instance, record and parameter position; references inside lists and typed parameters included). Each
  entry counts against `record_count` and is charged 32 bytes against the share of `memory_bytes` left
  after the parser. `InverseIndex::inverse(file, instance, name)` resolves an inverse attribute: the
  instances of its entity, or a subtype, referring through its attribute, each once for a `SET`.

`IfcFile::conformance(limits, cancel)` checks every instance against the tables and returns a
`Conformance`: the schema checked against, the findings (instance, entity, attribute, `rules::Rule`) in
file order, at most 10 000 and at most `record_count`, with `truncated` set when more failed, and one
`RuleCount` per rule with the instances that passed, failed and were not evaluated. A rule is counted per
instance it applies to; an instance is not evaluated for a rule the checker could not decide (the entity
is unknown, the parameter count is wrong so the positions are unknown, a bound is an expression, a
referenced instance has an unknown entity), and nothing undecided is counted as passed. Without tables
every rule is not evaluated for every instance. A finding is reported once per instance, attribute and
rule. The inverse index and the keys of the `UNIQUE` rules count against the limits; cancellation is
checked per instance.

| Code | Level | Rule |
|---|---|---|
| `io.ifc.conformance_entity_unknown` | 1 | The entity is declared in the schema |
| `io.ifc.conformance_entity_abstract` | 1 | The entity of a simple instance is not abstract |
| `io.ifc.conformance_complex_invalid` | 1 | The parts of a complex instance include the supertype of each part, at most one subtype of each `ONEOF`, and no abstract part without a subtype among the parts |
| `io.ifc.conformance_attribute_count` | 1 | The parameter count equals the explicit attributes over the supertype chain (for a part of a complex instance, those its entity declares) |
| `io.ifc.conformance_value_missing` | 1 | `$` only for an optional attribute, and inside an aggregate only for `ARRAY OF OPTIONAL` |
| `io.ifc.conformance_derived_misplaced` | 1 | `*` exactly where the entity or a supertype re-declares the attribute as derived |
| `io.ifc.conformance_value_type` | 1 | The value has the kind of the underlying type: integer; real or number (an integer is accepted, as EXPRESS makes integers reals); `.T.`/`.F.` for a boolean and also `.U.` for a logical; string; binary; reference; enumeration; list for an aggregate; a typed parameter only for a select |
| `io.ifc.conformance_enumeration_item` | 1 | An enumeration value is an item of its enumeration |
| `io.ifc.conformance_select_member` | 1 | A select value is a reference to an instance of a member entity (or a subtype) or a typed parameter naming a member type, through nested selects |
| `io.ifc.conformance_reference_type` | 1 | A reference names an instance of the declared entity or a subtype |
| `io.ifc.conformance_reference_dangling` | 1 | A reference names an instance of the file |
| `io.ifc.conformance_aggregate_size` | 1 | An aggregate, nested ones included, has as many elements as its bounds allow (an array one per index) |
| `io.ifc.conformance_aggregate_unique` | 1 | A `SET` or `UNIQUE` aggregate holds no element twice |
| `io.ifc.conformance_value_width` | 1 | A string (in characters) or binary (in bits) is not longer than its width, and exactly as long where the width is `FIXED` |
| `io.ifc.conformance_inverse_cardinality` | 2 | The instances referring through the attribute of each inverse attribute of the entity and its supertypes are within its bounds; exactly one for an inverse that is not an aggregate |
| `io.ifc.conformance_unique_rule` | 2 | No two instances share the values of the attributes of a `UNIQUE` rule; every instance of a group that shares them fails, and an instance without a value for one of the attributes is not compared |
| `io.ifc.conformance_where_rule` | 3 | Every domain (`WHERE`) rule of the instance's entity and its supertypes holds; the attribute of a finding is `Entity.Label` |
| `io.ifc.conformance_type_rule` | 3 | Every explicit attribute value (inside aggregates and typed select values too) satisfies the domain rules of its defined type and the defined types that type is based on; the attribute of a finding is `Type.Label` |
| `io.ifc.conformance_global_rule` | 3 | Every domain rule of every global rule holds for the file; a finding has instance 0, no entity and the attribute `Rule.Label` |

Level 3 evaluates every domain rule through a bounded interpreter of the trees:

- Entity rules apply to every instance of the declaring entity and its subtypes (any part of a
  complex instance), with `SELF` the instance. Type rules apply to every explicit attribute value that
  is not derived, element by element inside aggregates and inside typed select values, whose declared
  type is the defined type or a defined type based on it, with `SELF` the value. Global rules run once
  per file: the locals and body, then each domain rule over the populations of the entities they range
  over (in file order).
- A rule is violated only when it evaluates to `FALSE` (ISO 10303-11). `TRUE` passes; `UNKNOWN`, which
  `?` also gives, passes and is counted apart in `WhereCount::unknown`. A rule the interpreter stops on
  is not evaluated, with the reason of its first stop in `WhereCount::reason`, and never passes; so is
  every rule of an instance whose records do not hold as many parameters as the tables give, because
  its attributes cannot be found at their positions.
- Values: integers, reals, logicals (`FALSE < UNKNOWN < TRUE`), strings, binaries (as bits),
  enumeration items, entity instances of the file or built by entity constructors and `||`, aggregates
  with their kind and lower index, and values of defined types, which keep their type for `TYPEOF`.
  Attributes are found by name over the supertypes of every part: a derived attribute (its expression
  evaluated with `SELF` the instance) before an explicit one before an inverse one (from the inverse
  index); an attribute the instance does not have, or one of `?`, is `?`.
- Semantics: `AND` and `OR` decide on their left operand when it settles the result; comparisons and
  arithmetic with `?` give `UNKNOWN` and `?`; `/` is real division; `IN`, set union, difference and
  intersection use instance equality; `=` on entity instances compares their explicit attribute values;
  an index outside an aggregate gives `?`; `QUERY` keeps the elements the condition is `TRUE` for (`?`
  for a `?` aggregate); `LIKE` follows the wildcards of ISO 10303-11 (`@`, `^`, `!`, `?`, `&`, `#`, `$`,
  `*`, `\`); an aggregate assigned to an aggregate variable takes the variable's kind and array lower
  bound. `TYPEOF` gives the schema-qualified upper-case names (`IFC4.IFCWALL`, with the schema name as
  the tables give it, such as `IFC4X3_ADD2`) of the entities of every part with their supertypes, or of a
  defined type and the defined types it is based on followed by the simple or aggregation type name,
  and an empty set for `?`. `USEDIN` reads the inverse index. Built-in functions: `ABS`, `ACOS`, `ASIN`,
  `ATAN`, `BLENGTH`, `COS`, `EXISTS`, `EXP`, `HIINDEX`, `LENGTH`, `LOINDEX`, `LOG`, `LOG2`, `LOG10`,
  `NVL`, `ODD`, `SIN`, `SIZEOF`, `SQRT`, `TAN`, `TYPEOF`, `USEDIN`, `VALUE`.
- An evaluation stops (the rule is not evaluated) on an operand of another type, integer overflow,
  division by zero, a numeric function outside its domain, an assignment into an instance of the file,
  more than 1 000 000 steps (per rule on one instance and per global rule), calls of
  functions and derived attributes nested deeper than `nesting_depth` or 32 (which bounds the
  native stack), or an aggregate longer than
  `array_length`. Cancellation is checked every 4096 steps and returns `base.cancelled`.
- `Conformance::where_rules` holds one `WhereCount` per domain rule of the schema (scope, owner, label,
  passed, unknown, failed, not evaluated, first reason): entity rules in entity order, then type rules,
  then global rules. The `RuleCount` of `io.ifc.conformance_where_rule` and `io.ifc.conformance_type_rule`
  counts instances (an instance passes when every applicable rule is `TRUE` or `UNKNOWN`), that of
  `io.ifc.conformance_global_rule` counts the domain rules of the global rules. Level 3 findings follow
  those of levels 1 and 2, in file order, within the same bound.

All 365, 679 and 779 domain rules of IFC2X3, IFC4 and IFC4X3 evaluate: a test runs each on an entity
value whose attributes are all `?`, a value of its type and an empty file without a stop, and none is
left not evaluated on the published sample files the oracle is run on.

Messages are the `io-ifc-conformance-*`
identifiers with the arguments `instance`, `entity` and `attribute`. `cargo run -p arc-io-ifc --example
conformance <file>` prints the findings, the rule counts and the domain rule counts as JSON for `tools/ifc-oracle/conformance_compare.py`.

### Property and quantity set templates

`arc_io_ifc::psets` holds the property and quantity set templates of IFC2X3 TC1 (317 property
sets) and IFC4 ADD2 TC1 (420 property sets and 93 quantity sets), generated from the property set
definitions (PSD XML) buildingSMART International publishes with each release. IFC4X3 ADD2
publishes its sets only as documentation pages, so `PsetTemplates::of` returns `None` for it.

- `PsetTemplates::of(&Schema)` returns the templates of a schema; `get(name)` finds a `SetTemplate`
  by binary search ignoring ASCII case. A `SetTemplate` has its name, `SetKind` (`Properties` or
  `Quantities`), the published template type (such as `PSET_TYPEDRIVENOVERRIDE`), the `Applicable`
  entities with an optional predefined type (`IfcActuator/ELECTRICACTUATOR` in the definitions) and
  its `PropertyTemplate`s in published order; `property(name)` finds one by its exact name.
- A `PropertyKind` is `Single`, `Bounded` or `List` with the data type (the IFC defined type, such as
  `IfcPositiveLengthMeasure`), `Enumerated` with the enumeration name and items, `Table` with the
  defining and defined types, `Reference` with the referenced entity (`IfcTimeSeries`, `IfcPerson`,
  `IfcMaterialDefinition`, ...), `Complex` with its usage name and nested templates, or
  `Quantity(QuantityKind)` (`Length`, `Area`, `Volume`, `Count`, `Weight`, `Time`).
  `PropertyKind::entity()` names the entity a value of the kind is written as. A data type is empty
  where the published definition leaves it open (`<DataType />`, 16 IFC4 properties, among them
  `LoadBearing` and `ThermalTransmittance` of `Pset_RampCommon` and `Pset_StairCommon`). Enumeration
  items come from the enumeration list, or from the constants of the definition where the list is
  empty. IFC2X3 time series properties (`TypeSimpleProperty`) are references to `IfcTimeSeries`;
  the type of the series values is not kept, as in IFC4. An IFC2X3 class name with a schema module
  prefix (`IFCKERNEL/IfcProduct`) keeps the entity only, and the free-text predefined type
  conditions of IFC2X3 are not read.

`IfcFile::check_property_sets(limits, cancel)` compares every `IfcPropertySet` and
`IfcElementQuantity` whose name starts with `Pset_` or `Qto_` with the template of that name for the
file's schema and returns a `PsetCheck`: the schema of the templates (`None` when there are none, so
nothing was evaluated), the number of sets compared and the findings in file order. A
`PsetFinding` has a stable code, the instance and name of the set, the property (with the names of
enclosing complex properties joined by `.`), the object for an applicability finding, and the
expected and found texts; `PsetFinding::error()` gives it as an `arc_base::Error` with the message
arguments `set`, `property`, `expected` and `found` (messages in `locales/en-US` and
`locales/tr-TR`).

| Code | Finding |
|---|---|
| `io.ifc.pset_template_unknown` | The name starts with `Pset_` or `Qto_` but the schema has no template of that name |
| `io.ifc.pset_set_kind` | A property set carries the name of a quantity set template, or the reverse |
| `io.ifc.pset_property_unknown` | A property or quantity name is not in the template (names are case-sensitive) |
| `io.ifc.pset_property_kind` | A property is written as another entity than its kind (a single value for a bounded value, a property for a quantity) |
| `io.ifc.pset_quantity_kind` | A quantity is of another quantity class than its template's |
| `io.ifc.pset_value_type` | A value of a single, bounded, list or table property is not wrapped in the template's data type, or the target of a reference is not of its entity |
| `io.ifc.pset_enumeration_item` | An enumerated value is not an item of the template's enumeration (compared ignoring ASCII case) |
| `io.ifc.pset_not_applicable` | The set is assigned to an object whose entity, or whose own predefined type, the template does not apply to |

The objects of a set are the `RelatedObjects` of its `IfcRelDefinesByProperties` and the type objects
that list it in `HasPropertySets`. A type object stands for its occurrence entity (`IfcWallType` for
`IfcWall`, `IfcDoorStyle` for `IfcDoor`) on both sides. Subtypes, type objects, the entity of a
reference and the `PredefinedType` of an object are resolved through the schema tables; without them,
or for a name they do not hold, applicability and reference targets are not judged. A predefined type
restriction is judged only against an object's own enumeration value; `USERDEFINED`, `NOTDEFINED` or
none defers to the type and is not judged. Complex properties are followed to a depth of 16 and
`nesting_depth`; the properties visited count against `record_count`.

The templates are generated by `cargo xtask ifc-psets --psd-dir <dir> [--check]` into
`crates/arc-io-ifc/src/schema/generated/psets_ifc2x3.rs` and `psets_ifc4.rs`, under the same license
condition as the schema tables (ADR-0018): they are not stored in the repository, and the build
script sets `cfg(arc_ifc_pset_tables)` only when both files exist. `<dir>` is a checkout of the
`Standards-builds` repository of buildingSMART International; the task reads these folders, never
downloads, and checks each against the BLAKE3 digest of its manifest (the sorted lines
`<path>\t<BLAKE3 of the file>`):

| Folder | Files | Manifest BLAKE3 |
|---|---|---|
| `IFC/RELEASE/IFC2x3/TC1/HTML/psd` (recursive) | 317 | `cc826797d4e35afd4e07117d6941bd04a6bc39b0620ee8ee4cd472c610d3f268` |
| `IFC/RELEASE/IFC4/ADD2_TC1/HTML/psd` | 420 | `48bd17998c7e91314d70b5df959e98439790587ba187642ee84f0d4fcac21c23` |
| `IFC/RELEASE/IFC4/ADD2_TC1/HTML/qto` | 93 | `9e3f018e4404287a90055f4fe823ab7ec1b545fe38e8271ebb980d5845419d16` |

The generator (`xtask/src/ifc_pset.rs`) reads the files with a small XML reader of its own (elements,
attributes, text and the predefined and character references; the declaration, comments and
processing instructions are skipped, a document type declaration is refused, nesting is limited to 64
levels and a file to 4 MiB). With `ARC_IFC_PSD_DIR` set, `tests/psets.rs` requires the templates
and checks the counts above; `ARC_IFC_PSET_DUMP=<file>` writes them as JSON for
`tools/ifc-oracle/pset_diff.py`, which compares names, kinds, data types and quantity kinds with
IfcOpenShell's templates.

### Error codes

| Code | Category | Meaning |
|---|---|---|
| `io.limit_exceeded` | `limit_exceeded` | A limit of the profile was exceeded; the argument `limit` names it |
| `io.ifc.truncated` | `corrupt_data` | The input ends inside a comment, a string, a list, a record or a section |
| `io.ifc.syntax` | `corrupt_data` | A token does not fit the grammar at its position; a word longer than 255 bytes; an empty complex instance; a lowercase exponent |
| `io.ifc.structure_invalid` | `corrupt_data` | A section is missing or out of order, no data section is present, or `FILE_SCHEMA` is missing or malformed |
| `io.ifc.text_invalid` | `corrupt_data` | A string holds a control character other than tab, carriage return or line feed, a NUL (raw or decoded), a malformed encoded form, or an unsupported page for `\S\` |
| `io.ifc.value_invalid` | `corrupt_data` | A number is out of range or not finite, an exponent has no point, or a binary or enumeration literal is malformed |
| `io.ifc.instance_duplicate` | `corrupt_data` | Two instances have the same name, in one or several data sections |
| `io.ifc.archive_entry_missing` | `not_found` | The archive has no entry whose name ends in `.ifc` after the metadata entries are skipped |
| `io.ifc.archive_entry_ambiguous` | `unsupported` | The archive has more than one entry whose name ends in `.ifc` after the metadata entries are skipped |
| `io.ifc.write_value_invalid` | `invalid_input` | The writer was given a number that is not finite, a negative quantity, a door or window size that is not positive, placement axes, a mapping transform or a true north that are too short or parallel, a mapping of an element that has a body or no type, a NUL in a text, a name repeated within a property or quantity set, a set name repeated on one element, a property value its type refuses (a measure outside its rule, a label or identifier over 255 characters, an enumerated value outside its items, one enumeration name with two item lists), a grid axis curve that is degenerate or not joined, or an invalid georeferencing |
| `io.ifc.write_reference_invalid` | `invalid_input` | The writer was given an element whose storey or host is not in the model or of a kind the relationship does not allow (an opening or a space is never a host of a part), an opening without a host, a mapping of an element whose type has no representation, a chain of hosts that returns to its start, or a group member that is not an element or grid of the model |
| `io.ifc.write_id_duplicate` | `invalid_input` | Two objects of the written file would have the same `GlobalId` |
| `io.ifc.write_schema_unavailable` | `unsupported` | The output schema is IFC2X3 and the generated tables are not part of the build (IFC4 needs none; IFC4X3 tables are always present) |
| `io.ifc.write_not_conformant` | `internal` | The self-check found the written file non-conformant (levels 1 to 3 against the tables of its schema); the arguments name the count and the first finding. A defect of the writer or of the schema mapping; nothing is returned |
| `io.ifc.write_view_violated` | `invalid_input` | `ViewCheck::Enforce`: the file does not satisfy the rule set of the model view |
| `io.ifc.edit_target_missing` | `not_found` | An edit names an instance, a record or a parameter that the file does not have |
| `io.ifc.edit_reference_dangling` | `conflict` | An edit would leave a reference to an instance that is not in the file: a new value refers to one, or the instance to remove is still referred to |
| `io.ifc.edit_value_invalid` | `invalid_input` | An edited value cannot be written: no records, a real that is not finite, a NUL in a text, a malformed type name, enumeration or binary, nesting deeper than 64, no instance name left, or an edited header without `FILE_DESCRIPTION`, `FILE_NAME` and `FILE_SCHEMA` first |
| `io.ifc.curve_invalid` | `corrupt_data` | A curve, alignment layout or linear placement is not evaluable: an attribute is missing or of the wrong type, a parameter is not finite, a segment list is longer than the limits allow, or a reference does not lead to a curve |
| `io.ifc.curve_unsupported` | `unsupported` | A curve type or parameter combination of an alignment is outside what the evaluator covers; the argument `kind` names it |
| `io.ifc.distance_out_of_range` | `invalid_input` | A distance along a curve lies outside the curve by more than the tolerance |
| `io.ids.invalid` | `corrupt_data` | An IDS file is not a valid IDS 1.0 document: not well-formed XML, an element or attribute outside the schema, a required element missing, a prohibited specification with requirements, or a pattern outside the pattern language; the argument `reason` names the first problem |
| `io.ids.unsupported` | `unsupported` | An IDS file uses a restriction the IDS documentation excludes (`totalDigits`, `fractionDigits`); the argument `kind` names it |
| `io.ids.schema_unavailable` | `unsupported` | The file to check is IFC2X3 or IFC4 and the generated tables are not part of the build (IFC4X3 tables are always present) |

The `io.zip.*` codes of the archive reader are returned as the `arc-io-common` section defines them.

## Alignments and linear placement as implemented

`arc_io_ifc::alignment` evaluates the curves of IFC4X3 alignments and resolves placements that are
measured along them (the alignment part of CORE-IO-015). It reads the instances through the schema
tables, so it needs an IFC4X3 file, and it converts every length to meters with the units of the
project.

### Two descriptions, evaluated separately

An `IfcAlignment` is described twice, and the module reads both so that one checks the other.

- The **representation** is an `IfcCompositeCurve` (plan), `IfcGradientCurve` (plan and heights) or
  `IfcSegmentedReferenceCurve` (plan, heights and cant) of `IfcCurveSegment`s. The parent curves
  are `IfcLine`, `IfcCircle`, `IfcClothoid`, `IfcPolynomialCurve`, `IfcSecondOrderPolynomialSpiral`,
  `IfcThirdOrderPolynomialSpiral`, `IfcSeventhOrderPolynomialSpiral`, `IfcCosineSpiral` and
  `IfcSineSpiral`. A cant segment may also have a line or a polynomial curve as parent.
- The **layout** is `IfcAlignmentHorizontal`, `IfcAlignmentVertical` and `IfcAlignmentCant` with the
  design parameters of their `IfcAlignmentSegment`s, found through `IfcRelNests` (a child alignment
  that reuses its parent's horizontal layout is followed through `IfcRelAggregates`). The horizontal
  segment types are `LINE`, `CIRCULARARC`, `CLOTHOID`, `CUBIC`, `HELMERTCURVE`, `BLOSSCURVE`,
  `COSINECURVE`, `SINECURVE` and `VIENNESEBEND`; the vertical types are `CONSTANTGRADIENT`,
  `CIRCULARARC` and `PARABOLICARC`; the cant types are all transitions of the schema. A vertical
  `CLOTHOID` is not evaluated from the layout, because its start curvature is not among the
  attributes of the segment; its representation is. The Viennese bend takes the cant layout into
  account as the schema describes it, with the bank angle in the correction term taken as `D / b`
  (the small angle form the schema gives with `sin psi ~ psi`).

`IfcFile::alignments(limits, cancel)` returns an `AlignmentCurves` per alignment with both curves
(`representation` and `layout`, each present when it can be evaluated) and a loss report for the
rest: an unsupported curve is `io.ifc.geometry_not_evaluated`, a malformed one
`io.ifc.geometry_degenerate`. `IfcFile::curve(name, ..)` builds the curve of one composite, gradient
or segmented reference curve and `IfcFile::alignment_layout_curve(alignment, ..)` the curve of one
layout; both return `io.ifc.curve_invalid` or `io.ifc.curve_unsupported` as errors.

### Evaluation

`Curve::evaluate(distance, tolerance)` returns a `Pose`: the position, the unit tangent and the
frame (X along the tangent, Y to the left, Z up, tilted toward the left by the cant angle), in meters.
A distance outside `[0, length]` by no more than `tolerance` meters is clamped to the end; any other
is `io.ifc.distance_out_of_range`. `Curve::segment_kinds(distance)` names the plan, gradient and
cant segment in effect, by the entity type of the parent curve or the layout segment type.

- **Segments.** A curve segment is its parent curve trimmed from `SegmentStart` by `SegmentLength`
  (a negative length runs the parent backward), placed so that the start point and the start tangent
  take the `Placement`. The `Position` of a parent curve therefore does not matter. The start and
  length are lengths along the parent; for an `IfcPolynomialCurve` that is the arc length. The
  distance along a composite curve is the sum of the segment lengths.
- **Spirals.** A spiral is evaluated from its heading: the polynomial spirals from the curvature
  `sum A_k^-(k+1) s^k` (with the sign of `A_k` for odd `k`) as the schema defines them, the clothoid
  from `kappa = s / (A |A|)`, the cosine spiral from `kappa = 1/A0 + cos(pi s / L) / A1` and the sine
  spiral from its heading angle (the schema gives the curvature of the sine spiral with a different
  scale than its heading angle; the heading angle is used). `L` is the length of the segment. The
  position is the integral of `(cos theta, sin theta)`, by 8-point Gauss-Legendre panels whose count
  follows the turn of the heading, split at the kink of a Helmert transition.
- **Gradient curves.** The distance is the distance along the base curve, as the schema defines the
  parameterization. The vertical segments are in the plane (distance along, height); the piece in
  effect is the last one whose placement starts at or before the distance, and the height is found
  by solving for the distance along on that piece. Past the end of the last piece the height
  continues along its end tangent.
- **Cant.** A cant layout gives, per piece, the raise of the centerline `(left + right) / 2` and the
  cross slope `(right - left) / b` over the rail head distance `b`; the shape of the change is the
  one of the segment type. The tilt is `asin` of the cross slope. In a segmented reference curve the
  parent curve of a cant segment gives the shape of the change: a spiral by its curvature function
  (clothoid linear, polynomial spirals and cosine and sine as their curvature), a line or a
  polynomial curve by its height. The deviating elevation changes from the start location of the
  segment to the location of the next, and the tilt of the `Axis` from the start axis to the next
  axis, with that fraction. The elevation adds to the height, and its slope tilts the tangent.
- **Linear placement.** `IfcFile::linear_resolver(limits, cancel, tolerance)` returns a
  `LinearResolver`, the hook for the typed views and the geometry: `curve(name)` reads and caches a
  curve (an alignment gives its axis representation, or its layout when it has none), `point(name)`
  resolves an `IfcPointByDistanceExpression` (lateral to the left, vertical up in the frame, and
  longitudinal offsets), and `placement(name)` an `IfcLinearPlacement` to a world transform,
  including its `PlacementRelTo` chain, with `Axis` and `RefDirection` taken in the frame of the
  curve. `placement_with_fallback(name)` uses the `CartesianPosition` when the curve cannot be
  evaluated. Geometry evaluation ([above](#geometry-evaluation-as-implemented)) does not call the
  resolver yet: an element with a linear placement is not placed along its curve there.

Every list is bounded by `array_length`, placement chains by the nesting limit, and a repeated
placement is `io.ifc.curve_invalid`. The cancellation token is checked per alignment, per segment and
per placement.

### Verification

`tools/ifc-oracle/alignment_compare.py <file>...` compares the frame at sampled distances with
IfcOpenShell's function item evaluator on the same curve item (for a layout, on the item of the axis
representation), and the world transform of every `IfcLinearPlacement` with
`ifcopenshell.util.placement.get_local_placement`. The samples come from `cargo run -p arc-io-ifc
--example alignment_samples <file>`. The files were the four alignment samples of the published
IFC4.3 sample set (reference curves, sectioned solids, a signal placed linearly) and 9 files written
for the check with the alignment API of the same library (every horizontal, vertical and cant
segment type, spirals of every order). The largest position deviations per segment type, in meters,
over 18,446 sampled frames (12,832 of them on curves with heights and 6,416 with cant), were:

| Segment type | Representation | Layout |
|---|---|---|
| line, circle | 1e-9, 5e-9 | 1e-9, 5e-9 |
| clothoid | 1e-6 | 1e-6 |
| second, third and seventh order polynomial spiral (Helmert, Bloss, Viennese bend) | 3e-7, 4e-7, 1e-6 | 6e-4 (Helmert), 4e-7, 1e-6 |
| cosine spiral, sine spiral | 5e-7, 5e-7 | 4e-7, 5e-7 |
| polynomial curve, `CUBIC` | 2e-7 | 2e-7 |
| vertical line, parabola, circle | 1e-6, 4e-15, 1e-6 | 1e-6, 4e-15, 1e-6 |
| cant, every shape | 1e-6 | 1e-6 |
| linear placement, 28 placements, frames to 7e-16 | 2e-7 | |

The oracle integrates spirals with an error of the order of 5e-7 m, which is the remainder of the
plan rows. The layout and the representation of a file also agree with each other to 1e-13 m except
for the Helmert transition of the file the oracle wrote: its second half starts from a heading that
is 2e-5 rad off the exact middle heading of the transition, which the layout does not have.
Differences that are not rounding:

- The tangent and frame differ by up to 2e-3 rad where a cant is present. The oracle keeps the
  tangent of the base curve; the description of `IfcSegmentedReferenceCurve` makes the slope of the
  deviating elevation part of the direction, which this module follows.
- The cosine cant of the reference-curve sample differs by up to 7.9 m at its end: the oracle does
  not reproduce the deviating elevation that the published description of that sample gives
  (0.08 at the start, 0.04 in the middle, 0 at the end), which this module does, to 1e-14 m against
  its own layout of the same alignment.
- The vertical circular arc of a layout is fixed by the horizontal length and the two gradients; the
  radius attribute is redundant and differs from the one the oracle writes by 1e-4 relative.

The tests are in `crates/arc-io-ifc/tests/alignment.rs`: closed forms for the line and the circle,
numerical integration of the heading for every spiral, the gradient and cant of a layout, linear
placements with offsets, axes and parents, units, and hostile input.

## Streaming read as implemented

`arc_io_ifc::stream` reads a physical file from a `Read` source with memory bounded by a window and
an index, not by the file (CORE-IO-017). It handles the STEP physical file; an IFC-ZIP archive is read
whole and then by `read`.

- `scan(source, limits, stream_limits, cancel, visit)` reads the source once, in chunks of 64 KiB, and
  calls `visit(&Instance, span)` for each instance as soon as it is parsed; nothing is kept but the set
  of names that detects duplicates. It returns a `StreamSummary` with the schema, the header records
  with their spans, the number of instances, the bytes read and the largest window.
- `StreamIndex::build(source, ..)` keeps, per instance, its name, the span of its source text and its
  place in the list of its entity types: a conservative estimate of 96 bytes whatever the instance
  holds, charged against `memory_bytes`. `span(name)` is the span `IfcFile::span` reports, from the
  `#` to the `;`, and `instances_of(type)` the names in file order.
- `StreamFile::open(source, ..)` couples an index with a `Read + Seek` source; `instance(name)` seeks
  to the span and parses that one statement with the parser of `read`, so the instance is the one
  `read` returns, and `instances_of(type)` parses the instances of a type in order.

A statement is found by its terminating `;` outside strings and comments, so a source may be
delivered in pieces of any size (the tests use 1 to 1,048,576 bytes). The window holds the statement
being read: a statement longer than `StreamLimits::statement_bytes` (64 MiB by default) is
`io.limit_exceeded`. The limits of `read` apply (`input_bytes`, `record_count`, `array_length`,
`string_bytes`, `nesting_depth`). A malformed file returns the same `io.ifc.*` code as `read` in the
cases tested, with the offset relative to the statement and the detail `statement_offset` with its
place in the file; after `END-ISO-10303-21;` nothing is read. The loss report and the typed views
need an `IfcFile` and are not produced by the stream.

### Verification

`cargo run --release -p arc-io-ifc --example stream_stats -- compare <file>...` compares the stream
with `read` on every file: the header, the schema, every instance, every span and the lists by type.
On all 2,256 files found on the development machine (the published IFC2X3, IFC4 and IFC4.3 samples, the
IDS test cases, the files the writer and the mutation tests produce) the results were equal, and no
file failed on one side only. The largest file, 51.7 MB and 714,501 instances, took:

| | Peak resident set | Time |
|---|---|---|
| `read` (in memory) | 534 MiB | 2.3 s |
| `StreamFile`: index, then every instance parsed on demand | 52 MiB | 2.9 s |

(release build; the stream's peak is dominated by the index; its window was 67 KiB). The tests are in
`crates/arc-io-ifc/tests/stream.rs`: equality with `read` on a file that has comments between and
inside statements, strings holding `;`, `''` and `/*`, a complex instance, two data sections, an
anchor section and trailing bytes, at several chunk sizes; a 250,000-instance file whose window stays
below 400 KB and whose index is a third of the memory of the in-memory parse; and the failures
(truncation at several places, a duplicate name, a syntax error, a statement without end, the limits,
cancellation).

## IDS as implemented

`arc_io_ifc::ids` reads Information Delivery Specification 1.0 files and checks an `IfcFile` against
them (CORE-IO-018, reading, and the checker the products use). It is written from the published schema
and documentation of IDS 1.0.

### Reading

`ids::read(bytes, limits, cancel)` reads the document with the bounded XML reader of `arc-io-common`
(no document type declaration, no entity expansion; the limits of the profile apply, and the number of
elements is bounded by `record_count`) and accepts exactly the structure of the schema: `info` with a
`title`, `specifications` with one or more `specification` (`name`, `ifcVersion` of `IFC2X3`, `IFC4`,
`IFC4X3_ADD2`, `identifier`, `description`, `instructions`), an `applicability` with `minOccurs` and
`maxOccurs`, and `requirements`. Anything else is `io.ids.invalid` with the argument `reason`; a
prohibited specification with requirements is invalid.

The six facets are read into `Facet`: entity (`name`, `predefinedType`), attribute, classification
(`system`, `value`), property (`propertySet`, `baseName`, `dataType`, `value`), material and partOf
(`relation`, nested `entity`). A requirement carries `cardinality` (`required`, `optional`,
`prohibited`) and `instructions`; an entity requirement has no cardinality and an optional partOf is
invalid. A value is a `simpleValue` or an `xs:restriction` with `enumeration`, `pattern`, the four
bounds and `length`, `minLength` and `maxLength`; `xs:annotation` inside a restriction is ignored.
`totalDigits` and `fractionDigits`, which the IDS documentation excludes, are `io.ids.unsupported`.

Patterns are compiled by `ids::regex::Pattern`, an implementation of the pattern language of XML
Schema: alternation, groups, `? * + {n} {n,} {n,m}`, `.`, classes with ranges, negation and
subtraction, the escapes `\d \s \w \i \c` and their complements, `\p{..}` for the common categories
and the single-character escapes. A pattern matches a whole string. Matching follows
the set of positions the pattern can end at, with a step budget of 2,000,000, so a hostile pattern
such as `(a+)+b` stops with no match. It recurses only as deep as groups nest, at most 64, so a
long value cannot exhaust the stack; class subtractions nest at most as deep. Group
extensions (`(?:`), back references and unknown escapes are refused when the document is read. A
backslash before any other punctuation character is taken as that character.

### Checking

`Ids::check(file, limits, cancel)` returns a `Report` with a `SpecificationResult` per
specification: its `Status`, the applicable instances, the failing instances with the requirement,
the facet and the reason, and a reason for the specification as a whole. It needs the schema tables
of the file's schema (`io.ids.schema_unavailable` when the IFC2X3 or IFC4 tables are not part of the
build). The applicability facets select the instances, the requirements are evaluated on each, and
the specification passes by its cardinality: required needs at least one applicable instance, optional
none, prohibited no applicable instance. The `ifcVersion` list is metadata and does not change a
result. The rules the checker applies, where the documentation leaves a choice:

- **Entity.** The class name is compared in upper case and exactly, subclasses do not match. The
  predefined type is the one of the type object, unless that is `NOTDEFINED`, else the one of the
  instance; `USERDEFINED` is resolved through `ElementType`, `ObjectType`, `ProcessType` or
  `ResourceType`, and the item `USERDEFINED` itself matches too. In IFC2X3 a name that the schema does
  not declare but whose `...Type` class it does (`IfcAirTerminal`) is an instance of the supertype of
  that type class that its type object has that class.
- **Attribute.** Only explicit attributes are checked; a derived or inverse attribute never passes. An
  attribute with no value, an empty string, an empty list or a logical unknown does not satisfy the
  facet; a reference satisfies a facet without value and never one with a value. When a name
  restriction matches several attributes, one is enough.
- **Values.** A string is compared exactly, with case. A number is compared as a decimal text in the
  formats of IDS (no `NaN`, no separators) with the tolerance of the IDS documentation, `1e-6`
  relative plus `1e-6` absolute, bounds included; bounds of a restriction are compared exactly. A
  boolean is `true` or `false` in lower case. Patterns and lengths apply to strings only.
- **Property.** Property sets and quantity sets come from `IfcRelDefinesByProperties`, the type's
  `HasPropertySets` (the occurrence's set of the same name replaces the type's), the material's
  `IfcMaterialProperties` and `IfcExtendedMaterialProperties`, and the predefined property sets whose
  attributes are the properties. Every matching set must hold a matching property and every
  matching property must satisfy the facet. The data type is the defined type of the value (a
  quantity has the measure of its kind; a table has two). Measure values are converted to the
  default SI units from the project's unit assignment (prefix and conversion-based units for length,
  area, volume, mass, time and plane angle) before the comparison. A list, enumeration or table
  satisfies a single value when one item does and a range when all items do; a bounded value needs
  both bounds inside the range.
- **Classification.** The system is the name of the root `IfcClassification` and the value is the
  identification of any reference on the way up to it, so `EF_25_10` matches a reference
  `EF_25_10_25`. Classifications of the occurrence override those of the type per system, and
  non-rooted resources are classified through `IfcExternalReferenceRelationship`.
- **Material.** The value matches the name or category of the material, a layer, profile or
  constituent, and the name of a layer set, profile set or constituent set; the materials are those
  of the occurrence, else those of its type.
- **PartOf.** The instance is part of an entity when that entity is reached through the relations
  `IfcRelAggregates`, `IfcRelNests`, `IfcRelContainedInSpatialStructure`, `IfcRelAssignsToGroup`,
  `IfcRelVoidsElement` and `IfcRelFillsElement`, transitively, or through the one named relation.

### Verification

`cargo run -p arc-io-ifc --example ids_testcases <directory>` runs the checker over a directory of IDS
and IFC pairs in the layout of the buildingSMART IDS test cases (`pass-`, `fail-` and `invalid-`
prefixes) and reports the agreement; an `invalid-` pair counts as agreeing when the reader rejects the
IDS or the check fails. Over the 334 pairs of the published test cases (attribute 56, classification
27, entity 33, ids 12, material 29, partOf 34, property 82, restriction 25, tolerance 36), with the
IFC2X3, IFC4 and IFC4X3 tables, all 334 agree: 187 pairs expect pass, 120 fail and 27 invalid. Of
the invalid ones 26 fail in the check and one, a prohibited specification with requirements, is
rejected by the reader. The 12 example IDS files of the same repository are all read. The first run
agreed on 300 of the 334 pairs; the differences were in the lowercase text of booleans, a name
restriction that matches several attributes, optional classifications, classification through
external references, the predefined type of a type, the IFC2X3 type mapping, the bounds of the
tolerance interval, the property sets of a type and of a material, the data type of bounded, table
and predefined values, and the escape `\/` in a pattern, which the pattern language does not list
and the reader now takes as `/`. Each was resolved to the rule in the list above.

The checker needs the schema tables of the file: without the local IFC2X3 and IFC4 tables only IFC4X3
files can be checked and the others return `io.ids.schema_unavailable`. Tests written for this project,
without the published files, are in
`crates/arc-io-ifc/tests/ids.rs` (facets, units, inheritance, cardinalities, malformed and hostile
documents) and in `ids/regex.rs` (the pattern language and the step budget).

## IFC writing as implemented

`arc-io-ifc` writes the first part of CORE-IO-016: an IFC4 physical file (ISO 10303-21 clear text)
from a neutral description of a building. `write(model, options)` takes a `WriteModel` and
`WriteOptions` and returns `WriteOutput`: the bytes of the file and a loss report. It returns bytes and
never writes a path. The model knows no product: a product maps its own objects to it. The output
schema is `WriteOptions::schema` (`OutputSchema`): IFC4 by default, IFC4X3 ADD2 or IFC2X3 TC1.

### The write model

`WriteModel` (module `write`) holds a project, a site and a building (`Spatial`: identifier and name),
the storeys (`Storey`: identifier, name, elevation), the elements, the grids (`Grid`), the groups
(`Group`), an optional georeferencing (`Georeference`), the length unit (`LengthUnit`:
meters or millimeters), the plane angle unit (`AngleUnit`: radians or degrees) and an optional true
north direction. Every length, area and volume of the model is in the length unit, squared or cubed.
The structs of the model are marked non-exhaustive and are built with their `new` constructors
(`WriteModel::new`, `Spatial::new`, `Storey::new`, `Element::new`, `Placement::new`,
`PropertySet::new`, `Property::new`, `QuantitySet::new`, `Quantity::new`, `ElementType::new`,
`MaterialLayer::new`, `LayerSetUsage::new`, `Grid::new`, `GridAxis::new`, `AxisSegment::new`,
`Group::new`, `Georeference::new`); their fields are public and set after construction.

An `Element` has an identifier, a kind (`ElementKind`: wall, slab, door, window, opening, space, roof, covering, stair, stair flight, railing, ramp, ramp flight, curtain wall, plate, member, transport element, pipe segment, furniture, sanitary terminal, light fixture, electric appliance, unitary equipment, column, beam, building element proxy), a name, a long name (spaces), the
identifier of its storey, a `Placement` relative to the storey (origin, local z axis, local x axis), an
optional `Body`, a predefined type, an operation type (doors) or partitioning type (windows), the overall
width and height (doors and windows), a host, property sets, quantity sets, the identifier of its
element type, a layer set usage (walls and slabs) and a mapping (a `Placement`: the transform of an occurrence of a type's shared geometry). A `Body` is an extrusion
(a closed polyline profile with optional holes in the plane `z = 0`, a direction and a depth) or a faceted
B-rep (vertices and polygon faces given as index loops, counterclockwise seen from outside). The host of
an opening is the element it voids (a wall, slab, door or window) and is required, because an opening
voids exactly one element; the host of a door or window is the opening it fills; walls and slabs have
no host. A chain of hosts that returns to its start, such as an opening hosted by the door that fills
it, is refused. Any element of the furniture, sanitary terminal, light fixture, electric appliance,
unitary equipment, column, beam, building element proxy, transport element and pipe segment kinds may
name as its host any element except an opening or a space; the host aggregates it (`IfcRelAggregates`).
Walls, spaces, roofs, coverings, stairs, ramps and curtain walls keep their rules: no host, or the
decomposition rules of the stair, ramp and curtain wall kinds.

`WriteModel::types` holds the element types. An `ElementType` has an identifier, the kind of its
occurrences (any kind with a type; an opening, space, stair, stair flight, railing, ramp or ramp flight
is refused), a name, a predefined type, an operation type (doors) or partitioning type (windows) and,
for walls and slabs, its `MaterialLayer`s in order: a material name, a thickness (zero for a membrane;
negative or not finite is refused), an optional layer name and an optional category. An element names
its type by identifier; a missing type or a type of another kind is refused. A `LayerSetUsage` says how
the type's layers lie in the element: the axis of the element's placement they are stacked along
(`LayerDirection::Axis2`, the local y axis across a wall, or `Axis3`, the local z axis through a
slab), whether they follow toward the positive or the negative side, and the offset of the first
layer from the reference line or plane (an offset that is not finite is refused). The type's
`property_sets` and `quantity_sets` are listed in its `HasPropertySets`; its `representation` is the
shared geometry, written as an `IfcRepresentationMap`. An element with `mapping` set uses that map
through an `IfcMappedItem` whose `MappingTarget` is the placement's transform (an
`IfcCartesianTransformationOperator3D`: the x and z axes made orthogonal, the scale one); the element
has no body of its own, and its type must have a representation.

### Structure, building services and site

`ElementKind` also has the kinds footing, pile, reinforcing bar, reinforcing mesh, element assembly,
building element part, duct segment, duct fitting, pipe fitting, air terminal, valve, damper, cable
carrier segment, cable carrier fitting, cable segment, outlet, switching device, sensor, alarm,
electric distribution board, fire suppression terminal, pump, boiler and geographic element, each
with its IFC4 entity, type entity and predefined values. Any of them may name a host, which
aggregates it; an element assembly also aggregates members and plates. A reinforcing bar takes
`BarDimensions` (nominal diameter, cross-section area, length). Under IFC2X3 an entity that schema
does not declare is not written and is reported.

- `ElementType::profile`: a named cross section (rectangle, hollow rectangle, circle, hollow circle,
  I shape or a free outline) of one material, written as an `IfcMaterialProfileSet` of the type; a
  type with layers has none.
- `Element::ports`: `IfcDistributionPort`s nested in the element (`IfcRelNests`).
  `WriteModel::connections` pairs ports (`IfcRelConnectsPorts`); a port is in at most one pair.
- `Group::kind`: a plain group, an `IfcZone` (members must be spaces) or an
  `IfcDistributionSystem` with its predefined type, which serves the building
  (`IfcRelServicesBuildings`).
- `Element::classifications`: one `IfcClassification` per system name, one
  `IfcClassificationReference` per code and its `IfcRelAssociatesClassification`.
- `Spatial::body` of the site is its representation; on the project or building it is reported.

### What is written

- Header: `FILE_DESCRIPTION` with `ViewDefinition [<view>]` (`WriteOptions::view_definition`, by default
  `DesignTransferView_V1.0`) and the implementation level `2;1`; `FILE_NAME` with the caller's file name,
  time stamp, author, organization and originating system, and `arc-io-ifc <version>` as the
  preprocessor; `FILE_SCHEMA(('IFC4'))`. No owner history is written; IFC4 makes it optional.
- Units: an `IfcUnitAssignment` of `IfcSIUnit` length, area and volume units (with the prefix `MILLI`
  for millimeters) and the plane angle unit, a radian or a degree as an `IfcConversionBasedUnit` of the
  radian.
- Contexts: one `IfcGeometricRepresentationContext` (`Model`, dimension 3, the precision
  `Tolerance::linear` in the length unit, the world coordinate system at the origin, the true north as
  a two-dimensional direction) and its `Body` subcontext (`MODEL_VIEW`).
- Spatial structure: `IfcProject`, `IfcSite`, `IfcBuilding` and one `IfcBuildingStorey` per storey,
  linked by `IfcRelAggregates`. The site is placed at the origin, the building on the site, and each
  storey on the building at its elevation.
- Elements: `IfcWall`, `IfcSlab`, `IfcRoof`, `IfcCovering`, `IfcDoor`, `IfcWindow` and `IfcOpeningElement`, each with an
  `IfcLocalPlacement` relative to its storey's placement. Every element except an opening is
  contained in its storey by one `IfcRelContainedInSpatialStructure` per storey, in model order.
  `IfcRelVoidsElement` links an opening to its host and `IfcRelFillsElement` a door or window to its
  opening.
- Spaces: `IfcSpace` with `Name` = the element's name and `LongName` = its long name. By convention
  the name holds the room number and the long name the room name; `LongName` is omitted when
  `long_name` is `None`. A space is not contained in its storey: the storey aggregates its spaces
  with one `IfcRelAggregates` (relating object the storey, `derived_id(storey, AGGREGATES, 0)`), in
  model order. `CompositionType` is `ELEMENT`; the predefined type accepts `SPACE`, `INTERNAL`,
  `EXTERNAL`, `PARKING` and `GFA` (another text is `USERDEFINED`, none is `NOTDEFINED`);
  `ElevationWithFlooring` is omitted. The body is an ordinary extrusion (the boundary profile with
  holes, depth = height); a space has no host. The caller supplies `Qto_SpaceBaseQuantities`
  (`NetFloorArea`, `GrossFloorArea`, `NetPerimeter`, `Height`, `NetVolume`) as a quantity set and
  `Pset_SpaceCommon` (for example `Reference`) as a property set. Spaces are refused and reported
  like the other elements (a number that is not finite, a NUL, an empty or flat profile).
- Roofs: `IfcRoof` is an element with its own body (a B-rep for a sloped roof) and no host; its
  predefined type accepts the values of `IfcRoofTypeEnum` (`FLAT_ROOF`, `SHED_ROOF`, `GABLE_ROOF`,
  `HIP_ROOF`, `HIPPED_GABLE_ROOF`, `GAMBREL_ROOF`, `MANSARD_ROOF`, `BARREL_ROOF`, `RAINBOW_ROOF`,
  `BUTTERFLY_ROOF`, `PAVILION_ROOF`, `DOME_ROOF`, `FREEFORM`). Its type is an `IfcRoofType` with the
  same predefined values, whose layers are written as for a slab type. The writer does not
  decompose a roof into slabs; a caller that wants roof slab parts writes them as `IfcSlab`
  elements with the predefined type `ROOF`.
- Coverings: `IfcCovering` is an element with its own body (an extrusion or a B-rep for a sloped
  covering) and no host; it may host an opening (`IfcRelVoidsElement`). Its predefined type accepts
  the values of `IfcCoveringTypeEnum` that classify a covering (`CEILING`, `FLOORING`, `CLADDING`,
  `ROOFING`, `MOLDING`, `SKIRTINGBOARD`, `INSULATION`, `MEMBRANE`, `SLEEVING`, `WRAPPING`). Its type
  is an `IfcCoveringType` with the same predefined values, whose layers are written as for a slab
  type (`ElementKind::Covering`).
- Stairs: `IfcStair` (`ElementKind::Stair`) with the `PredefinedType` values of `IfcStairTypeEnum`
  (`STRAIGHT_RUN_STAIR`, `QUARTER_TURN_STAIR` for an L, `HALF_TURN_STAIR` for a U and the others;
  another text is `USERDEFINED`, none is `NOTDEFINED`). The parts of a stair are the elements whose
  `host` is that stair: `IfcStairFlight` (`ElementKind::StairFlight`), a landing (an `IfcSlab` with
  the predefined type `LANDING`) and an `IfcRailing` (`ElementKind::Railing`). Per stair with parts
  the writer adds one `IfcRelAggregates` (relating object the stair, `derived_id(stair, AGGREGATES, 0)`)
  listing the parts in model order; a part is decomposed, so it is not in the storey's
  `IfcRelContainedInSpatialStructure`, while the stair, a flight or railing without a host and a
  slab without a host are. A stair, flight or railing has no element type, and a host of another
  kind than a stair is refused. A flight writes `NumberOfRisers`, `NumberOfTreads`, `RiserHeight` and
  `TreadLength` from `Element::flight` (`FlightDimensions`; both lengths positive, in the length
  unit; omitted when `None`) and its `PredefinedType` from `IfcStairFlightTypeEnum` (`STRAIGHT`,
  `WINDER`, `SPIRAL`, `CURVED`, `FREEFORM`). A railing's `PredefinedType` takes `IfcRailingTypeEnum`
  (`HANDRAIL`, `GUARDRAIL`, `BALUSTRADE`); a railing is a part of a stair only when its host names
  one, and is contained in its storey otherwise. Bodies, placements (relative to the storey for
  every part), property sets and quantity sets (for example `Qto_StairFlightBaseQuantities` and
  `Qto_RailingBaseQuantities` with `Length`) are written as for the other elements.
- Generic aggregation: an element of the kinds listed above (furniture to building element proxy, transport
  element and pipe segment) with a `host` is a part of that host, whatever the host's kind (except an
  opening or a space). The writer adds one `IfcRelAggregates` per host with parts
  (`derived_id(host, AGGREGATES, 0)`, parts in model order), and a part is not in the storey's
  `IfcRelContainedInSpatialStructure`. A chain of hosts that returns to its start, and a host that is not
  in the model, are refused.
- Ramps and curtain walls decompose like stairs. The writer's rule is general: a stair, a ramp
  or a curtain wall (a decomposing container) aggregates the elements that name it as their `host`
  (`IfcRelAggregates`, `derived_id(container, AGGREGATES, 0)`, parts in model order), and a part is not
  in the storey's `IfcRelContainedInSpatialStructure`; a part without a host is contained. Allowed
  hosts: a landing (`IfcSlab`) and a railing, a stair or a ramp; `StairFlight`, a stair;
  `RampFlight`, a ramp; `Plate` and `Member`, a curtain wall; another host is
  `io.ifc.write_reference_invalid`.
  - `IfcRamp` (`ElementKind::Ramp`): `PredefinedType` of `IfcRampTypeEnum` (`STRAIGHT_RUN_RAMP`,
    `TWO_STRAIGHT_RUN_RAMP`, `QUARTER_TURN_RAMP`, `TWO_QUARTER_TURN_RAMP`, `HALF_TURN_RAMP`,
    `SPIRAL_RAMP`; another text is `USERDEFINED`, none `NOTDEFINED`). `IfcRampFlight`
    (`ElementKind::RampFlight`): `IfcRampFlightTypeEnum` (`STRAIGHT`, `SPIRAL`); IFC4 gives it no
    riser or tread attributes, so `Element::flight` is ignored and quantities
    (`Qto_RampFlightBaseQuantities`) are the caller's quantity sets. Neither has an element type.
  - `IfcCurtainWall` (`ElementKind::CurtainWall`, `USERDEFINED` or `NOTDEFINED`), `IfcPlate`
    (`ElementKind::Plate`: `CURTAIN_PANEL`, `SHEET`) and `IfcMember` (`ElementKind::Member`:
    `BRACE`, `CHORD`, `COLLAR`, `MEMBER`, `MULLION`, `PLATE`, `POST`, `PURLIN`, `RAFTER`, `STRINGER`,
    `STRUT`, `STUD`). Plates, members and curtain walls have element types (`IfcPlateType`,
    `IfcMemberType`, `IfcCurtainWallType`, written like the other types; their layers are reported,
    not written).
- Furniture, sanitary terminals, light fixtures, electric appliances, unitary equipment, columns, beams
  and building element proxies: `IfcFurniture` (`ElementKind::Furniture`, `IfcFurnitureTypeEnum`: `CHAIR`,
  `TABLE`, `DESK`, `BED`, `FILECABINET`, `SHELF`, `SOFA`), `IfcSanitaryTerminal` (`SanitaryTerminal`,
  `IfcSanitaryTerminalTypeEnum`: `BATH`, `BIDET`, `CISTERN`, `SHOWER`, `SINK`, `SANITARYFOUNTAIN`,
  `TOILETPAN`, `URINAL`, `WASHHANDBASIN`, `WCSEAT`), `IfcLightFixture` (`LightFixture`:
  `POINTSOURCE`, `DIRECTIONSOURCE`, `SECURITYLIGHTING`), `IfcElectricAppliance` (`ElectricAppliance`:
  `DISHWASHER`, `ELECTRICCOOKER`, `FREESTANDINGELECTRICHEATER`, `FREESTANDINGFAN`,
  `FREESTANDINGWATERHEATER`, `FREESTANDINGWATERCOOLER`, `FREEZER`, `FRIDGE_FREEZER`, `HANDDRYER`,
  `KITCHENMACHINE`, `MICROWAVE`, `PHOTOCOPIER`, `REFRIGERATOR`, `TUMBLEDRYER`, `VENDINGMACHINE`,
  `WASHINGMACHINE`), `IfcUnitaryEquipment` (`UnitaryEquipment`: `AIRHANDLER`, `AIRCONDITIONINGUNIT`,
  `DEHUMIDIFIER`, `SPLITSYSTEM`, `ROOFTOPUNIT`), `IfcColumn` (`Column`: `COLUMN`, `PILASTER`), `IfcBeam`
  (`Beam`: `BEAM`, `JOIST`, `HOLLOWCORE`, `LINTEL`, `SPANDREL`, `T_BEAM`) and `IfcBuildingElementProxy`
  (`BuildingElementProxy`: `COMPLEX`, `ELEMENT`, `PARTIAL`, `PROVISIONFORVOID`, `PROVISIONFORSPACE`).
  Each takes the `PredefinedType` of its IFC4 enumeration (another text is `USERDEFINED`, none is
  `NOTDEFINED`) and is contained in its storey unless it has a host (see generic aggregation below). Each
  has an element type (`IfcFurnitureType`, `IfcSanitaryTerminalType`, `IfcLightFixtureType`,
  `IfcElectricApplianceType`, `IfcUnitaryEquipmentType`, `IfcColumnType`, `IfcBeamType`,
  `IfcBuildingElementProxyType`). The writer never writes a proxy in place of a kind that the output
  schema or the model lacks: such an element is reported as not written. `IfcFurnitureType` requires
  `AssemblyPlace` in IFC4; the writer writes `NOTDEFINED`, as the model has no value for it.
- Transport elements and pipe segments: `IfcTransportElement` (`ElementKind::TransportElement`,
  `IfcTransportElementTypeEnum`: `ELEVATOR`, `ESCALATOR`, `MOVINGWALKWAY`, `CRANEWAY`, `LIFTINGGEAR`)
  and `IfcPipeSegment` (`ElementKind::PipeSegment`, `IfcPipeSegmentTypeEnum`: `CULVERT`,
  `FLEXIBLESEGMENT`, `RIGIDSEGMENT`, `GUTTER`, `SPOOL`) are contained in their storey and have no
  host; their types are `IfcTransportElementType` and `IfcPipeSegmentType` (layers reported, not
  written).
- Grids: `Grid { id, name, storey, placement, axes_u, axes_v, axes_w, predefined_type }` is written as an
  `IfcGrid` placed relative to its storey and contained in it (`IfcRelContainedInSpatialStructure`, after
  the storey's elements), after the elements. `UAxes` and `VAxes` need at least one axis, `WAxes` is
  omitted when empty; each `GridAxis { tag, curve, same_sense }` is an `IfcGridAxis` (`AxisTag` omitted
  when empty, `SameSense` from the field). The curve (`AxisCurve`, two dimensions, in the plane of the
  grid's placement) is `Line { start, end }`, an `IfcPolyline` of two points (at least the linear
  tolerance apart), `Polyline(points)`, an `IfcPolyline` of two or more points (consecutive points at
  least the linear tolerance apart), `Composite(segments)`, or `Arc { center, radius, start_angle, end_angle }`, an `IfcTrimmedCurve` of an
  `IfcCircle` at an `IfcAxis2Placement2D`, trimmed by `IfcParameterValue`s (the angles are in radians in
  the model and written in the plane angle unit of the project), counterclockwise with
  `SenseAgreement` true (radius above the linear tolerance, sweep above the angular tolerance and at
  most a full turn); a clockwise or reversed axis is an arc with `same_sense` false. A composite is an
  `IfcCompositeCurve` (`SelfIntersect` unknown) of `IfcCompositeCurveSegment`s, one per `AxisSegment
  { curve, same_sense }` whose curve is a line, polyline or arc (a nested composite is refused);
  each segment must start within the linear tolerance of where the previous one ends, taking
  `same_sense` false as running the curve backward. Every segment is `CONTINUOUS` except the last,
  which is `DISCONTINUOUS` unless it ends at the start of the first (a closed curve), as the
  continuity rule of `IfcCompositeCurve` requires. A value that is
  not finite or outside these bounds is `io.ifc.write_value_invalid`, a storey that is not in the
  model `io.ifc.write_reference_invalid`. The representation is an `IfcShapeRepresentation`
  `FootPrint` / `GeometricCurveSet` in an `IfcGeometricRepresentationSubContext` `FootPrint` (added
  only when the model has grids) holding one `IfcGeometricCurveSet` of the axis curves, which are
  shared with the axes. `PredefinedType` takes `IfcGridTypeEnum` (`RECTANGULAR`, `RADIAL`,
  `TRIANGULAR`, `IRREGULAR`; another text is `USERDEFINED`).
- Element types: `IfcWallType`, `IfcSlabType`, `IfcRoofType`, `IfcCoveringType`, `IfcPlateType`, `IfcMemberType`, `IfcCurtainWallType`, `IfcDoorType`, `IfcWindowType` and the types of the kinds listed above, after the
  elements, in model order, with the rules of the predefined type below (the text of a user-defined
  predefined type is the `ElementType` attribute) and, for doors and windows, the operation or
  partitioning type; `ParameterTakesPrecedence` is omitted. Each type's property and quantity sets are
  written before it and listed in `HasPropertySets` (an empty set is reported and not listed); no
  `IfcRelDefinesByProperties` relates them. A type with a representation gets one `IfcRepresentationMap`
  (`MappingOrigin` the identity, `MappedRepresentation` the body's `IfcShapeRepresentation`) in its
  `RepresentationMaps`, written before the elements; an occurrence with `mapping` gets an `IfcMappedItem`
  in a `MappedRepresentation` shape. Each type with at least one occurrence gets one `IfcRelDefinesByType`
  (`derived_id(type, TYPED, 0)`) listing its occurrences in model order; a type without occurrences is
  written alone.
- Materials: each wall, slab or roof type with layers gets an `IfcMaterialLayerSet` named after the type,
  of one `IfcMaterialLayer` per layer (the `IfcMaterial`, the thickness, `IsVentilated` unknown, the
  layer name and category; one `IfcMaterial` per distinct material name in the file), associated
  with the type by an `IfcRelAssociatesMaterial` (`derived_id(type, MATERIAL, 0)`). Each element
  with a layer set usage whose type has a layer set gets an `IfcMaterialLayerSetUsage` (the set, the
  direction `AXIS2` or `AXIS3`, the sense `POSITIVE` or `NEGATIVE`, the offset, no reference
  extent) associated with it by an `IfcRelAssociatesMaterial` (`derived_id(element, MATERIAL, 0)`).
- Types: the predefined type, compared in upper case with the values IFC4 defines for the kind, is
  written as given; another text is written as `USERDEFINED` with the text as `ObjectType`; no value
  is `NOTDEFINED`. A door's `OperationType` and a window's `PartitioningType` follow the same rule with
  `UserDefinedOperationType` and `UserDefinedPartitioningType`. Doors and windows write `OverallHeight`
  and `OverallWidth`.
- Bodies: an `IfcProductDefinitionShape` with one `IfcShapeRepresentation` (`Body`) in the `Body`
  subcontext. An extrusion is `SweptSolid`: an `IfcExtrudedAreaSolid` of an
  `IfcArbitraryClosedProfileDef`, or of an `IfcArbitraryProfileDefWithVoids` when it has holes, whose
  curves are closed `IfcPolyline`s (the last point is the first point's instance). A last profile point
  equal to the first is dropped before writing. A B-rep is `Brep`: an `IfcFacetedBrep` of one
  `IfcClosedShell` whose faces are `IfcFace`s with one `IfcFaceOuterBound` of an `IfcPolyLoop`.
- Property sets: an `IfcPropertySet` of `IfcPropertySingleValue`s and `IfcPropertyEnumeratedValue`s
  with no unit (the project units apply). A `PropertyValue` is `Label`, `Identifier` (both at most
  255 characters), `Text`, `Integer`, `Real`, `Boolean`, `Logical` (unknown is `None`), `Length`,
  `Area`, `Volume`, `Measure(Measure, value)` or `Enumerated { enumeration, items, values }`. A
  `Measure` names the defined type: length, positive length, non-negative length, area, volume, plane
  angle, positive plane angle, ratio, positive ratio, normalised ratio, count, thermal transmittance,
  thermodynamic temperature, power, pressure, volumetric flow rate, mass, mass density, area
  density, time, illuminance, linear velocity, heat flux density, planar force and monetary measure.
  Its rule is checked (`Measure::accepts`): positive measures are above zero, the non-negative length
  is zero or more, the normalised ratio lies from 0 to 1, and every value is finite. Plane angles are
  given in radians and written in the plane angle unit of the project. An enumerated value writes its
  chosen items as `IfcLabel`s and refers to an `IfcPropertyEnumeration` of its name and items, written
  once per name (the name is unique in a file); the items must be distinct and the chosen ones among
  them, and one name with two item lists is refused. The constructors `PropertyValue::measure`,
  `real`, `label`, `identifier` and `enumerated` refuse what the writer refuses
  (`PropertyValue::check`), so a caller learns of an invalid value where it builds it. Quantity sets:
  an `IfcElementQuantity` of `IfcQuantityLength`, `IfcQuantityArea`, `IfcQuantityVolume`,
  `IfcQuantityCount`, `IfcQuantityWeight` (kilograms) and `IfcQuantityTime` (seconds); a value must
  be finite and not negative. Each set is assigned to its element by its own
  `IfcRelDefinesByProperties`. The sets the writer tests produce under template names match their
  templates (`IfcFile::check_property_sets`).
- Groups: each `Group { id, name, description, object_type, members }` is an `IfcGroup` after the
  grids, and its members (elements and grids of the model, each written once in model order) are
  assigned to it by one `IfcRelAssignsToGroup` (`derived_id(group, GROUP, 0)`); an empty group is
  written alone, and a member that is not an element or grid of the model is
  `io.ifc.write_reference_invalid`.
- Georeferencing: with `WriteModel::georeference`, an `IfcMapConversion` from the model context to an
  `IfcProjectedCRS` (`Name`, `Description`, `GeodeticDatum`, `VerticalDatum`, `MapProjection`,
  `MapZone`, the map unit an `IfcSIUnit` metre) with `Eastings`, `Northings`, `OrthogonalHeight` in
  meters, `XAxisAbscissa` and `XAxisOrdinate` from the normalized `x_axis` and the positive `Scale`;
  the optional values are omitted when `None`. A value that is not finite, an empty reference system
  name, a text over 255 characters, a zero x axis or a scale that is not positive is
  `io.ifc.write_value_invalid`.

### Encoding and determinism

- Instances are numbered from `#1` in the order they are written, and the same model and options give
  the same bytes. The writer reads no clock and no random source.
- Strings keep printable ASCII, double the apostrophe and the backslash, and write every other
  character, control characters included, in `\X2\...\X0\` runs of four uppercase hexadecimal digits
  per character; characters above U+FFFF are written in `\X4\...\X0\` runs of eight digits per
  character. A NUL character is refused.
- Reals always have a point and are written in their shortest form that reads back to the same value:
  `1.`, `0.25`. Magnitudes below `1E-3` or from `1E15` up use an exponent with a sign and at least two
  digits: `1.E-05`, `1.E+20`. Negative zero is written as `0.`; a value that is not finite is refused.
- Enumerations are written between dots, typed values as `IFCLABEL('...')`, omitted values as `$` and
  the derived attributes of the subcontext and of `IfcSIUnit` as `*`.

### GlobalIds

`global_id(uuid)` writes a 128-bit identifier as the 22-character `GlobalId`: the first character holds
the two most significant bits and each following character the next six bits, in the IFC alphabet
`0-9`, `A-Z`, `a-z`, `_`, `$`. The project, site, building, storeys and elements take their `GlobalId`
from the identifier the caller gives (for a product, the value of its `ObjectId`), so the same object
has the same `GlobalId` in every export. The relationships and the property and quantity sets the
writer adds take a version 8 UUID from `derived_id(owner, role, index)`: the identifier of their object,
a role number of the module `role` and the index of the set (0 for a relationship), so they are stable
too and never equal a version 7 identifier. The roles are `AGGREGATES` 1, `CONTAINS` 2, `VOIDS` 3,
`FILLS` 4, `PROPERTY_SET` 5, `PROPERTY_REL` 6, `QUANTITY_SET` 7, `QUANTITY_REL` 8, `TYPED` 10
(the type relationship of an element type), `MATERIAL` 11 (the material association of a type or
an element) and `GROUP` 12 (the assignment to a group). Element types take their `GlobalId` from the caller's identifier. `INSERT_OPENING` 9
is for the caller: a product whose door or window has no opening object of its own derives the
opening's identifier from the insert's with this role and index 0. The roles from `CALLER_FIRST`
(`0x10000`) up are never used by the writer. Two objects with the same `GlobalId` are refused with
`io.ifc.write_id_duplicate`.

### Limits and errors

Each instance counts against `record_count`, each string against `string_bytes`, each list against
`array_length`, parenthesized nesting against `nesting_depth`, and the size of the output against
`memory_bytes` when it is set; the failure is `io.limit_exceeded` naming the limit. Cancellation is
checked before each element. Invalid input is refused with the `io.ifc.write_*` codes of the error-code
table: numbers that are not finite, negative quantities, door or window sizes that are not positive,
placement axes or a true north not longer than the square root of the `f64` machine epsilon (about
1.5E-8, below which the angle of a direction is not defined), placement axes parallel within
`Tolerance::angular`, repeated names within a set or among the property and quantity sets of one
element, storeys, hosts or element types that are missing or of the wrong kind, openings without a
host, chains of hosts that return to their start, negative layer thicknesses and layer set usage
offsets that are not finite.

### Output schemas, self-check, IFC-ZIP and model views

The writer builds every record in an IFC4 layout (attribute names in order, `write/layout.rs`; a test
compares it with the IFC4 tables where they are generated). IFC4 output (the default) writes the
values as built: its bytes do not depend on the tables and are pinned by tests. For `OutputSchema::Ifc4x3`
and `OutputSchema::Ifc2x3` every record is rebuilt by attribute name through the tables of the
output schema, so the order and the number of attributes, derived positions (`*`), required
attributes and enumeration items come from the tables. IFC4X3 tables are part of every build; IFC2X3
tables are generated locally, and without them an IFC2X3 write returns `io.ifc.write_schema_unavailable`.

Differences handled by the mapping, and what is reported when the schema cannot carry the model:

| Model content | IFC4X3 ADD2 | IFC2X3 TC1 |
|---|---|---|
| `IfcProperty.Description` | `Specification` | `Description` |
| Door and window types | `IfcDoorType`, `IfcWindowType` | `IfcDoorStyle`, `IfcWindowStyle` (operation and construction; the required `ConstructionType`, `ParameterTakesPrecedence` and `Sizeable` get neutral values, `io.ifc.write_default_supplied`) |
| `PredefinedType` of roofs, stairs, ramps, transport elements and spaces | same | `ShapeType`, `OperationType`, `InteriorOrExteriorSpace`; of walls, doors, windows, plates, members, curtain walls, openings, grids and stair and ramp flights: no attribute (`io.ifc.write_attribute_unrepresentable`) |
| Enumeration item the schema lacks | `NOTDEFINED` (`io.ifc.write_value_unrepresentable`) | the same |
| Roof types, pipe segments, georeferencing (`IfcMapConversion`) | written | not written (`io.ifc.write_entity_unrepresentable`) |
| Measure types (`IfcNonNegativeLengthMeasure`, `IfcAreaDensityMeasure`) | written | the nearest wider type, or the property is not written (`io.ifc.write_entity_unrepresentable`) |
| `Qto_` quantity sets | written under their name | written as `BaseQuantities` (`io.ifc.write_set_renamed`) |
| Owner history | optional, not written | required: one `IfcOwnerHistory` from the options' author, organization and time stamp |
| `IfcMaterialLayer` name, category, priority; `IfcMaterial` description, category; quantity `Formula` | written | not written (reported when set) |

Self-check: after writing, a file whose schema has tables (IFC4X3 always) is read back and checked at
conformance levels 1 to 3. `WriteOptions::self_check` is `SelfCheck::Fail` (default: a finding fails
the write with `io.ifc.write_not_conformant`), `Report` (the findings are in `WriteOutput::findings`)
or `Off`. A check that cannot run within the limits is reported as `io.ifc.write_self_check_skipped`.

`WriteOptions::container` is `Container::Step` or `Container::Zip`: an IFC-ZIP archive with one
deflated `.ifc` entry named after `file_name` (`model.ifc` otherwise), written by `ifc_zip`.

`WriteOptions::view_check` is `ViewCheck::Off` (the `view_definition` text is written as given),
`Report(view)` or `Enforce(view)` with a `ModelView`: `ReferenceView` allows tessellated face sets,
mapped items, bounding boxes and annotation curves as representation items; `DesignTransferView` adds
extrusions, revolutions, B-reps, clipping results and swept disks. Both allow the building products
the writer produces; a product outside the list is a finding. The findings are `ViewFinding`s with the
codes `io.ifc.view_representation_not_allowed`, `io.ifc.view_entity_not_allowed` and
`io.ifc.view_schema_unsupported` (IFC2X3 has neither view). The header names `ReferenceView_V1.2` or
`DesignTransferView_V1.0` only when the file passes; otherwise it holds `ViewDefinition []`.

| Code | Finding |
|---|---|
| `io.ifc.view_representation_not_allowed` | A shape representation holds an item the view does not exchange |
| `io.ifc.view_entity_not_allowed` | A placed product is not one the view exchanges |
| `io.ifc.view_schema_unsupported` | The view is not defined for the output schema |

### Spatial elements

`Spatial` (project, site, building) and `Storey` carry `long_name`, `description`, `actors`,
`property_sets` and `quantity_sets`; `Spatial` also has `phase` (project) and `address` (an `Address`,
written as `IfcPostalAddress` for a site or building). An `Actor` (identifier, name, `Party`
organization or person, optional role) is written as `IfcActor` with an `IfcActorRole` and one
`IfcRelAssignsToActor` (role number `role::ACTOR`). A phase on a site or building and an address on
the project are reported as `io.ifc.write_attribute_unrepresentable`.

### What is not written

The loss report (direction `export`) counts the elements as mapped and reports `io.ifc.not_written`,
with the element's `GlobalId` as the source and the entity that was not written as the record kind, for:

- an extrusion whose profile or a hole has fewer than three points or no area (its area divided by the
  diagonal of its bounding box, its mean width, is not above `Tolerance::linear` in meters), whose depth
  in meters is not above `Tolerance::linear`, or whose direction is too short or within
  `Tolerance::angular` of the profile plane (`IFCEXTRUDEDAREASOLID`); the element is written without a
  representation;
- a B-rep without faces or with a face of fewer than three vertices, an index outside the vertices or a
  repeated index (`IFCFACETEDBREP`); a last index equal to the first closes the loop and is dropped
  first; the element is written without a representation;
- an empty property set (`IFCPROPERTYSET`) or quantity set (`IFCELEMENTQUANTITY`);
- the layers of a door or window type (`IFCMATERIALLAYERSET`), with the type's `GlobalId`;
- a layer set usage of an element whose type has no layer set, or that has no type
  (`IFCMATERIALLAYERSETUSAGE`).

The loss report counts the element types as mapped too.

The writer does not check that a profile is simple (a self-intersecting profile with area is written),
that holes lie inside the outer loop, or that a B-rep is closed and planar. It writes no materials other than layer sets,
space boundaries, axis representations, owner history (except IFC2X3), classification, zones, bounded, list, table,
reference or complex property values, or other element kinds.

### Verification

The tests read every written file back with `read`, `typed_views` and `geometry`: a house of four walls
(three extrusions and one B-rep), a slab with a hole, and a door and a window filling openings in two
walls, on two storeys. The spatial structure, the containment, the `GlobalId`s, the voids and fills, the
property and quantity sets and the body volumes (6.0 m³ for a 10 × 0.2 × 3 m wall, 15.8 m³ for the slab)
are compared with the model; `geometry` subtracts the prism openings of the walls by default, so a wall loses the volume of its door or window.
The same house with a layered wall type, a slab type with a membrane layer and door and window types
reads back with its type assignments, layer sets, layers and layer set usages, and the refusals of
type references and layer values are checked. `tests/write_kinds.rs` reads back the kinds of the
ArchBuilder families with their types and predefined values, the type property and quantity sets, the
mapped items with their transforms (volumes and bounds) and the generic aggregation through hosts, and
checks the refusals of invalid mappings and hosts.
The out-of-process oracle of the [interchange architecture](../architecture/interchange.md) is not part
of the gate. `tools/ifc-oracle` (see its [README](../../tools/ifc-oracle/README.md)) validates every file
the writer tests produce with IfcOpenShell and the EXPRESS rules and compares per-product volume, area
and bounding box with `IfcFile::geometry`; `ARC_IFC_DUMP=<directory>` makes the tests write those files
(`tools/ifc-oracle/run_all.sh` runs the whole check).
