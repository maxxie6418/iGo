//! File-format handling uses the same image codecs already linked by Slint.
//! No file URL, external preview service or network-backed renderer is used.
use super::{INVALID, Picture, Revision, TOO_BIG, UNAVAILABLE, raster};
use crate::platform::files::{scope, shell};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use std::{fs::File, io::Cursor, os::unix::fs::MetadataExt};

impl Revision {
    pub(super) fn read(file: &File, dir: bool) -> Result<Self, &'static str> {
        let meta = file.metadata().map_err(|_| UNAVAILABLE)?;
        if !scope::readable(&meta) {
            return Err(UNAVAILABLE);
        }
        Ok(Self {
            changed: (meta.mtime() as u64)
                .wrapping_mul(1_000_000_000)
                .wrapping_add(meta.mtime_nsec() as u64),
            bytes: meta.len(),
            linked: !dir && (meta.nlink() != 1 || !shell::plain_file(file)),
        })
    }
}

pub(super) fn local_time(ticks: u64) -> String {
    let seconds = (ticks as i64).div_euclid(1_000_000_000);
    let mut out = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: localtime_r writes the caller's buffer only on success.
    let t = unsafe {
        if libc::localtime_r(&seconds, out.as_mut_ptr()).is_null() {
            return "未知".into();
        }
        out.assume_init()
    };
    format!(
        "{:04}/{:02}/{:02} {:02}:{:02}",
        t.tm_year + 1900,
        t.tm_mon + 1,
        t.tm_mday,
        t.tm_hour,
        t.tm_min
    )
}

pub(super) fn decode(encoded: &[u8], png: bool) -> Result<Picture, &'static str> {
    let format = if png {
        if !encoded.starts_with(b"\x89PNG\r\n\x1a\n") || !encoded.ends_with(b"IEND\xaeB\x60\x82") {
            return Err(INVALID);
        }
        ImageFormat::Png
    } else {
        if !encoded.starts_with(b"\xff\xd8\xff") || !encoded.windows(2).any(|b| b == b"\xff\xd9") {
            return Err(INVALID);
        }
        ImageFormat::Jpeg
    };
    let mut reader = ImageReader::with_format(Cursor::new(encoded), format);
    let mut limits = Limits::default();
    limits.max_alloc = Some(160 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|_| INVALID)?;
    let (w, h) = decoder.dimensions();
    let (width, height) = raster(w, h).ok_or(TOO_BIG)?;
    let orientation = decoder.orientation().map_err(|_| INVALID)?;
    let mut result = DynamicImage::from_decoder(decoder).map_err(|_| INVALID)?;
    if (w, h) != (width, height) {
        result = result.thumbnail_exact(width, height);
    }
    result.apply_orientation(orientation);
    let dimensions = if width != height && result.width() == height {
        format!("{h} × {w}")
    } else {
        format!("{w} × {h}")
    };
    Ok(Picture {
        width: result.width(),
        height: result.height(),
        dimensions,
        rgba: result.into_rgba8().into_raw(),
    })
}

#[test]
fn only_png_and_jpeg_are_accepted_and_sized_before_decode() {
    assert!(raster(0, 1).is_none());
    assert!(raster(8192, 8192).is_none());
    for (png, format) in [(true, ImageFormat::Png), (false, ImageFormat::Jpeg)] {
        let mut data = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(128, 1024)
            .write_to(&mut data, format)
            .unwrap();
        let bytes = data.into_inner();
        let picture = decode(&bytes, png).unwrap();
        assert_eq!(picture.dimensions, "128 × 1024");
        assert_eq!((picture.width, picture.height), (64, 512));
        assert!(decode(&bytes, !png).is_err());
        assert!(decode(&bytes[..bytes.len() / 2], png).is_err());
    }
}
