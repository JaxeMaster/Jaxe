pub(crate) use jaxe_canvas::paint::*;

/// A PNG of the canvas with each pixel's alpha (straight, not premultiplied) when it has one.
#[cfg(test)]
pub(crate) fn png_with_alpha(image: &Canvas, alpha: Option<&[u8]>) -> Vec<u8> {
    use libdeflater::{CompressionLvl, Compressor, crc32};

    fn chunk(output: &mut Vec<u8>, kind: &[u8; 4], bytes: &[u8]) {
        output.extend((bytes.len() as u32).to_be_bytes());
        let start = output.len();
        output.extend_from_slice(kind);
        output.extend_from_slice(bytes);
        output.extend(crc32(&output[start..]).to_be_bytes());
    }

    let mut output = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = Vec::new();
    header.extend((image.width as u32).to_be_bytes());
    header.extend((image.height as u32).to_be_bytes());
    // Truecolour, or truecolour with alpha.
    header.extend([8, if alpha.is_some() { 6 } else { 2 }, 0, 0, 0]);
    chunk(&mut output, b"IHDR", &header);
    let mut raw = Vec::with_capacity((image.width * 4 + 1) * image.height);
    for (y, row) in image.pixels.chunks_exact(image.width).enumerate() {
        raw.push(0);
        match alpha {
            None => raw.extend_from_slice(row.as_flattened()),
            Some(alpha) => {
                for (pixel, &a) in row.iter().zip(&alpha[y * image.width..]) {
                    raw.extend(pixel);
                    raw.push(a);
                }
            }
        }
    }
    let mut compressor = Compressor::new(CompressionLvl::default());
    let mut compressed = vec![0; compressor.zlib_compress_bound(raw.len())];
    let length = compressor.zlib_compress(&raw, &mut compressed).unwrap();
    chunk(&mut output, b"IDAT", &compressed[..length]);
    chunk(&mut output, b"IEND", &[]);
    output
}
