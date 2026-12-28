//! File preview never resolves a URL or passes a path to an image handler.
//! Only the verified handle of the selected result can supply bytes.
use super::scope::{Checks, Identity, UNAVAILABLE};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};
#[cfg(target_os = "macos")]
#[path = "../macos/files/preview.rs"]
mod native;
#[cfg(target_os = "macos")]
use native::{decode, local_time};
#[cfg(windows)]
use std::os::windows::{fs::MetadataExt, io::AsRawHandle};
#[cfg(windows)]
use windows::{
    Graphics::Imaging::{
        BitmapAlphaMode, BitmapDecoder, BitmapPixelFormat, BitmapTransform, ColorManagementMode,
        ExifOrientationMode,
    },
    Storage::Streams::{DataWriter, InMemoryRandomAccessStream},
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
};
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, GetFileInformationByHandle,
    },
    System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTimeEx},
};

const MAX_TEXT: u64 = 4096;
const MAX_ENCODED: u64 = 16 * 1024 * 1024;
const MAX_EDGE: u32 = 8192;
const MAX_PIXELS: u32 = 32_000_000;
const RASTER: u32 = 512;
const TOO_BIG: &str = "图片过大，仅显示属性";
const INVALID: &str = "无法解码这张图片";
const CHANGED: &str = "文件已变更，请重新选择";
const CANCELLED: &str = "已取消预览";

pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub dimensions: String,
    pub rgba: Vec<u8>,
}

pub enum Content {
    Icon,
    Text(String),
    Image(Picture),
    Message(&'static str),
}

pub struct Details {
    pub kind: String,
    pub size: String,
    pub modified: String,
    pub content: Content,
    pub revision: Revision,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Revision {
    changed: u64,
    bytes: u64,
    linked: bool,
}

#[cfg(windows)]
impl Revision {
    fn read(file: &File, dir: bool) -> Result<Self, &'static str> {
        let meta = file.metadata().map_err(|_| UNAVAILABLE)?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: info receives the fixed-length fields of this open handle.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0
            || !super::scope::listable(meta.file_attributes())
        {
            return Err(UNAVAILABLE);
        }
        Ok(Self {
            changed: meta.last_write_time(),
            bytes: meta.file_size(),
            linked: !dir
                && (info.nNumberOfLinks != 1
                    || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0),
        })
    }
}

/// A visible preview polls only the selected item's metadata. Repeated checks
/// neither decode it again nor read other candidates.
pub fn read(
    roots: &[PathBuf],
    path: &Path,
    dir: bool,
    identity: Identity,
    previous: Option<Revision>,
    cancelled: impl Fn() -> bool,
) -> Result<Option<Details>, &'static str> {
    if cancelled() {
        return Err(CANCELLED);
    }
    #[cfg(target_os = "macos")]
    let _policy = super::scope::NoDownload::enter().ok_or(UNAVAILABLE)?;
    let mut checks = Checks::new(roots);
    let (real, mut file) = checks.verified(path, dir, identity).ok_or(UNAVAILABLE)?;
    let revision = Revision::read(&file, dir)?;
    if previous == Some(revision) {
        return Ok(None);
    }
    let ext = real
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let (kind, size) = if dir {
        ("文件夹".into(), String::new())
    } else {
        (file_kind(&ext), pretty_size(revision.bytes))
    };
    let content = if dir || !super::can_open(&real, false) {
        Content::Icon
    } else if revision.linked {
        Content::Message("链接或云文件，仅显示属性")
    } else if cancelled() {
        return Err(CANCELLED);
    } else {
        match ext.as_str() {
            "txt" | "md" | "log" | "csv" | "tsv" => {
                let buf = read_bytes(&mut file, revision.bytes.min(MAX_TEXT), &cancelled)?;
                match excerpt(&buf, revision.bytes > MAX_TEXT) {
                    Some(text) if text.trim().is_empty() => Content::Message("空白文本"),
                    Some(text) => Content::Text(text),
                    None => Content::Message("仅支持 UTF-8 纯文本"),
                }
            }
            "png" | "jpeg" | "jpg" if revision.bytes > MAX_ENCODED => Content::Message(TOO_BIG),
            "png" | "jpeg" | "jpg" => {
                let buf = read_bytes(&mut file, revision.bytes, &cancelled)?;
                if cancelled() {
                    return Err(CANCELLED);
                }
                match decode(&buf, ext == "png") {
                    Ok(picture) => Content::Image(picture),
                    Err(reason) => Content::Message(reason),
                }
            }
            _ => Content::Icon,
        }
    };
    if cancelled() {
        return Err(CANCELLED);
    }
    if Revision::read(&file, dir)? != revision {
        return Err(CHANGED);
    }
    // An open descriptor on macOS can outlive a rename or replacement.
    #[cfg(target_os = "macos")]
    if Checks::new(roots).verified(&real, dir, identity).is_none() {
        return Err(CHANGED);
    }
    Ok(Some(Details {
        kind,
        size,
        modified: local_time(revision.changed),
        content,
        revision,
    }))
}

fn read_bytes(
    file: &mut File,
    bytes: u64,
    cancelled: &impl Fn() -> bool,
) -> Result<Vec<u8>, &'static str> {
    let mut result = vec![0; bytes as usize];
    for chunk in result.chunks_mut(64 * 1024) {
        if cancelled() {
            return Err(CANCELLED);
        }
        file.read_exact(chunk).map_err(|_| UNAVAILABLE)?;
    }
    Ok(result)
}

fn pretty_size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = "B";
    for next in ["KB", "MB", "GB", "TB", "PB", "EB"] {
        if value < 1024.0 {
            break;
        }
        value /= 1024.0;
        unit = next;
    }
    format!("{value:.1} {unit}")
}

fn file_kind(ext: &str) -> String {
    match ext {
        "jpg" | "jpeg" => "JPEG 图片".into(),
        "png" => "PNG 图片".into(),
        "txt" => "纯文本文档".into(),
        "pdf" => "PDF 文档".into(),
        "docx" | "doc" => "Word 文档".into(),
        "xlsx" | "xls" => "Excel 表格".into(),
        "pptx" | "ppt" => "PowerPoint 演示文稿".into(),
        s if s.is_empty() || s.len() > 16 => "文件".into(),
        s => format!("{} 文件", s.to_ascii_uppercase()),
    }
}

#[cfg(windows)]
fn local_time(ticks: u64) -> String {
    let file = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    // SAFETY: Windows receives valid stack buffers. Null requests the system time zone.
    if ticks == 0
        || unsafe {
            FileTimeToSystemTime(&file, &mut utc) == 0
                || SystemTimeToTzSpecificLocalTimeEx(std::ptr::null(), &utc, &mut local) == 0
        }
    {
        return "未知".into();
    }
    format!(
        "{:04}/{:02}/{:02} {:02}:{:02}",
        local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute
    )
}

fn excerpt(bytes: &[u8], truncated: bool) -> Option<String> {
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(err) if truncated && err.error_len().is_none() => {
            std::str::from_utf8(&bytes[..err.valid_up_to()]).ok()?
        }
        _ => return None,
    };
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
    {
        return None;
    }
    let mut text = text
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    if truncated {
        text.push('…');
    }
    Some(text)
}

fn raster(w: u32, h: u32) -> Option<(u32, u32)> {
    if w.min(h) == 0 || w.max(h) > MAX_EDGE || w * h > MAX_PIXELS {
        return None;
    }
    let longest = w.max(h).max(RASTER);
    Some(((w * RASTER / longest).max(1), (h * RASTER / longest).max(1)))
}

#[cfg(windows)]
fn decode(encoded: &[u8], png: bool) -> Result<Picture, &'static str> {
    if png {
        if !encoded.starts_with(b"\x89PNG\r\n\x1a\n") || !encoded.ends_with(b"IEND\xaeB\x60\x82") {
            return Err(INVALID);
        }
    } else if !encoded.starts_with(b"\xff\xd8\xff") || !encoded.windows(2).any(|b| b == b"\xff\xd9")
    {
        return Err(INVALID);
    }
    struct Runtime;
    impl Drop for Runtime {
        fn drop(&mut self) {
            // SAFETY: paired with the successful initialization on this same worker.
            unsafe { RoUninitialize() };
        }
    }
    // SAFETY: this function runs on the dedicated worker, never the STA UI.
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|_| INVALID)?;
    let _runtime = Runtime;
    let decoder = load(encoded, png).map_err(|_| INVALID)?;
    let w = decoder.PixelWidth().map_err(|_| INVALID)?;
    let h = decoder.PixelHeight().map_err(|_| INVALID)?;
    let (width, height) = raster(w, h).ok_or(TOO_BIG)?;
    resize(&decoder, width, height).map_err(|_| INVALID)
}

#[cfg(windows)]
fn load(bytes: &[u8], png: bool) -> windows::core::Result<BitmapDecoder> {
    let stream = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::new()?;
    writer.WriteBytes(bytes)?;
    let count = stream.WriteAsync(&writer.DetachBuffer()?)?.join()?;
    if count as usize != bytes.len() {
        return Err(windows::Win32::Foundation::E_FAIL.into());
    }
    stream.Seek(0)?;
    let id = if png {
        BitmapDecoder::PngDecoderId()?
    } else {
        BitmapDecoder::JpegDecoderId()?
    };
    BitmapDecoder::CreateWithIdAsync(id, &stream)?.join()
}

#[cfg(windows)]
fn resize(decoder: &BitmapDecoder, width: u32, height: u32) -> windows::core::Result<Picture> {
    let transform = BitmapTransform::new()?;
    transform.SetScaledWidth(width)?;
    transform.SetScaledHeight(height)?;
    let w = decoder.OrientedPixelWidth()?;
    let h = decoder.OrientedPixelHeight()?;
    let (width, height) = if w != decoder.PixelWidth()? {
        (height, width)
    } else {
        (width, height)
    };
    let rgba = decoder
        .GetPixelDataTransformedAsync(
            BitmapPixelFormat::Rgba8,
            BitmapAlphaMode::Straight,
            &transform,
            ExifOrientationMode::RespectExifOrientation,
            ColorManagementMode::DoNotColorManage,
        )?
        .join()?
        .DetachPixelData()?;
    if rgba.len() != (width * height * 4) as usize {
        return Err(windows::Win32::Foundation::E_FAIL.into());
    }
    Ok(Picture {
        width,
        height,
        dimensions: format!("{w} × {h}"),
        rgba: rgba.to_vec(),
    })
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use windows::{
        Graphics::Imaging::BitmapEncoder,
        Storage::Streams::{Buffer, DataReader, InputStreamOptions},
    };

    fn encode(png: bool) -> windows::core::Result<Vec<u8>> {
        let stream = InMemoryRandomAccessStream::new()?;
        let id = if png {
            BitmapEncoder::PngEncoderId()?
        } else {
            BitmapEncoder::JpegEncoderId()?
        };
        let encoder = BitmapEncoder::CreateAsync(id, &stream)?.join()?;
        encoder.SetPixelData(
            BitmapPixelFormat::Rgba8,
            BitmapAlphaMode::Ignore,
            128,
            1024,
            96.,
            96.,
            &vec![155; 128 * 1024 * 4],
        )?;
        encoder.FlushAsync()?.join()?;
        stream.Seek(0)?;
        let size = stream.Size()? as u32;
        let buf = stream
            .ReadAsync(&Buffer::Create(size)?, size, InputStreamOptions::None)?
            .join()?;
        let mut bytes = vec![0; size as usize];
        DataReader::FromBuffer(&buf)?.ReadBytes(&mut bytes)?;
        Ok(bytes)
    }

    #[test]
    fn preview_restricts_dimensions_and_decodes_only_expected_codecs() {
        for dims in [(0, 1), (1, u32::MAX), (8192, 8192)] {
            assert_eq!(raster(dims.0, dims.1), None);
        }
        assert_eq!(raster(3840, 2160), Some((512, 288)));
        // SAFETY: this test thread owns its MTA until the fixtures are generated.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED).unwrap() };
        let samples = [encode(true), encode(false)];
        unsafe { RoUninitialize() };
        for (sample, png) in samples.into_iter().zip([true, false]) {
            let bytes = sample.unwrap();
            let picture = decode(&bytes, png).unwrap();
            assert_eq!(picture.dimensions, "128 × 1024");
            assert_eq!((picture.width, picture.height), (64, 512));
            assert_eq!(picture.rgba.len(), 64 * 512 * 4);
            assert!(decode(&bytes, !png).is_err());
            assert!(decode(&bytes[..bytes.len() / 2], png).is_err());
        }
    }
}
