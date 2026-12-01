//! Fixtures composed in the tests: physical files as string literals, and ZIP archives written
//! byte by byte.

#![allow(dead_code, reason = "each test file uses part of the fixtures")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::cast_possible_truncation,
    reason = "test data"
)]

use arc_io_common::crc32::checksum;

/// Writes a file a test produced to `$ARC_IFC_DUMP/<name>` for the oracle in `tools/ifc-oracle`
/// (`ARC_IFC_OUT` is the older name of the variable). Does nothing when neither is set.
///
/// The file must pass the conformance checker without a finding wherever the schema tables exist:
/// every file a test writes is conformant unless the test says otherwise with
/// [`dump_nonconformant`].
pub fn dump(name: &str, bytes: &[u8]) {
    assert_conformant(name, bytes);
    dump_nonconformant(name, bytes);
}

/// Checks every level of the conformance checker on a file; nothing is checked without tables. A
/// file checked through the IFC4X3 fallback is not held to the rules of its own schema, which can
/// differ (IFC4X3 declares `IfcCountMeasure` as an integer, IFC4 as a number).
pub fn assert_conformant(name: &str, bytes: &[u8]) {
    let file = arc_io_ifc::read(bytes, &mut arc_io_ifc::ReadOptions::default())
        .unwrap()
        .file;
    let result = file
        .conformance(&arc_base::Limits::DEFAULT, &arc_base::Cancel::new())
        .unwrap();
    if result.schema.is_some() && result.source == arc_io_ifc::TablesSource::Own {
        assert!(result.findings.is_empty(), "{name}: {:?}", result.findings);
        assert_eq!(result.failed(), 0, "{name}");
    }
}

/// Writes a file like [`dump`] without requiring it to be conformant.
pub fn dump_nonconformant(name: &str, bytes: &[u8]) {
    let Some(dir) = std::env::var_os("ARC_IFC_DUMP").or_else(|| std::env::var_os("ARC_IFC_OUT"))
    else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(name), bytes).unwrap();
}

/// The minimal project in the given schema identifier: a project, a site, a building, two
/// storeys, a space, two walls with a type, a property set with one property of each kind, and an
/// element quantity set with one quantity of each kind. IFC2X3 has no `Formula` attribute on the
/// quantities and no `SetPointValue` on the bounded value, so its body is the IFC4 body with those
/// lines in the IFC2X3 layout. The views read the same logical tree from both layouts.
pub fn project(schema: &str) -> String {
    let body = if schema.starts_with("IFC2X3") {
        BODY.to_owned()
            .replace(BOUNDED_4, BOUNDED_2X3)
            .replace(QUANTITY_4[0], QUANTITY_2X3[0])
            .replace(QUANTITY_4[1], QUANTITY_2X3[1])
            .replace(QUANTITY_4[2], QUANTITY_2X3[2])
            .replace(QUANTITY_4[3], QUANTITY_2X3[3])
            .replace(QUANTITY_4[4], QUANTITY_2X3[4])
            .replace(QUANTITY_4[5], QUANTITY_2X3[5])
    } else {
        BODY.to_owned()
    };
    format!(
        "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION(('ViewDefinition []'),'2;1');\n\
FILE_NAME('project.ifc','2026-01-01T00:00:00',(''),(''),'','','');\n\
FILE_SCHEMA(('{schema}'));\nENDSEC;\nDATA;\n{body}ENDSEC;\nEND-ISO-10303-21;\n"
    )
}

/// The IFC4 and IFC4X3 layouts of the bounded value and the quantities, and their IFC2X3 forms.
const BOUNDED_4: &str =
    "#24=IFCPROPERTYBOUNDEDVALUE('Thickness',$,IFCREAL(300.),IFCREAL(100.),#30,IFCREAL(200.));\n";
const BOUNDED_2X3: &str =
    "#24=IFCPROPERTYBOUNDEDVALUE('Thickness',$,IFCREAL(300.),IFCREAL(100.),#30);\n";
const QUANTITY_4: [&str; 6] = [
    "#40=IFCQUANTITYLENGTH('Length',$,#30,IFCLENGTHMEASURE(2500.),$);\n",
    "#41=IFCQUANTITYAREA('GrossArea',$,$,IFCAREAMEASURE(12.5),$);\n",
    "#42=IFCQUANTITYVOLUME('Volume',$,$,IFCVOLUMEMEASURE(1.25),$);\n",
    "#43=IFCQUANTITYCOUNT('Count',$,$,IFCCOUNTMEASURE(4),$);\n",
    "#44=IFCQUANTITYWEIGHT('Weight',$,$,IFCMASSMEASURE(250.),$);\n",
    "#45=IFCQUANTITYTIME('Time',$,$,IFCTIMEMEASURE(3600.),$);\n",
];
const QUANTITY_2X3: [&str; 6] = [
    "#40=IFCQUANTITYLENGTH('Length',$,#30,IFCLENGTHMEASURE(2500.));\n",
    "#41=IFCQUANTITYAREA('GrossArea',$,$,IFCAREAMEASURE(12.5));\n",
    "#42=IFCQUANTITYVOLUME('Volume',$,$,IFCVOLUMEMEASURE(1.25));\n",
    "#43=IFCQUANTITYCOUNT('Count',$,$,IFCCOUNTMEASURE(4));\n",
    "#44=IFCQUANTITYWEIGHT('Weight',$,$,IFCMASSMEASURE(250.));\n",
    "#45=IFCQUANTITYTIME('Time',$,$,IFCTIMEMEASURE(3600.));\n",
];

const BODY: &str = "\
#1=IFCPROJECT('0YvctVUKr0kugbFTf53O9L',$,'Demo Project','Project description',$,$,$,$,$);
#2=IFCSITE('1Xk3kqQ3T1A8E0J5sG9Uy0',$,'Site A',$,$,$,$,$,$,$,$,$,$,$);
#3=IFCBUILDING('2Hb4dC2sD0mW1nKxT9z0dP',$,'Building A',$,$,$,$,$,$,$,$,$);
#4=IFCBUILDINGSTOREY('3Gf5dE3tE1nX2pLyU0A1eQ',$,'Ground',$,$,$,$,$,$,0.);
#5=IFCBUILDINGSTOREY('4Hg6eF4uF2oY3qMzV1B2fR',$,'First',$,$,$,$,$,$,3000.);
#6=IFCSPACE('5Jh7fG5vG3pZ4rNaW2C3gS',$,'Room 1',$,$,$,$,$,$,$,$);
#7=IFCWALLTYPE('6Ki8gH6wH4qA5sObX3D4hT',$,'Brick wall',$,$,$,$,$,$,.NOTDEFINED.);
#8=IFCWALL('7Lj9hJ7xJ5rB6tPcY4E5iU',$,'Wall A','North elevation',$,$,$,$,$);
#9=IFCWALL('8Mk0iK8yK6sC7uQdZ5F6jV',$,'Wall B',$,$,$,$,$,$);
#10=IFCRELAGGREGATES('9Nl1jL9zL7tD8vReA6G7kW',$,$,$,#1,(#2));
#11=IFCRELAGGREGATES('AOm2kM0AM8uE9wSfB7H8lX',$,$,$,#2,(#3));
#12=IFCRELAGGREGATES('BPn3lN1BN9vF0xTgC8I9mY',$,$,$,#3,(#4,#5));
#13=IFCRELAGGREGATES('CQo4mO2CO0wG1yUhD9J0nZ',$,$,$,#4,(#6));
#14=IFCRELCONTAINEDINSPATIALSTRUCTURE('DRp5nP3DP1xH2zViE0K1oA',$,$,$,(#8,#9),#5);
#15=IFCRELDEFINESBYTYPE('ESq6oQ4EQ2yI3AWjF1L2pB',$,$,$,(#8,#9),#7);
#16=IFCPROPERTYSET('FTr7pR5FR3zJ4BXkG2M3qC',$,'Pset_WallCommon',$,(#20,#21,#22,#23,#24));
#17=IFCRELDEFINESBYPROPERTIES('GUs8qS6GS4AK5CYlH3N4rD',$,$,$,(#8,#9),#16);
#18=IFCELEMENTQUANTITY('HVt9rT7HT5BL6DZmI4O5sE',$,'Qto_WallBaseQuantities',$,$,(#40,#41,#42,#43,#44,#45));
#19=IFCRELDEFINESBYPROPERTIES('IWu0sU8IU6CM7EAnJ5P6tF',$,$,$,(#8,#9),#18);
#20=IFCPROPERTYSINGLEVALUE('IsExternal',$,IFCBOOLEAN(.T.),$);
#21=IFCPROPERTYSINGLEVALUE('FireRating',$,IFCLABEL('2HR'),$);
#22=IFCPROPERTYENUMERATEDVALUE('Finish',$,(IFCLABEL('Paint'),IFCLABEL('Tile')),$);
#23=IFCPROPERTYLISTVALUE('Layers',$,(IFCREAL(1.5),IFCREAL(2.5)),$);
#24=IFCPROPERTYBOUNDEDVALUE('Thickness',$,IFCREAL(300.),IFCREAL(100.),#30,IFCREAL(200.));
#30=IFCSIUNIT(*,.LENGTHUNIT.,.MILLI.,.METRE.);
#40=IFCQUANTITYLENGTH('Length',$,#30,IFCLENGTHMEASURE(2500.),$);
#41=IFCQUANTITYAREA('GrossArea',$,$,IFCAREAMEASURE(12.5),$);
#42=IFCQUANTITYVOLUME('Volume',$,$,IFCVOLUMEMEASURE(1.25),$);
#43=IFCQUANTITYCOUNT('Count',$,$,IFCCOUNTMEASURE(4),$);
#44=IFCQUANTITYWEIGHT('Weight',$,$,IFCMASSMEASURE(250.),$);
#45=IFCQUANTITYTIME('Time',$,$,IFCTIMEMEASURE(3600.),$);
";

/// The CRC-32 and size fields of an archive entry.
fn le16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn le32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

/// One archive entry: its name, its compression method (0 stored, 8 deflated), the payload as
/// stored in the archive, and the original data the CRC and the size describe.
pub struct Entry<'a> {
    pub name: &'a str,
    pub method: u16,
    pub payload: &'a [u8],
    pub original: &'a [u8],
}

/// A ZIP archive of entries, valid: CRCs and sizes describe the original data.
pub fn zip_entries(entries: &[Entry<'_>]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for entry in entries {
        let offset = out.len() as u32;
        let crc = checksum(entry.original);
        let size = entry.original.len() as u32;
        let packed = entry.payload.len() as u32;
        le32(&mut out, 0x0403_4B50);
        le16(&mut out, 20);
        le16(&mut out, 0);
        le16(&mut out, entry.method);
        le16(&mut out, 0);
        le16(&mut out, 0);
        le32(&mut out, crc);
        le32(&mut out, packed);
        le32(&mut out, size);
        le16(&mut out, entry.name.len() as u16);
        le16(&mut out, 0);
        out.extend_from_slice(entry.name.as_bytes());
        out.extend_from_slice(entry.payload);

        le32(&mut central, 0x0201_4B50);
        le16(&mut central, 20);
        le16(&mut central, 20);
        le16(&mut central, 0);
        le16(&mut central, entry.method);
        le16(&mut central, 0);
        le16(&mut central, 0);
        le32(&mut central, crc);
        le32(&mut central, packed);
        le32(&mut central, size);
        le16(&mut central, entry.name.len() as u16);
        le16(&mut central, 0);
        le16(&mut central, 0);
        le16(&mut central, 0);
        le16(&mut central, 0);
        le32(&mut central, 0);
        le32(&mut central, offset);
        central.extend_from_slice(entry.name.as_bytes());
    }
    let central_offset = out.len() as u32;
    let central_size = central.len() as u32;
    out.extend_from_slice(&central);
    le32(&mut out, 0x0605_4B50);
    le16(&mut out, 0);
    le16(&mut out, 0);
    le16(&mut out, entries.len() as u16);
    le16(&mut out, entries.len() as u16);
    le32(&mut out, central_size);
    le32(&mut out, central_offset);
    le16(&mut out, 0);
    out
}

/// A ZIP archive of stored entries: `(name, data)`. A name that ends in `/` with empty data is a
/// directory entry. The archive is valid: CRCs and sizes are correct.
pub fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let stored: Vec<Entry<'_>> = entries
        .iter()
        .map(|(name, data)| Entry {
            name,
            method: 0,
            payload: data,
            original: data,
        })
        .collect();
    zip_entries(&stored)
}

/// A raw DEFLATE stream of fixed Huffman codes: one literal `a` and `matches` back-references of
/// length 258 at distance 1. It inflates to `1 + 258 * matches` bytes from about two bytes per
/// match, so an archive entry of it is small when packed and large when unpacked. Returns the
/// stream and the bytes it inflates to.
pub fn deflated_run(matches: usize) -> (Vec<u8>, Vec<u8>) {
    struct Bits {
        out: Vec<u8>,
        used: u32,
    }
    impl Bits {
        // Extra bits and block fields go in least significant bit first.
        fn put(&mut self, value: u32, count: u32) {
            for bit in 0..count {
                if self.used.is_multiple_of(8) {
                    self.out.push(0);
                }
                let last = self.out.len() - 1;
                self.out[last] |= (((value >> bit) & 1) as u8) << (self.used % 8);
                self.used += 1;
            }
        }
        // Huffman codes go most significant bit first.
        fn code(&mut self, code: u32, length: u32) {
            for bit in (0..length).rev() {
                self.put((code >> bit) & 1, 1);
            }
        }
    }
    let mut bits = Bits {
        out: Vec::new(),
        used: 0,
    };
    bits.put(1, 1); // final block
    bits.put(1, 2); // fixed Huffman codes
    bits.code(0x91, 8); // literal 'a' (97): 0x30 + 97
    for _ in 0..matches {
        bits.code(0xC5, 8); // length 258 (symbol 285)
        bits.code(0, 5); // distance 1 (distance code 0)
    }
    bits.code(0, 7); // end of block (symbol 256)
    let mut original = vec![b'a'];
    for _ in 0..matches {
        original.extend(std::iter::repeat_n(b'a', 258));
    }
    (bits.out, original)
}
