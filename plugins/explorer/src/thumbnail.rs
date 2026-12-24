//! Read only the optional first settings member. Explorer must never resolve
//! project references, start the editor or deserialize the rest of the file.
use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::read::ZlibDecoder;
use std::io::{BufRead, BufReader, Cursor, Read};

const PREFIX: &[u8] = br#"{"settings":{"thumbnail":""#;
const MAX_PNG: usize = 320 * 1024;
const MAX_JSON_PREFIX: usize = 512 * 1024;
const MAX_SIDE: u32 = 640;

pub struct Image {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

pub fn read(mut stream: impl Read) -> Option<Image> {
    let mut header = [0; 16];
    stream.read_exact(&mut header).ok()?;
    if &header[..8] != b"M3WE\r\n\x1a\n" || header[8..12] != 2u32.to_le_bytes() {
        return None;
    }
    let len = u32::from_le_bytes(header[12..16].try_into().ok()?) as usize;
    // Cap both the compressed input (including empty deflate blocks) and
    // the number of bytes the inflater may return.
    let limit = len.min(MAX_JSON_PREFIX);
    let mut z = ZlibDecoder::new(stream.take(MAX_JSON_PREFIX as u64)).take(limit as u64);
    let mut prefix = [0; PREFIX.len()];
    z.read_exact(&mut prefix).ok()?;
    if prefix != PREFIX {
        return None;
    }
    let mut encoded = Vec::new();
    let mut value = BufReader::new(z.take((MAX_PNG.div_ceil(3) * 4 + 1) as u64));
    value.read_until(b'"', &mut encoded).ok()?;
    if encoded.pop() != Some(b'"') {
        return None;
    }
    let bytes = STANDARD.decode(&encoded).ok()?;
    if bytes.len() > MAX_PNG || bytes.len() < 33 {
        return None;
    }
    decode(&bytes)
}

fn decode(bytes: &[u8]) -> Option<Image> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_limits(png::Limits {
        bytes: 6 * 1024 * 1024,
    });
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let header = decoder.read_header_info().ok()?;
    let (width, height) = (header.width, header.height);
    if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) {
        return None;
    }
    let mut reader = decoder.read_info().ok()?;
    if reader.info().animation_control.is_some() {
        return None;
    }
    let count = (width * height) as usize;
    let size = reader.output_buffer_size()?;
    if size > count * 4 {
        return None;
    }
    let mut pixels = vec![0; size];
    let info = reader.next_frame(&mut pixels).ok()?;
    if (info.width, info.height) != (width, height) || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    let mut bgra = Vec::with_capacity(count * 4);
    use png::ColorType::*;
    for pixel in pixels[..info.buffer_size()].chunks_exact(info.color_type.samples()) {
        let (r, g, b, a) = match (info.color_type, pixel) {
            (Rgba, &[r, g, b, a]) => (r, g, b, a),
            (Rgb, &[r, g, b]) => (r, g, b, 255),
            (GrayscaleAlpha, &[v, a]) => (v, v, v, a),
            (Grayscale, &[v]) => (v, v, v, 255),
            _ => return None,
        };
        let pm = |c: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
        bgra.extend_from_slice(&[pm(b), pm(g), pm(r), a]);
    }
    (bgra.len() == count * 4).then_some(Image {
        width,
        height,
        bgra,
    })
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use flate2::{Compression, write::ZlibEncoder};
    use std::io::Write;

    pub(crate) fn file(w: u32, h: u32) -> Vec<u8> {
        let mut pixels = vec![];
        let mut e = png::Encoder::new(&mut pixels, w, h);
        e.set_color(png::ColorType::Rgba);
        let mut out = e.write_header().unwrap();
        out.write_image_data(&[40, 80, 252, 128].repeat((w * h) as usize))
            .unwrap();
        out.finish().unwrap();
        packet(
            &[
                PREFIX,
                STANDARD.encode(&pixels).as_bytes(),
                br#""},"more":{}}"#,
            ]
            .concat(),
        )
    }
    fn packet(content: &[u8]) -> Vec<u8> {
        let mut bytes = b"M3WE\r\n\x1a\n".to_vec();
        bytes.extend(2u32.to_le_bytes());
        bytes.extend((content.len() as u32).to_le_bytes());
        let mut z = ZlibEncoder::new(bytes, Compression::fast());
        z.write_all(content).unwrap();
        z.finish().unwrap()
    }
    #[test]
    fn reads_first_thumbnail_only() {
        let file = file(640, 360);
        let img = read(&file[..]).unwrap();
        assert_eq!((img.width, img.height), (640, 360));
        assert_eq!(&img.bgra[..4], &[126, 40, 20, 128]);
        let mut bad = file.clone();
        bad[8] = 3;
        assert!(read(&bad[..]).is_none());
        bad[8] = 2;
        bad[12..16].copy_from_slice(&20u32.to_le_bytes());
        assert!(read(&bad[..]).is_none());
        assert!(read(&file[..28]).is_none());
    }
    #[test]
    fn rejects_missing_malformed_or_large_images() {
        assert!(read(&file(641, 1)[..]).is_none());
        assert!(read(&file(1, 641)[..]).is_none());
        assert!(
            read(&packet(br#"{"model":"external","settings":{"thumbnail":"AA=="}}"#)[..]).is_none()
        );
        assert!(read(&packet(&[PREFIX, b"///!\"}}"].concat())[..]).is_none());
        assert!(read(&packet(&[PREFIX, &vec![b'A'; MAX_JSON_PREFIX]].concat())[..]).is_none());
    }
}
