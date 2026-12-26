//! An optional mark that gives every sent copy its own checksum.
//!
//! WeChat is told the MD5 of each plaintext copy, so sending one picture twice reports the
//! same MD5 twice. With `AGENT_WECHAT_UNIQUE_MEDIA=1`, a short comment goes into each JPEG and
//! PNG and an ignored box onto each MP4. Pixels, frames and sound stay the same. The mark
//! depends only on the send job, so making the copies again gives the same bytes.
use super::images::ImageCopies;

/// Whether new sends are marked. Jobs already prepared keep the choice made for them.
pub(super) fn enabled() -> bool {
    std::env::var_os("AGENT_WECHAT_UNIQUE_MEDIA").is_some_and(|v| v == "1")
}

/// `bytes` with the mark of the send `job`. A format this can't extend is returned unchanged.
pub(super) fn mark(bytes: Vec<u8>, job: &str) -> Vec<u8> {
    let tag = &super::digest(format!("media-mark:{job}").as_bytes())[..16];
    let place = if bytes.starts_with(b"\xff\xd8") {
        jpeg_place(&bytes).map(|at| (at, jpeg_comment(tag)))
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        png_place(&bytes).map(|at| (at, png_comment(tag)))
    } else if bytes.get(4..8) == Some(b"ftyp") && whole_boxes(&bytes) {
        Some((bytes.len(), free_box(tag)))
    } else {
        None
    };
    let mut bytes = bytes;
    if let Some((at, extra)) = place {
        bytes.splice(at..at, extra);
    }
    bytes
}

pub(super) fn mark_image(copies: ImageCopies, job: &str) -> ImageCopies {
    ImageCopies {
        original: copies.original.map(|bytes| mark(bytes, job)),
        standard: mark(copies.standard, job),
        thumbnail: mark(copies.thumbnail, job),
    }
}

/// After the leading APPn segments: JFIF and EXIF have to stay first.
fn jpeg_place(bytes: &[u8]) -> Option<usize> {
    let mut at = 2;
    while let Some(&[0xff, 0xe0..=0xef, high, low]) = bytes.get(at..at + 4) {
        at += 2 + usize::from(u16::from_be_bytes([high, low]));
    }
    (bytes.get(at) == Some(&0xff)).then_some(at)
}

fn jpeg_comment(tag: &str) -> Vec<u8> {
    let length = (tag.len() + 2) as u16;
    [&b"\xff\xfe"[..], &length.to_be_bytes(), tag.as_bytes()].concat()
}

/// Before the IEND chunk.
fn png_place(bytes: &[u8]) -> Option<usize> {
    let mut at = 8usize;
    loop {
        let head = bytes.get(at..at.checked_add(8)?)?;
        if &head[4..] == b"IEND" {
            return Some(at);
        }
        let length = u32::from_be_bytes(head[..4].try_into().ok()?) as usize;
        at = at.checked_add(length)?.checked_add(12)?;
    }
}

fn png_comment(tag: &str) -> Vec<u8> {
    let body = [&b"tEXtComment\0"[..], tag.as_bytes()].concat();
    let length = (body.len() - 4) as u32;
    let crc = crc32fast::hash(&body);
    [&length.to_be_bytes()[..], &body, &crc.to_be_bytes()].concat()
}

/// Whether the top-level boxes end exactly at the end of the file. A last box of size 0
/// reaches to the end of the file and would swallow anything appended.
fn whole_boxes(bytes: &[u8]) -> bool {
    let mut at = 0usize;
    while at < bytes.len() {
        let Some(head) = bytes.get(at..at + 8) else {
            return false;
        };
        let size = match u32::from_be_bytes([head[0], head[1], head[2], head[3]]) {
            1 => match bytes.get(at + 8..at + 16) {
                Some(long) => u64::from_be_bytes(long.try_into().unwrap()),
                None => return false,
            },
            size => u64::from(size),
        };
        let next = usize::try_from(size).ok().and_then(|n| at.checked_add(n));
        match next {
            Some(next) if size >= 8 => at = next,
            _ => return false,
        }
    }
    at == bytes.len()
}

fn free_box(tag: &str) -> Vec<u8> {
    let length = (tag.len() + 8) as u32;
    [&length.to_be_bytes()[..], b"free", tag.as_bytes()].concat()
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, ImageFormat, RgbImage};
    use std::io::Cursor;

    fn encoded(format: ImageFormat) -> Vec<u8> {
        let image = RgbImage::from_fn(40, 30, |x, y| image::Rgb([x as u8 * 5, y as u8 * 7, 90]));
        let mut out = Cursor::new(vec![]);
        DynamicImage::ImageRgb8(image)
            .write_to(&mut out, format)
            .unwrap();
        out.into_inner()
    }

    #[test]
    fn a_marked_image_has_other_bytes_and_the_same_pixels() {
        for format in [ImageFormat::Jpeg, ImageFormat::Png] {
            let plain = encoded(format);
            let marked = mark(plain.clone(), "one");
            assert_ne!(marked, plain);
            assert_eq!(marked, mark(plain.clone(), "one"));
            assert_ne!(marked, mark(plain.clone(), "two"));
            wechat_protocol::media::inspect_image(&marked).unwrap();
            assert_eq!(
                image::load_from_memory(&marked).unwrap().to_rgb8(),
                image::load_from_memory(&plain).unwrap().to_rgb8()
            );
        }
    }

    #[test]
    fn an_mp4_gains_an_ignored_box_and_anything_else_is_left_alone() {
        let mp4 = b"\0\0\0\x10ftypisom\0\0\0\0\0\0\0\x0cmdatabcd".to_vec();
        let marked = mark(mp4.clone(), "one");
        assert!(marked.starts_with(&mp4) && whole_boxes(&marked));
        assert_eq!(&marked[mp4.len() + 4..mp4.len() + 8], b"free");
        // The last box is open-ended, or the file is cut short.
        let open = b"\0\0\0\x10ftypisom\0\0\0\0\0\0\0\0mdatabcd".to_vec();
        let cut = mp4[..mp4.len() - 1].to_vec();
        for other in [
            open,
            cut,
            b"GIF89a".to_vec(),
            b"\xff\xd8".to_vec(),
            b"\x89PNG\r\n\x1a\n".to_vec(),
        ] {
            assert_eq!(mark(other.clone(), "one"), other);
        }
    }
}
