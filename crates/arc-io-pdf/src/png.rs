//! A PNG file of 8-bit RGBA pixels, as an SVG document embeds it.

use arc_base::bitmap::Bitmap;

/// The compression level, fixed so that equal documents give equal bytes.
const LEVEL: u8 = 6;

fn crc(parts: [&[u8]; 2]) -> u32 {
    let mut crc = u32::MAX;
    for byte in parts.into_iter().flatten() {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 * (crc & 1));
        }
    }
    !crc
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) -> Option<()> {
    out.extend(u32::try_from(data.len()).ok()?.to_be_bytes());
    out.extend(kind);
    out.extend(data);
    out.extend(crc([kind, data]).to_be_bytes());
    Some(())
}

/// The file; `None` when the pixels do not fit one chunk.
pub(crate) fn encode(image: &Bitmap) -> Option<Vec<u8>> {
    let mut header = Vec::with_capacity(13);
    header.extend(image.width().to_be_bytes());
    header.extend(image.height().to_be_bytes());
    // Eight bits a channel, RGBA, and the only methods there are; not interlaced.
    header.extend([8, 6, 0, 0, 0]);
    let stride = usize::try_from(image.width()).ok()?.checked_mul(4)?;
    let mut rows = Vec::with_capacity(image.rgba().len() + image.rgba().len() / stride);
    for row in image.rgba().chunks_exact(stride) {
        rows.push(0); // No filter.
        rows.extend(row);
    }
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut out, b"IHDR", &header)?;
    let data = miniz_oxide::deflate::compress_to_vec_zlib(&rows, LEVEL);
    chunk(&mut out, b"IDAT", &data)?;
    chunk(&mut out, b"IEND", &[])?;
    Some(out)
}

/// `bytes` in base 64.
pub(crate) fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let at = |i: usize| u32::from(group.get(i).copied().unwrap_or(0));
        let bits = at(0) << 16 | at(1) << 8 | at(2);
        for i in 0..4_usize {
            let digit = (bits >> (18 - 6 * i)) & 63;
            out.push(match DIGITS.get(digit as usize) {
                Some(d) if i <= group.len() => char::from(*d),
                _ => '=',
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_is_read_back_and_base64_is_padded() {
        let image = Bitmap::new(2, 1, vec![1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
        let read = image::load_from_memory(&encode(&image).unwrap()).unwrap();
        assert_eq!(read.to_rgba8().into_raw(), image.rgba());
        assert_eq!(
            ["", "f", "fo", "foo"].map(|t| base64(t.as_bytes())),
            ["", "Zg==", "Zm8=", "Zm9v"]
        );
    }
}
