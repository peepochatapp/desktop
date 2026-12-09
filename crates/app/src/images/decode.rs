use std::io::Cursor;
use std::time::Duration;

use image::codecs::gif::GifDecoder;
use image::codecs::png::PngDecoder;
use image::codecs::webp::WebPDecoder;
use image::{AnimationDecoder, Delay, Frame, ImageFormat, RgbaImage};

const MAX_DIMENSION: u32 = 4096;
const MAX_FRAMES: usize = 1000;
const MAX_DECODED_BYTES: usize = 96 * 1024 * 1024;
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

pub fn decode(bytes: &[u8]) -> Result<DecodedImage, DecodeError> {
    let format = image::guess_format(bytes).map_err(|_| DecodeError::Unsupported)?;
    let frames = match format {
        ImageFormat::Gif => collect_frames(GifDecoder::new(Cursor::new(bytes))?)?,
        ImageFormat::WebP => {
            let decoder = WebPDecoder::new(Cursor::new(bytes))?;
            if decoder.has_animation() {
                collect_frames(decoder)?
            } else {
                vec![static_frame(bytes, format)?]
            }
        }
        ImageFormat::Png => {
            let decoder = PngDecoder::new(Cursor::new(bytes))?;
            if decoder.is_apng()? {
                collect_frames(decoder.apng()?)?
            } else {
                vec![static_frame(bytes, format)?]
            }
        }
        ImageFormat::Jpeg => vec![static_frame(bytes, format)?],
        _ => return Err(DecodeError::Unsupported),
    };
    finish(frames)
}

fn static_frame(bytes: &[u8], format: ImageFormat) -> Result<Frame, DecodeError> {
    let image = image::load_from_memory_with_format(bytes, format)?;
    let (width, height) = (image.width(), image.height());
    check_dimensions(width, height)?;
    Ok(Frame::new(image.into_rgba8()))
}

fn collect_frames<'a>(decoder: impl AnimationDecoder<'a>) -> Result<Vec<Frame>, DecodeError> {
    let mut frames = Vec::new();
    let mut total = 0usize;
    for frame in decoder.into_frames() {
        let frame = frame?;
        let (width, height) = frame.buffer().dimensions();
        check_dimensions(width, height)?;
        total = total.saturating_add(frame.buffer().as_raw().len());
        frames.push(frame);
        if frames.len() >= MAX_FRAMES || total > MAX_DECODED_BYTES {
            break;
        }
    }
    if total > MAX_DECODED_BYTES {
        frames.truncate(1);
    }
    Ok(frames)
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

fn finish(frames: Vec<Frame>) -> Result<DecodedImage, DecodeError> {
    let first = frames.first().ok_or(DecodeError::Empty)?;
    let (width, height) = first.buffer().dimensions();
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

    #[test]
    fn decodes_png_into_bgra() {
        let decoded = decode(&encode_png(4, 2)).unwrap();
        assert_eq!((decoded.width, decoded.height), (4, 2));
        assert_eq!(decoded.frames.len(), 1);
        let pixel = decoded.frames[0].buffer().get_pixel(0, 0).0;
        assert_eq!(pixel, [0, 0, 255, 255]);
    }

    #[test]
    fn rejects_garbage() {
        assert!(decode(b"not an image").is_err());
        assert!(decode(&[]).is_err());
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
