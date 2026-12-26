//! What the mapper of this crate does not read from the library's document: the entity kinds
//! without a mapping, the objects with the layouts, the dimension styles, the classes, the view
//! tables and the extended data. The library writes the document as DXF text in memory and the
//! DXF reader reads that text, so these records come in the form they have in a DXF file and with
//! the handles of the DWG file.

use std::collections::HashMap;
use std::io::{Error as IoError, Write};

use acadrust::types::DxfVersion;
use acadrust::{CadDocument, DxfWriter};
use arc_base::{Cancel, Limits, Result};
use arc_io_dxf::model::{Class, DimStyle, Entity, EntityKind, Object, Table, Tables};
use arc_io_dxf::{Handle, ReadOptions};

/// The records of the document that the mapper takes over instead of dropping them.
#[derive(Default)]
pub(crate) struct Detail {
    entities: HashMap<Handle, Entity>,
    pub(crate) dim_styles: Option<Table<DimStyle>>,
    /// The tables of the viewports, views and coordinate systems; the others are `None`.
    pub(crate) views: Tables,
    pub(crate) objects: Vec<Object>,
    pub(crate) classes: Vec<Class>,
}

impl Detail {
    /// Reads the records, or `None` when the library or the DXF reader refuses the text: the drawing
    /// is then mapped without them and the report counts them as dropped.
    ///
    /// # Errors
    /// `base.cancelled`.
    pub(crate) fn of(
        document: &CadDocument,
        limits: &Limits,
        cancel: &Cancel,
    ) -> Result<Option<Self>> {
        let mut text = Bounded {
            bytes: Vec::new(),
            limit: usize::try_from(limits.decompressed_bytes).unwrap_or(usize::MAX),
            cancel,
        };
        // The newest version, so that no record is left out and the text is Unicode.
        let written = DxfWriter::new(document)
            .with_version(DxfVersion::AC1032)
            .write_to_writer(&mut text);
        cancel.check()?;
        if written.is_err() {
            return Ok(None);
        }
        // The text is no input of the caller; it counts against the decompressed size.
        let mut options = ReadOptions::with_limits(Limits {
            input_bytes: limits.decompressed_bytes,
            ..*limits
        });
        options.cancel = cancel.clone();
        let read = arc_io_dxf::read(&text.bytes, &mut options);
        cancel.check()?;
        let Ok(read) = read else { return Ok(None) };
        let drawing = read.drawing;
        let members = drawing.blocks.into_iter().flat_map(|b| b.entities);
        let entities = drawing.entities.into_iter().chain(members);
        Ok(Some(Self {
            entities: entities.filter_map(|e| Some((e.source_id()?, e))).collect(),
            dim_styles: drawing.tables.dimstyles,
            views: Tables {
                vports: drawing.tables.vports,
                views: drawing.tables.views,
                ucs: drawing.tables.ucs,
                ..Tables::default()
            },
            objects: drawing.objects,
            classes: drawing.classes,
        }))
    }

    /// Takes the entity with `handle`. A mesh stays dropped,
    /// because the library was told to read none of its faces.
    pub(crate) fn take(&mut self, handle: Option<Handle>) -> Option<Entity> {
        let entity = self.entities.remove(&handle?)?;
        (entity.kind.type_name() != "MESH").then_some(entity)
    }
}

/// Whether the entity is kept as the groups of its record, not as typed values.
pub(crate) fn is_preserved(entity: &Entity) -> bool {
    matches!(entity.kind, EntityKind::Preserved(_))
}

/// A buffer that refuses to grow past a limit and to be written after a cancellation.
struct Bounded<'a> {
    bytes: Vec<u8>,
    limit: usize,
    cancel: &'a Cancel,
}

impl Write for Bounded<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.bytes.len().saturating_add(buf.len()) > self.limit || self.cancel.check().is_err() {
            return Err(IoError::other("limit or cancellation"));
        }
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
