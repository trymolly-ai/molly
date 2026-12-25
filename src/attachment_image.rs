//! Checks the pictures added to a message, and makes them small enough to send when asked to.

use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, PoisonError};

use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};

use crate::thread::Attachment;

const LONGEST_EDGE: u32 = 2000;
const ORIGINAL_BYTES: u64 = 10_000_000;
const RESIZE_INPUT_BYTES: u64 = 32_000_000;
/// The most that goes inside a message (`agent::image_base64`). An agent is only told where a larger
/// picture is.
const INSIDE_BYTES: usize = 3_700_000;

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

const UNREADABLE: &str = "Molly couldn't read this image.";

/// The kind of picture this is, if agents can look at it. A name can say another, as when a page
/// saves a WebP as `photo.jpg`, and an agent's service turns down a picture sent as the wrong kind.
pub(crate) fn kind(bytes: &[u8]) -> Option<ImageFormat> {
    let agents_see = [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::Gif, ImageFormat::WebP];
    image::guess_format(bytes).ok().filter(|format| agents_see.contains(format))
}

/// The picture itself, and its room among those worked on. `None` when it's damaged.
fn open(bytes: &[u8], format: ImageFormat) -> Result<Option<(DynamicImage, Room)>, &'static str> {
    let reader = || ImageReader::with_format(Cursor::new(bytes), format);
    let Ok((w, h)) = reader().into_dimensions() else { return Ok(None) };
    let pixels = u64::from(w) * u64::from(h);
    if pixels > 80_000_000 {
        return Err("This image has too many pixels to resize. Choose a smaller image.");
    }
    let room = Room::wait(pixels);
    let image = if format == ImageFormat::Jpeg {
        reader().into_decoder().and_then(|mut decoder| {
            let orientation = decoder.orientation()?;
            let mut image = DynamicImage::from_decoder(decoder)?;
            image.apply_orientation(orientation);
            Ok(image)
        })
    } else {
        reader().decode()
    };
    Ok(image.ok().map(|image| (image, room)))
}

/// A copy small enough for agents to look at, when the picture isn't: at most `LONGEST_EDGE` a side,
/// and as a JPEG when it's too much for a message and nothing shows through it.
fn shrunk(
    image: &DynamicImage,
    bytes: &[u8],
    format: ImageFormat,
) -> Result<Option<(Vec<u8>, ImageFormat)>, &'static str> {
    let wide = image.width().max(image.height()) > LONGEST_EDGE;
    // The others may move, which a copy wouldn't.
    let still = || match format {
        ImageFormat::Jpeg => true,
        ImageFormat::Png => {
            let png = image::codecs::png::PngDecoder::new(Cursor::new(bytes));
            png.and_then(|png| png.is_apng()).is_ok_and(|moves| !moves)
        }
        _ => false,
    };
    if !wide && (bytes.len() <= INSIDE_BYTES || !still()) {
        return Ok(None);
    }
    let scaled = wide.then(|| image.resize(LONGEST_EDGE, LONGEST_EDGE, image::imageops::FilterType::Lanczos3));
    let image = scaled.as_ref().unwrap_or(image);
    let encoded = |image: &DynamicImage, format| -> Result<_, &'static str> {
        let mut out = Cursor::new(Vec::new());
        image.write_to(&mut out, format).map_err(|_| "Molly couldn't encode the resized image.")?;
        Ok((out.into_inner(), format))
    };
    let png = if format == ImageFormat::Jpeg { None } else { Some(encoded(image, ImageFormat::Png)?) };
    let see_through = || image.color().has_alpha() && image.to_rgba8().pixels().any(|p| p[3] < 255);
    let copy = match png {
        Some(png) if png.0.len() <= INSIDE_BYTES || see_through() => png,
        _ => encoded(&DynamicImage::ImageRgb8(image.to_rgb8()), ImageFormat::Jpeg)?,
    };
    // One of the right size already is only worth copying if that gets it into the message.
    Ok((wide || copy.0.len() <= INSIDE_BYTES).then_some(copy))
}

fn resized(bytes: &[u8], format: ImageFormat) -> Result<Option<(Vec<u8>, ImageFormat)>, &'static str> {
    let (image, _room) = open(bytes, format)?.ok_or(UNREADABLE)?;
    shrunk(&image, bytes, format)
}

fn ending(format: ImageFormat) -> &'static str {
    format.extensions_str().first().copied().unwrap_or("png")
}

/// The link records which exact file Molly made, even after a restart. A file put in the
/// attachment folder by someone else, or swapped in for a copy, has no matching link. Nor has a
/// copy from before there were links, or on a disk without them: those stay where they are.
fn ownership_link(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?;
    let dir = path.parent()?.join(".owned");
    std::fs::symlink_metadata(&dir).ok()?.is_dir().then(|| dir.join(name))
}

pub(crate) fn record_copy(path: &Path) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir(dir.join(".owned"));
    }
    if let Some(link) = ownership_link(path) {
        let _ = std::fs::hard_link(path, link);
    }
}

pub(crate) fn remove_copy(path: &str) {
    let path = Path::new(path);
    let Some(link) = ownership_link(path) else { return };
    let ours = [path, link.as_path()].iter().all(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file()))
        && same_copy(path, &link);
    // The link keeps what was in the copy, so it goes even if the copy was already deleted or replaced.
    if !ours || std::fs::remove_file(path).is_ok() {
        let _ = std::fs::remove_file(link);
    }
}

#[cfg(unix)]
fn same_copy(path: &Path, link: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let identity = |p: &Path| std::fs::symlink_metadata(p).ok().map(|m| (m.dev(), m.ino()));
    identity(path).is_some_and(|id| identity(link) == Some(id))
}

#[cfg(windows)]
fn same_copy(path: &Path, link: &Path) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx};

    let identity = |p: &Path| {
        let file = std::fs::File::open(p).ok()?;
        let mut info = FILE_ID_INFO::default();
        // SAFETY: the file handle stays open and the buffer matches FileIdInfo.
        let read = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileIdInfo,
                (&mut info as *mut FILE_ID_INFO).cast(),
                std::mem::size_of::<FILE_ID_INFO>() as u32,
            )
        };
        (read != 0).then_some((info.VolumeSerialNumber, info.FileId.Identifier))
    };
    identity(path).is_some_and(|id| identity(link) == Some(id))
}

fn save(bytes: &[u8], ext: &str, stem: &str, dir: &Path) -> Result<Attachment, &'static str> {
    let error = "Molly couldn't save the attachment.";
    let path = dir.join(format!("{stem}-{}.{ext}", uuid::Uuid::now_v7()));
    crate::store::write_atomic(&path, bytes).map_err(|_| error)?;
    record_copy(&path);
    Attachment::from_path(&path).ok_or(error)
}

/// Whether macOS only lends this file while it's dragged, as it does the thumbnail of a screenshot
/// just taken: it's soon gone again.
pub(crate) fn is_lent(path: &Path) -> bool {
    path.components().any(|part| part.as_os_str() == "TemporaryItems")
}

/// Keeps a copy of a file that's only lent and isn't a picture agents look at, as a screen recording.
pub(crate) fn keep_lent(mut attachment: Attachment, dir: &Path) -> Result<Attachment, &'static str> {
    let ext = Path::new(&attachment.path).extension().unwrap_or_default();
    let copy = dir.join(format!("dragged-{}", uuid::Uuid::now_v7())).with_extension(ext);
    if std::fs::create_dir_all(dir).and_then(|()| std::fs::copy(&attachment.path, &copy)).is_err() {
        // Half a file only takes room on a disk that has none.
        let _ = std::fs::remove_file(&copy);
        return Err("Molly couldn't save the attachment.");
    }
    record_copy(&copy);
    attachment.path = copy.to_string_lossy().into_owned();
    Ok(attachment)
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
    let mut bytes = Vec::new();
    file.take(RESIZE_INPUT_BYTES + 1).read_to_end(&mut bytes).map_err(|_| error)?;
    check_bytes(bytes.len() as u64, resize)?;
    let lent = is_lent(path);
    let picture = match kind(&bytes) {
        Some(format) => match open(&bytes, format) {
            Err(why) if resize => return Err(why),
            opened => opened.ok().flatten().map(|(image, room)| (image, room, format)),
        },
        None => None,
    };
    // What no agent can look at, or only one far too large, goes along as any other file does, for
    // the agent to open.
    let Some((image, _room, format)) = picture else {
        if lent {
            let ext = path.extension().unwrap_or_default().to_string_lossy();
            attachment.path = save(&bytes, &ext, "dragged", dir)?.path;
        }
        attachment.image = None;
        return Ok(attachment);
    };
    let copy = match if resize { shrunk(&image, &bytes, format)? } else { None } {
        Some((scaled, format)) => save(&scaled, ending(format), "resized", dir)?,
        None if lent => save(&bytes, ending(format), "dragged", dir)?,
        None => {
            attachment.image = Some(format.to_mime_type().to_owned());
            return Ok(attachment);
        }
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
    save(bytes, ending(format), "pasted", dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_replacement_for_a_copy_is_not_owned() {
        let dir = std::env::temp_dir().join(format!("molly-copy-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("file.png");
        std::fs::write(&path, b"copy").unwrap();
        record_copy(&path);
        let link = ownership_link(&path).unwrap();
        assert!(link.is_file());
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, b"replacement").unwrap();
        remove_copy(path.to_str().unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), b"replacement");
        assert!(!link.exists(), "what was in the copy isn't kept");
        std::fs::remove_dir_all(dir).unwrap();
    }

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
    fn a_picture_is_sent_as_what_it_is_and_a_damaged_one_as_a_file() {
        let root = std::env::temp_dir().join(format!("molly-attachment-kind-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir(&root).unwrap();
        let encoded = |side: u32, format| {
            let mut out = Cursor::new(Vec::new());
            let image = image::RgbImage::from_fn(side, 40, |x, y| image::Rgb([(x * 7) as u8, (y * 5) as u8, 9]));
            image.write_to(&mut out, format).unwrap();
            out.into_inner()
        };
        let attach = |name: &str, bytes: &[u8], resize| {
            let file = root.join(name);
            std::fs::write(&file, bytes).unwrap();
            let sent = prepare_file(Attachment::from_path(&file).unwrap(), resize, &root).unwrap();
            assert_eq!(sent.name, name);
            (sent.image, sent.path == file.to_string_lossy())
        };
        let png = encoded(60, ImageFormat::Png);
        for resize in [true, false] {
            let webp = attach("photo.jpg", &encoded(60, ImageFormat::WebP), resize);
            assert_eq!(webp, (Some("image/webp".into()), true), "resize {resize}");
            for (name, bytes) in [
                ("cut-short.png", &png[..png.len() / 2]),
                ("words.png", b"not a picture".as_slice()),
                ("empty.gif", b""),
                ("phone.jpg", b"\0\0\0\x18ftypheic\0\0\0\0mif1heic"),
            ] {
                assert_eq!(attach(name, bytes, resize), (None, true), "{name}, resize {resize}");
            }
        }
        let lent = root.join("TemporaryItems");
        std::fs::create_dir(&lent).unwrap();
        for resize in [true, false] {
            let shot = lent.join("shot.png");
            std::fs::write(&shot, &png[..png.len() / 2]).unwrap();
            let sent = prepare_file(Attachment::from_path(&shot).unwrap(), resize, &root).unwrap();
            std::fs::remove_file(&shot).unwrap();
            assert!(sent.image.is_none() && sent.is_there(), "one that's only lent is kept, resize {resize}");
        }
        let large = attach("wide.jpg", &encoded(2500, ImageFormat::Png), true);
        assert_eq!(large, (Some("image/png".into()), false), "made smaller, whatever its name says");
        std::fs::remove_dir_all(root).unwrap();
    }

    /// The sum a PNG's chunk ends with.
    fn crc(bytes: &[u8]) -> u32 {
        !bytes.iter().fold(!0u32, |sum, byte| {
            (0..8).fold(sum ^ u32::from(*byte), |sum, _| (sum >> 1) ^ (0xedb8_8320 & (sum & 1).wrapping_neg()))
        })
    }

    #[test]
    fn a_detailed_picture_is_made_small_enough_to_go_inside_the_message() {
        let root = std::env::temp_dir().join(format!("molly-attachment-inside-{}", uuid::Uuid::now_v7()));
        std::fs::create_dir(&root).unwrap();
        // Fine grain, as in a photo saved as a PNG, which doesn't pack well.
        let grain = |w, h, alpha| {
            let mut seed = 7u32;
            image::RgbaImage::from_fn(w, h, |x, y| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let [r, g, b, _] = (seed >> 4).to_le_bytes().map(|n| n / 6);
                image::Rgba([r + (x / 16) as u8, g + (y / 16) as u8, b, alpha])
            })
        };
        let file = root.join("photo.png");
        for (w, h) in [(2400, 1800), (1900, 1400)] {
            grain(w, h, 255).save(&file).unwrap();
            let photo = Attachment::from_path(&file).unwrap();
            assert!(crate::agent::image_base64(&photo).is_none(), "too much for a message as it is");
            let sent = prepare_file(photo, true, &root).unwrap();
            assert_eq!(crate::agent::image_base64(&sent).unwrap().0, "image/jpeg", "{w} × {h}");
        }
        let untouched = |file: &Path, why: &str| {
            let sent = prepare_file(Attachment::from_path(file).unwrap(), true, &root).unwrap();
            assert_eq!(Path::new(&sent.path), file, "{why}");
        };
        grain(1900, 1400, 128).save(&file).unwrap();
        untouched(&file, "a copy of one that something shows through is no smaller");
        grain(2400, 1800, 128).save(&file).unwrap();
        let clear = prepare_file(Attachment::from_path(&file).unwrap(), true, &root).unwrap();
        assert_eq!(clear.image.as_deref(), Some("image/png"), "what shows through it isn't painted over");
        // Marked as one of two frames, as a PNG that moves is.
        grain(1900, 1400, 255).save(&file).unwrap();
        let mut moving = std::fs::read(&file).unwrap();
        let mut chunk = b"acTL\0\0\0\x02\0\0\0\0".to_vec();
        let sum = crc(&chunk);
        chunk.splice(0..0, 8u32.to_be_bytes());
        chunk.extend(sum.to_be_bytes());
        moving.splice(33..33, chunk);
        std::fs::write(&file, moving).unwrap();
        untouched(&file, "one that moves goes on moving");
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
