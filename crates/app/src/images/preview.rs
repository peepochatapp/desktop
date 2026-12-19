use std::io::Cursor;
use std::sync::Arc;

use gpui_kit::RenderImage;
use image::{DynamicImage, Frame, ImageDecoder, ImageReader, Limits};

const PREVIEW_DIMENSION: u32 = 576;
const MAX_DIMENSION: u32 = 16_384;
const MAX_DECODE_BYTES: u64 = 512 * 1024 * 1024;

pub fn preview_image(bytes: &[u8]) -> image::ImageResult<Arc<RenderImage>> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder()?;
    limits.reserve(decoder.total_bytes())?;
    decoder.set_limits(limits)?;
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    if image.width().max(image.height()) > PREVIEW_DIMENSION {
        image = image.thumbnail(PREVIEW_DIMENSION, PREVIEW_DIMENSION);
    }
    image.apply_orientation(orientation);
    let mut pixels = image.into_rgba8();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Ok(Arc::new(RenderImage::new(vec![Frame::new(pixels)])))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Rgb, RgbImage};

    #[test]
    fn previews_are_downscaled_to_bgra() {
        let mut png = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(RgbImage::from_pixel(1200, 600, Rgb([255, 0, 10])))
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        let preview = preview_image(png.get_ref()).unwrap();
        let size = preview.size(0);
        assert_eq!((size.width.0, size.height.0), (576, 288));
        assert_eq!(preview.as_bytes(0).unwrap()[..4], [10, 0, 255, 255]);
        assert!(preview_image(b"not an image").is_err());
    }

    #[test]
    fn small_files_that_decode_to_huge_images_are_rejected() {
        for side in [16_000u32, 20_000] {
            let mut bitmap = b"BM".to_vec();
            for value in [54u32, 0, 54, 40, side, side, 24 << 16 | 1, 0, 0, 0, 0, 0, 0] {
                bitmap.extend_from_slice(&value.to_le_bytes());
            }
            let error = preview_image(&bitmap).unwrap_err();
            assert!(
                matches!(error, image::ImageError::Limits(_)),
                "{side}: {error:?}"
            );
        }
    }
}
