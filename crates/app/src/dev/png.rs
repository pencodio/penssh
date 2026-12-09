//! A minimal PNG writer for preview screenshots: 8-bit RGBA, stored (uncompressed) deflate
//! blocks. Enough for comparing screens; no image crate needed.

use std::io::Write;
use std::path::Path;

/// Writes an RGBA image as a PNG file.
///
/// * `path` - the file to write.
/// * `width` - the image width in pixels.
/// * `height` - the image height in pixels.
/// * `rgba` - 4 bytes per pixel, rows top to bottom.
///
/// Returns an error when the image is too large for PNG or the file cannot be written.
pub fn write_rgba(path: &Path, width: usize, height: usize, rgba: &[u8]) -> std::io::Result<()> {
    let mut raw = Vec::with_capacity(rgba.len() + height);
    let row_bytes = width * 4;
    for row in 0..height {
        raw.push(0); // filter: none
        raw.extend_from_slice(&rgba[row * row_bytes..(row + 1) * row_bytes]);
    }

    let mut file = Vec::new();
    file.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);

    let mut header = Vec::new();
    header.extend_from_slice(&to_u32(width)?.to_be_bytes());
    header.extend_from_slice(&to_u32(height)?.to_be_bytes());
    header.extend_from_slice(&[8, 6, 0, 0, 0]); // 8 bits, RGBA, deflate, no filter, no interlace
    write_chunk(&mut file, b"IHDR", &header)?;
    write_chunk(&mut file, b"IDAT", &zlib_stored(&raw))?;
    write_chunk(&mut file, b"IEND", &[])?;

    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let mut output = std::fs::File::create(path)?;
    output.write_all(&file)
}

/// Converts a size to the 32-bit number PNG stores.
///
/// * `value` - the size.
///
/// Returns the number, or an error when it does not fit in 32 bits.
fn to_u32(value: usize) -> std::io::Result<u32> {
    u32::try_from(value).map_err(|_| std::io::Error::other("the image is too large for PNG"))
}

/// Appends one chunk with its length and CRC.
///
/// * `file` - the PNG bytes so far.
/// * `kind` - the chunk type, such as `IHDR`.
/// * `data` - the chunk data.
///
/// Returns an error when the data is too large for one chunk.
fn write_chunk(file: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) -> std::io::Result<()> {
    file.extend_from_slice(&to_u32(data.len())?.to_be_bytes());
    let start = file.len();
    file.extend_from_slice(kind);
    file.extend_from_slice(data);
    let crc = crc32(&file[start..]);
    file.extend_from_slice(&crc.to_be_bytes());
    Ok(())
}

/// Wraps data in a zlib stream of stored deflate blocks.
fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut output = vec![0x78, 0x01];
    let mut chunks = data.chunks(65535).peekable();
    if chunks.peek().is_none() {
        output.extend_from_slice(&[1, 0, 0, 0xFF, 0xFF]);
    }
    while let Some(chunk) = chunks.next() {
        let last = if chunks.peek().is_none() { 1 } else { 0 };
        output.push(last);
        // Chunks are at most 65 535 bytes, so the length always fits.
        let length = u16::try_from(chunk.len()).unwrap_or(u16::MAX);
        output.extend_from_slice(&length.to_le_bytes());
        output.extend_from_slice(&(!length).to_le_bytes());
        output.extend_from_slice(chunk);
    }
    output.extend_from_slice(&adler32(data).to_be_bytes());
    output
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let mut first = 1u32;
    let mut second = 0u32;
    for byte in data {
        first = (first + u32::from(*byte)) % 65521;
        second = (second + first) % 65521;
    }
    (second << 16) | first
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_and_adler_match_known_values() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
    }
}
