use clipboard_rs::{Clipboard, ClipboardContent, ClipboardContext};
use image::ImageFormat;
use parking_lot::Mutex;

use super::store::{decode_image, encode_png, image_bytes};

#[cfg(all(target_os = "linux", not(test)))]
const CLIPBOARD_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

static CLIPBOARD: Mutex<Option<ClipboardContext>> = Mutex::new(None);

fn clipboard_format(format: ImageFormat) -> &'static str {
    match format {
        #[cfg(target_os = "windows")]
        ImageFormat::Png => "PNG",
        #[cfg(target_os = "windows")]
        ImageFormat::Gif => "GIF",
        #[cfg(target_os = "windows")]
        ImageFormat::WebP => "WebP",
        #[cfg(target_os = "windows")]
        ImageFormat::Jpeg => "JFIF",
        #[cfg(target_os = "macos")]
        ImageFormat::Png => "public.png",
        #[cfg(target_os = "macos")]
        ImageFormat::Gif => "com.compuserve.gif",
        #[cfg(target_os = "macos")]
        ImageFormat::WebP => "org.webmproject.webp",
        #[cfg(target_os = "macos")]
        ImageFormat::Jpeg => "public.jpeg",
        _ => format.to_mime_type(),
    }
}

fn representations(bytes: Vec<u8>) -> anyhow::Result<Vec<ClipboardContent>> {
    let (format, image) = decode_image(&bytes)?;
    let mut contents = vec![ClipboardContent::Other(
        clipboard_format(format).into(),
        bytes,
    )];
    if format != ImageFormat::Png {
        contents.push(ClipboardContent::Other(
            clipboard_format(ImageFormat::Png).into(),
            encode_png(&image)?,
        ));
    }
    Ok(contents)
}

pub async fn copy_image(url: &str) -> anyhow::Result<()> {
    let bytes = image_bytes(url).await?;
    tokio::task::spawn_blocking(move || {
        let contents = representations(bytes)?;
        let mut clipboard = CLIPBOARD.lock();
        let context = match clipboard.as_mut() {
            Some(context) => context,
            None => clipboard.insert(ClipboardContext::new().map_err(anyhow::Error::from_boxed)?),
        };
        context.set(contents).map_err(anyhow::Error::from_boxed)
    })
    .await?
}

#[cfg(all(target_os = "linux", not(test)))]
pub async fn copied_files() -> Vec<std::path::PathBuf> {
    static READER: Mutex<Option<ClipboardContext>> = Mutex::new(None);

    let read = tokio::task::spawn_blocking(|| {
        let mut reader = READER.try_lock_for(CLIPBOARD_READ_TIMEOUT)?;
        let files = match reader.take() {
            Some(context @ ClipboardContext::X11(_)) => reader.insert(context).get_files(),
            _ => match ClipboardContext::new().ok()? {
                context @ ClipboardContext::X11(_) => reader.insert(context).get_files(),
                context => {
                    drop(reader);
                    context.get_files()
                }
            },
        }
        .ok()?;
        Some(
            files
                .iter()
                .filter_map(|uri| url::Url::parse(uri).ok()?.to_file_path().ok())
                .collect::<Vec<_>>(),
        )
    });
    match tokio::time::timeout(CLIPBOARD_READ_TIMEOUT, read).await {
        Ok(Ok(files)) => files.unwrap_or_default(),
        _ => Vec::new(),
    }
}

#[cfg(all(target_os = "linux", test))]
pub async fn copied_files() -> Vec<std::path::PathBuf> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Frame, Rgba, RgbaImage, codecs::gif::GifEncoder};

    #[test]
    fn animated_gif_keeps_original_data_and_offers_a_full_size_png() {
        let mut bytes = Vec::new();
        let first = RgbaImage::from_pixel(180, 32, Rgba([255, 0, 0, 255]));
        {
            let mut encoder = GifEncoder::new(&mut bytes);
            encoder.encode_frame(Frame::new(first.clone())).unwrap();
            encoder
                .encode_frame(Frame::new(RgbaImage::from_pixel(
                    180,
                    32,
                    Rgba([0, 255, 0, 255]),
                )))
                .unwrap();
        }
        let contents = representations(bytes.clone()).unwrap();
        let [
            ClipboardContent::Other(gif, original),
            ClipboardContent::Other(png, still),
        ] = &contents[..]
        else {
            panic!("missing emote representations");
        };
        assert_eq!(gif, clipboard_format(ImageFormat::Gif));
        assert_eq!(original, &bytes);
        assert_eq!(png, clipboard_format(ImageFormat::Png));
        assert_eq!(image::load_from_memory(still).unwrap().into_rgba8(), first);
    }

    #[test]
    fn webp_is_offered_alongside_the_png_fallback() {
        let mut encoded = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(2, 2)
            .write_to(&mut encoded, ImageFormat::WebP)
            .unwrap();
        let contents = representations(encoded.get_ref().clone()).unwrap();
        let [
            ClipboardContent::Other(webp, original),
            ClipboardContent::Other(png, _),
        ] = &contents[..]
        else {
            panic!("missing WebP or PNG");
        };
        assert_eq!(webp, clipboard_format(ImageFormat::WebP));
        assert_eq!(original, encoded.get_ref());
        assert_eq!(png, clipboard_format(ImageFormat::Png));
    }

    #[test]
    fn png_is_copied_without_reencoding_and_invalid_images_are_rejected() {
        let bytes = encode_png(&image::DynamicImage::new_rgba8(2, 2)).unwrap();
        let contents = representations(bytes.clone()).unwrap();
        assert!(
            matches!(&contents[..], [ClipboardContent::Other(name, data)] if name == clipboard_format(ImageFormat::Png) && *data == bytes)
        );
        assert!(representations(b"not an image".to_vec()).is_err());
    }
}
