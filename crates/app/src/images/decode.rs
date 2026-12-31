use std::io::Cursor;
use std::time::Duration;

use image::codecs::gif::GifDecoder;
use image::codecs::png::PngDecoder;
use image::codecs::webp::WebPDecoder;
use image::imageops::FilterType;
use image::{
    AnimationDecoder, Delay, Frame, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage,
};

const MAX_DIMENSION: u32 = 4096;
const MAX_DECODER_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_STATIC_DIMENSION: u32 = 1024;
const MAX_ANIMATED_DIMENSION: u32 = 512;
const MIN_DOWNSCALED_DIMENSION: u32 = 128;
const MAX_FRAMES: usize = 1000;
const MAX_DECODED_BYTES: usize = 32 * 1024 * 1024;
const MIN_FRAME_DELAY: Duration = Duration::from_millis(20);
const QUIRK_FRAME_DELAY: Duration = Duration::from_millis(100);

#[derive(Debug, thiserror::Error)]
pub enum DecodeError {
    #[error("unsupported image format")]
    Unsupported,
    #[error("image is too large")]
    TooLarge,
    #[error("image has no frames")]
    Empty,
    #[error(transparent)]
    Image(#[from] image::ImageError),
}

pub struct DecodedImage {
    pub frames: Vec<Frame>,
    pub width: u32,
    pub height: u32,
}

impl DecodedImage {
    pub fn byte_size(&self) -> usize {
        self.frames
            .iter()
            .map(|frame| frame.buffer().as_raw().len())
            .sum()
    }
}

pub fn decode(bytes: &[u8], max_static_extent: u32) -> Result<DecodedImage, DecodeError> {
    let format = image::guess_format(bytes).map_err(|_| DecodeError::Unsupported)?;
    let (frames, width, height) = match format {
        ImageFormat::Gif => {
            let mut decoder = GifDecoder::new(Cursor::new(bytes))?;
            decoder.set_limits(limits())?;
            collect_frames(decoder)?
        }
        ImageFormat::WebP => {
            let mut decoder = WebPDecoder::new(Cursor::new(bytes))?;
            decoder.set_limits(limits())?;
            if decoder.has_animation() {
                collect_frames(decoder)?
            } else {
                static_frame(bytes, format, max_static_extent)?
            }
        }
        ImageFormat::Png => {
            let decoder = PngDecoder::with_limits(Cursor::new(bytes), limits())?;
            if decoder.is_apng()? {
                collect_frames(decoder.apng()?)?
            } else {
                static_frame(bytes, format, max_static_extent)?
            }
        }
        ImageFormat::Jpeg => static_frame(bytes, format, max_static_extent)?,
        _ => return Err(DecodeError::Unsupported),
    };
    finish(frames, width, height)
}

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(MAX_DECODER_BYTES);
    limits
}

fn fit_dimensions(width: u32, height: u32, max_extent: u32) -> (u32, u32) {
    let largest = width.max(height);
    if largest <= max_extent {
        return (width, height);
    }
    let scale = max_extent as f32 / largest as f32;
    (
        ((width as f32 * scale).round() as u32).max(1),
        ((height as f32 * scale).round() as u32).max(1),
    )
}

fn downscale_buffer(buffer: RgbaImage, max_extent: u32) -> RgbaImage {
    let (width, height) = buffer.dimensions();
    let (next_w, next_h) = fit_dimensions(width, height, max_extent);
    if (next_w, next_h) == (width, height) {
        return buffer;
    }
    image::imageops::resize(&buffer, next_w, next_h, FilterType::Triangle)
}

fn downscale_frame(frame: Frame, max_extent: u32) -> Frame {
    let (width, height) = frame.buffer().dimensions();
    let (next_w, next_h) = fit_dimensions(width, height, max_extent);
    if (next_w, next_h) == (width, height) {
        return frame;
    }
    let delay = frame.delay();
    let resized = image::imageops::resize(frame.buffer(), next_w, next_h, FilterType::Triangle);
    Frame::from_parts(resized, 0, 0, delay)
}

fn static_frame(
    bytes: &[u8],
    format: ImageFormat,
    max_extent: u32,
) -> Result<(Vec<Frame>, u32, u32), DecodeError> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits());
    let image = reader.decode()?;
    let (width, height) = (image.width(), image.height());
    check_dimensions(width, height)?;
    let buffer = downscale_buffer(image.into_rgba8(), max_extent);
    Ok((vec![Frame::new(buffer)], width, height))
}

fn collect_frames<'a>(
    decoder: impl AnimationDecoder<'a>,
) -> Result<(Vec<Frame>, u32, u32), DecodeError> {
    let mut frames: Vec<Frame> = Vec::new();
    let mut total = 0usize;
    let mut original = None;
    let mut max_extent = MAX_ANIMATED_DIMENSION;
    for frame in decoder.into_frames() {
        let frame = frame?;
        let (width, height) = frame.buffer().dimensions();
        check_dimensions(width, height)?;
        original.get_or_insert((width, height));
        let frame = downscale_frame(frame, max_extent);
        total = total.saturating_add(frame.buffer().as_raw().len());
        frames.push(frame);
        if total > MAX_DECODED_BYTES && frames.len() > 1 {
            let current_max = frames
                .iter()
                .map(|frame| {
                    let (w, h) = frame.buffer().dimensions();
                    w.max(h)
                })
                .max()
                .unwrap_or(0);
            if current_max > MIN_DOWNSCALED_DIMENSION {
                max_extent = (current_max / 2).max(MIN_DOWNSCALED_DIMENSION);
                total = 0;
                for existing in &mut frames {
                    let owned = std::mem::replace(existing, Frame::new(RgbaImage::new(1, 1)));
                    let resized = downscale_frame(owned, max_extent);
                    total = total.saturating_add(resized.buffer().as_raw().len());
                    *existing = resized;
                }
            }
        }
        if frames.len() >= MAX_FRAMES || total > MAX_DECODED_BYTES {
            break;
        }
    }
    if total > MAX_DECODED_BYTES {
        frames.truncate(1);
    }
    let (width, height) = original.ok_or(DecodeError::Empty)?;
    Ok((frames, width, height))
}

fn check_dimensions(width: u32, height: u32) -> Result<(), DecodeError> {
    if width == 0 || height == 0 {
        return Err(DecodeError::Empty);
    }
    if width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err(DecodeError::TooLarge);
    }
    Ok(())
}

fn normalized_delay(delay: Delay) -> Delay {
    let duration = Duration::from(delay);
    if duration <= Duration::from_millis(10) {
        Delay::from_saturating_duration(QUIRK_FRAME_DELAY)
    } else if duration < MIN_FRAME_DELAY {
        Delay::from_saturating_duration(MIN_FRAME_DELAY)
    } else {
        delay
    }
}

fn finish(frames: Vec<Frame>, width: u32, height: u32) -> Result<DecodedImage, DecodeError> {
    if frames.is_empty() {
        return Err(DecodeError::Empty);
    }
    let animated = frames.len() > 1;
    let frames = frames
        .into_iter()
        .map(|frame| {
            let delay = if animated {
                normalized_delay(frame.delay())
            } else {
                frame.delay()
            };
            let (left, top) = (frame.left(), frame.top());
            let mut buffer: RgbaImage = frame.into_buffer();
            for pixel in buffer.pixels_mut() {
                pixel.0.swap(0, 2);
            }
            Frame::from_parts(buffer, left, top, delay)
        })
        .collect();
    Ok(DecodedImage {
        frames,
        width,
        height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::codecs::gif::GifEncoder;
    use image::{ImageBuffer, Rgba};

    fn encode_png(width: u32, height: u32) -> Vec<u8> {
        let buffer: ImageBuffer<Rgba<u8>, Vec<u8>> =
            ImageBuffer::from_pixel(width, height, Rgba([255, 0, 0, 255]));
        let mut bytes = Vec::new();
        buffer
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .unwrap();
        bytes
    }

    fn encode_gif(width: u32, height: u32, count: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut bytes);
            for index in 0..count {
                let color = if index % 2 == 0 {
                    Rgba([255, 0, 0, 255])
                } else {
                    Rgba([0, 255, 0, 255])
                };
                let frame = Frame::from_parts(
                    ImageBuffer::from_pixel(width, height, color),
                    0,
                    0,
                    Delay::from_numer_denom_ms(40, 1),
                );
                encoder.encode_frame(frame).unwrap();
            }
        }
        bytes
    }

    #[test]
    fn decodes_png_into_bgra() {
        let decoded = decode(&encode_png(4, 2), MAX_STATIC_DIMENSION).unwrap();
        assert_eq!((decoded.width, decoded.height), (4, 2));
        assert_eq!(decoded.frames.len(), 1);
        let pixel = decoded.frames[0].buffer().get_pixel(0, 0).0;
        assert_eq!(pixel, [0, 0, 255, 255]);
    }

    #[test]
    fn static_images_honor_the_requested_extent() {
        let decoded = decode(&encode_png(1920, 1080), 1920).unwrap();
        assert_eq!(decoded.frames[0].buffer().dimensions(), (1920, 1080));
    }

    #[test]
    fn downscales_large_static_and_animated_images_preserving_reported_size() {
        let static_decoded = decode(&encode_png(2048, 512), MAX_STATIC_DIMENSION).unwrap();
        assert_eq!((static_decoded.width, static_decoded.height), (2048, 512));
        assert_eq!(
            static_decoded.frames[0].buffer().dimensions(),
            (MAX_STATIC_DIMENSION, 256)
        );

        let gif_decoded = decode(&encode_gif(768, 384, 3), MAX_STATIC_DIMENSION).unwrap();
        assert_eq!((gif_decoded.width, gif_decoded.height), (768, 384));
        assert_eq!(gif_decoded.frames.len(), 3);
        assert_eq!(
            gif_decoded.frames[0].buffer().dimensions(),
            (MAX_ANIMATED_DIMENSION, 256)
        );
    }

    #[test]
    fn oversized_images_are_rejected_before_their_frames_are_decoded() {
        let mut gif = encode_gif(4, 4, 2);
        gif[6..10].copy_from_slice(&[0xff; 4]);
        let png = encode_png(MAX_DIMENSION + 1, 1);
        let mut webp = Vec::new();
        ImageBuffer::from_pixel(MAX_DIMENSION + 1, 1, Rgba([255u8, 0, 0, 255]))
            .write_to(&mut Cursor::new(&mut webp), ImageFormat::WebP)
            .unwrap();
        let mut jpeg = Vec::new();
        ImageBuffer::from_pixel(MAX_DIMENSION + 1, 1, image::Rgb([255u8, 0, 0]))
            .write_to(&mut Cursor::new(&mut jpeg), ImageFormat::Jpeg)
            .unwrap();
        for bytes in [gif, png, webp, jpeg] {
            assert!(matches!(
                decode(&bytes, MAX_STATIC_DIMENSION),
                Err(DecodeError::Image(image::ImageError::Limits(_)))
            ));
        }
        assert!(decode(&encode_png(MAX_DIMENSION, 1), MAX_STATIC_DIMENSION).is_ok());
        assert!(
            decode(
                &encode_gif(MAX_DIMENSION as u16 as u32, 1, 2),
                MAX_STATIC_DIMENSION
            )
            .is_ok()
        );
    }

    #[test]
    fn rejects_garbage() {
        assert!(decode(b"not an image", MAX_STATIC_DIMENSION).is_err());
        assert!(decode(&[], MAX_STATIC_DIMENSION).is_err());
    }

    #[test]
    fn clamps_tiny_delays_like_browsers() {
        let tiny = Delay::from_numer_denom_ms(0, 1);
        assert_eq!(Duration::from(normalized_delay(tiny)), QUIRK_FRAME_DELAY);
        let short = Delay::from_numer_denom_ms(15, 1);
        assert_eq!(Duration::from(normalized_delay(short)), MIN_FRAME_DELAY);
        let normal = Delay::from_numer_denom_ms(40, 1);
        assert_eq!(
            Duration::from(normalized_delay(normal)),
            Duration::from_millis(40)
        );
    }
}
