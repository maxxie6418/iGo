//! Decode only the in-memory thumbnail provided by the current system session.
//! No file names or URLs are resolved by iGo. Missing or invalid images
//! simply retain the local music glyph.
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use windows::{
    Graphics::Imaging::{
        BitmapAlphaMode, BitmapDecoder, BitmapPixelFormat, BitmapTransform, ColorManagementMode,
        ExifOrientationMode,
    },
    Media::Control::GlobalSystemMediaTransportControlsSessionMediaProperties as Properties,
    core::Result,
};

const MAX_BYTES: u64 = 2 * 1024 * 1024;
const MAX_EDGE: u32 = 4096;
const PREVIEW: u32 = 102;

pub(super) struct Artwork {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

fn size(w: u32, h: u32) -> Option<(u32, u32)> {
    if w == 0 || h == 0 || w.max(h) > MAX_EDGE {
        return None;
    }
    let longest = w.max(h).max(PREVIEW);
    Some((
        (w * PREVIEW / longest).max(1),
        (h * PREVIEW / longest).max(1),
    ))
}

pub(super) fn read(
    props: &Properties,
    live: Arc<AtomicBool>,
    deliver: impl FnOnce(Artwork) + Send + 'static,
) -> Result<()> {
    props.Thumbnail()?.OpenReadAsync()?.when(move |source| {
        let Ok(stream) = source else { return };
        if !live.load(Ordering::Acquire) || !matches!(stream.Size(), Ok(1..=MAX_BYTES)) {
            return;
        }
        if let Ok(request) = BitmapDecoder::CreateAsync(&stream) {
            let _ = request.when(move |decoder| {
                if live.load(Ordering::Acquire)
                    && let Ok(image) = decoder
                {
                    let _ = resize(&image, deliver);
                }
            });
        }
    })
}

fn resize(decoder: &BitmapDecoder, deliver: impl FnOnce(Artwork) + Send + 'static) -> Result<()> {
    let Some((width, height)) = size(decoder.PixelWidth()?, decoder.PixelHeight()?) else {
        return Ok(());
    };
    let transform = BitmapTransform::new()?;
    transform.SetScaledWidth(width)?;
    transform.SetScaledHeight(height)?;
    decoder
        .GetPixelDataTransformedAsync(
            BitmapPixelFormat::Rgba8,
            BitmapAlphaMode::Straight,
            &transform,
            ExifOrientationMode::IgnoreExifOrientation,
            ColorManagementMode::DoNotColorManage,
        )?
        .when(move |result| {
            if let Ok(bytes) = result.and_then(|data| data.DetachPixelData())
                && bytes.len() == (width * height * 4) as usize
            {
                deliver(Artwork {
                    width,
                    height,
                    rgba: bytes.to_vec(),
                });
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artwork_has_a_bounded_aspect_correct_raster() {
        assert_eq!(size(0, 4), None);
        assert_eq!(size(600, u32::MAX), None);
        assert_eq!(size(1200, 600), Some((102, 51)));
        assert_eq!(size(12, 24), Some((12, 24)));
        assert_eq!(size(1, 4096), Some((1, 102)));
    }
}
