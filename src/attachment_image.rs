//! Checks the pictures added to a message, and makes them small enough to send when asked to.

use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::{Condvar, Mutex, PoisonError};

use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};

use crate::thread::Attachment;

const LONGEST_EDGE: u32 = 2000;
const ORIGINAL_BYTES: u64 = 10_000_000;
const RESIZE_INPUT_BYTES: u64 = 32_000_000;

/// The most pixels made smaller at the same time. Each takes about seven bytes while it's worked on,
/// so without a limit twenty large photos added at once could take more memory than there is.
const PIXELS_AT_ONCE: u64 = 100_000_000;

static PIXELS_IN_HAND: Mutex<u64> = Mutex::new(0);
static ONE_DONE: Condvar = Condvar::new();

/// Room for one picture's pixels among those being made smaller, until it's dropped.
struct Room(u64);

impl Room {
    fn wait(pixels: u64) -> Room {
        let mut in_hand = PIXELS_IN_HAND.lock().unwrap_or_else(PoisonError::into_inner);
        while *in_hand > 0 && *in_hand + pixels > PIXELS_AT_ONCE {
            in_hand = ONE_DONE.wait(in_hand).unwrap_or_else(PoisonError::into_inner);
        }
        *in_hand += pixels;
        Room(pixels)
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        *PIXELS_IN_HAND.lock().unwrap_or_else(PoisonError::into_inner) -= self.0;
        ONE_DONE.notify_all();
    }
}

fn oversize(resize: bool) -> &'static str {
    if resize {
        "This image is too large to resize (32 MB maximum)."
    } else {
        "This picture is over 10 MB. Turn on Shrink pictures before sending in Settings › Chats, or choose a smaller one."
    }
}

fn check_bytes(size: u64, resize: bool) -> Result<(), &'static str> {
    if size > if resize { RESIZE_INPUT_BYTES } else { ORIGINAL_BYTES } {
        return Err(oversize(resize));
    }
    Ok(())
}

fn resized(bytes: &[u8], format: ImageFormat) -> Result<Option<(Vec<u8>, ImageFormat)>, &'static str> {
    let unreadable = "Molly couldn't read this image.";
    let reader = || ImageReader::with_format(Cursor::new(bytes), format);
    let (w, h) = reader().into_dimensions().map_err(|_| unreadable)?;
    if w.max(h) <= LONGEST_EDGE {
        return Ok(None);
    }
    let pixels = u64::from(w) * u64::from(h);
    if pixels > 80_000_000 {
        return Err("This image has too many pixels to resize. Choose a smaller image.");
    }
    let _room = Room::wait(pixels);
    let image = if format == ImageFormat::Jpeg {
        let mut decoder = reader().into_decoder().map_err(|_| unreadable)?;
        let orientation = decoder.orientation().map_err(|_| unreadable)?;
        let mut image = DynamicImage::from_decoder(decoder).map_err(|_| unreadable)?;
        image.apply_orientation(orientation);
        image
    } else {
        reader().decode().map_err(|_| unreadable)?
    };
    let scaled = image.resize(LONGEST_EDGE, LONGEST_EDGE, image::imageops::FilterType::Lanczos3);
    let format = if format == ImageFormat::Jpeg { ImageFormat::Jpeg } else { ImageFormat::Png };
    let mut out = Cursor::new(Vec::new());
    scaled.write_to(&mut out, format).map_err(|_| "Molly couldn't encode the resized image.")?;
    Ok(Some((out.into_inner(), format)))
}

fn save(bytes: &[u8], format: ImageFormat, stem: &str, dir: &Path) -> Result<Attachment, &'static str> {
    let error = "Molly couldn't save the attachment.";
    let ext = format.extensions_str().first().ok_or(error)?;
    let path = dir.join(format!("{stem}-{}.{ext}", uuid::Uuid::now_v7()));
    crate::store::write_atomic(&path, bytes).map_err(|_| error)?;
    Attachment::from_path(&path).ok_or(error)
}

/// Whether macOS only lends this file while it's dragged, as it does the thumbnail of a screenshot
/// just taken: it's soon gone again.
fn is_lent(path: &Path) -> bool {
    path.components().any(|part| part.as_os_str() == "TemporaryItems")
}

pub(crate) fn prepare_file(mut attachment: Attachment, resize: bool, dir: &Path) -> Result<Attachment, &'static str> {
    let path = Path::new(&attachment.path);
    let error = "Molly couldn't open this image.";
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(|_| error)?;
    let meta = file.metadata().map_err(|_| error)?;
    if !meta.is_file() {
        return Err(error);
    }
    check_bytes(meta.len(), resize)?;
    let lent = is_lent(path);
    if !resize && !lent {
        return Ok(attachment);
    }
    let format = ImageFormat::from_path(path).map_err(|_| error)?;
    let mut bytes = Vec::new();
    file.take(RESIZE_INPUT_BYTES + 1).read_to_end(&mut bytes).map_err(|_| error)?;
    check_bytes(bytes.len() as u64, resize)?;
    let copy = match if resize { resized(&bytes, format)? } else { None } {
        Some((scaled, format)) => save(&scaled, format, "resized", dir)?,
        None if lent => save(&bytes, format, "dragged", dir)?,
        None => return Ok(attachment),
    };
    attachment.path = copy.path;
    attachment.image = copy.image;
    Ok(attachment)
}

pub(crate) fn prepare_paste(png: &[u8], resize: bool, dir: &Path) -> Result<Attachment, &'static str> {
    check_bytes(png.len() as u64, resize)?;
    let scaled = if resize { resized(png, ImageFormat::Png)? } else { None };
    let (bytes, format) =
        scaled.as_ref().map_or((png, ImageFormat::Png), |(bytes, format)| (bytes.as_slice(), *format));
    save(bytes, format, "pasted", dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_resized_jpeg_keeps_its_exif_orientation() {
        let image = image::RgbImage::from_fn(2500, 1000, |x, _| {
            if x < 1250 { image::Rgb([255, 0, 0]) } else { image::Rgb([0, 0, 255]) }
        });
        let mut jpeg = Cursor::new(Vec::new());
        image.write_to(&mut jpeg, ImageFormat::Jpeg).unwrap();
        let mut jpeg = jpeg.into_inner();
        let exif_rotate_90 =
            b"\xff\xe1\x00\x22Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        jpeg.splice(2..2, exif_rotate_90.iter().copied());
        let (bytes, format) = resized(&jpeg, ImageFormat::Jpeg).unwrap().unwrap();
        assert_eq!(format, ImageFormat::Jpeg);
        let upright = image::load_from_memory(&bytes).unwrap().to_rgb8();
        assert_eq!(upright.dimensions(), (800, 2000));
        assert!(upright.get_pixel(400, 100)[0] > 240);
        assert!(upright.get_pixel(400, 1900)[2] > 240);
        assert!(resized(&jpeg[..4], ImageFormat::Jpeg).is_err());
    }

    /// Dragging the thumbnail macOS shows after a screenshot gives a file it soon takes away.
    #[test]
    fn a_dragged_screenshot_outlives_the_file_macos_lends_for_the_drag() {
        let root = std::env::temp_dir().join(format!("molly-screenshot-{}", uuid::Uuid::now_v7()));
        let lent = root.join("TemporaryItems/NSIRD_screencaptureui_aB3xYz");
        std::fs::create_dir_all(&lent).unwrap();
        let shot = lent.join("Screenshot 2026-12-24 at 9.41.00\u{202f}PM.png");
        for resize in [true, false] {
            image::RgbImage::new(800, 600).save(&shot).unwrap();
            let attached = prepare_file(Attachment::from_path(&shot).unwrap(), resize, &root).unwrap();
            assert_eq!(attached.name, shot.file_name().unwrap().to_string_lossy());
            std::fs::remove_file(&shot).unwrap();
            assert!(attached.is_there(), "still there to send with resize {resize}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn prepared_images_keep_aspect_ratio_and_never_overwrite_the_source() {
        let root = std::env::temp_dir().join(format!("molly-attachment-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir(&root).unwrap();
        let source = root.join("photo.png");
        image::RgbImage::new(2500, 1000).save(&source).unwrap();
        let bytes = std::fs::read(&source).unwrap();
        let original = Attachment::from_path(&source).unwrap();
        let copy = prepare_file(original.clone(), true, &root).unwrap();
        assert_ne!(copy.path, original.path);
        assert_eq!(image::image_dimensions(&copy.path).unwrap(), (2000, 800));
        assert_eq!(std::fs::read(&source).unwrap(), bytes);
        assert_eq!(prepare_file(original.clone(), false, &root).unwrap(), original);
        assert_eq!(image::image_dimensions(&source).unwrap(), (2500, 1000));
        let pasted = prepare_paste(&bytes, false, &root).unwrap();
        assert_eq!(image::image_dimensions(&pasted.path).unwrap(), (2500, 1000));
        let pasted = prepare_paste(&bytes, true, &root).unwrap();
        assert_eq!(image::image_dimensions(&pasted.path).unwrap(), (2000, 800));
        assert!(prepare_paste(&[], true, &root).is_err());
        let file = std::fs::OpenOptions::new().write(true).open(&source).unwrap();
        file.set_len(ORIGINAL_BYTES).unwrap();
        assert!(prepare_file(original.clone(), false, &root).is_ok());
        file.set_len(ORIGINAL_BYTES + 1).unwrap();
        assert!(prepare_file(original, false, &root).unwrap_err().contains("10 MB"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn large_pictures_added_together_wait_for_room() {
        let root = std::env::temp_dir().join(format!("molly-attachment-room-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir(&root).unwrap();
        let source = root.join("photo.png");
        image::RgbImage::new(2100, 10).save(&source).unwrap();
        let photo = Attachment::from_path(&source).unwrap();
        let png = std::fs::read(&source).unwrap();
        let (tx, done) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            let full = Room::wait(PIXELS_AT_ONCE);
            let (also, root) = (tx.clone(), &root);
            s.spawn(move || tx.send(prepare_file(photo, true, root).is_ok()));
            s.spawn(move || also.send(prepare_paste(&png, true, root).is_ok()));
            let early = done.recv_timeout(std::time::Duration::from_millis(500));
            drop(full);
            assert!(early.is_err(), "they wait while the pictures in hand take all the room");
            assert_eq!(done.iter().collect::<Vec<_>>(), [true, true], "and go on once there is some");
        });
        std::fs::remove_dir_all(root).unwrap();
    }
}
