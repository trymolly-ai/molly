//! Profile pictures: what is saved, how a photo is placed, and the picker from the keyboard.

use rune::{Env, Key, KeyEvent, Mods, Runtime};

use super::*;
use crate::state::{SettingsSection, SettingsState};
use crate::tests::hermetic;

fn file(name: &str, bytes: &[u8]) -> PathBuf {
    let dir = dir().unwrap().join("chosen");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{}-{name}", uuid::Uuid::now_v7().simple()));
    std::fs::write(&path, bytes).unwrap();
    path
}

fn encoded(image: RgbaImage, format: ImageFormat) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    let image = DynamicImage::ImageRgba8(image);
    if format == ImageFormat::Jpeg {
        image.to_rgb8().write_to(&mut out, format)
    } else {
        image.write_to(&mut out, format)
    }
    .unwrap();
    out.into_inner()
}

fn lighthouse() -> PathBuf {
    file("lighthouse.png", &encoded(scenes::photo(300, 400), ImageFormat::Png))
}

fn halves(w: u32, h: u32, left: [u8; 4], right: [u8; 4]) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, _| Rgba(if x < w / 2 { left } else { right }))
}

fn window(s: Molly, size: (f32, f32)) -> Runtime<Molly> {
    let mut rt = Runtime::new(s, crate::shell::view, size, Env::new(false, 1.0));
    rt.set_system_reduced_motion(true);
    rt.on_key = Some(crate::shell::on_key);
    rt.poll = Some(|s: &mut Molly, _, tx| s.sync_picture(tx));
    settle(&mut rt);
    rt
}

fn settle(rt: &mut Runtime<Molly>) {
    rt.invalidate();
    for _ in 0..4 {
        rt.frame(0.016);
    }
    rt.settle_all();
    rt.frame(0.016);
}

fn settings() -> Runtime<Molly> {
    let mut s = hermetic();
    s.open_settings(SettingsSection::General);
    window(s, (1100.0, 760.0))
}

fn press(rt: &mut Runtime<Molly>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is on screen"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn key(rt: &mut Runtime<Molly>, key: Key) {
    rt.key(KeyEvent { key, mods: Mods::default() });
    settle(rt);
}

fn drop_on(rt: &mut Runtime<Molly>, key: &str, path: PathBuf) {
    let at = rt.find(key).unwrap_or_else(|| panic!("{key} is on screen"));
    rt.drop_files(vec![path], Some(at));
    settle(rt);
}

fn chosen(rt: &Runtime<Molly>) -> &Picture {
    &rt.state.settings.profile_picture
}

#[test]
fn older_settings_keep_the_picture_from_the_name_and_odd_ones_still_load() {
    let read = |json: &str| serde_json::from_str::<SettingsState>(json).unwrap().profile_picture;
    assert_eq!(read("{}"), Picture::default());
    assert_eq!(Picture::default().drawn, Drawn::Name);
    for odd in ["null", "7", "\"Tide\"", "{\"drawn\":\"Comet\",\"photo\":4}"] {
        assert_eq!(read(&format!("{{\"profile_picture\":{odd}}}")), Picture::default(), "{odd}");
    }
    // A saved name never reaches a file outside Molly's own.
    for path in ["../workspace.json", "/etc/hosts", "picture-../../x.png", "picture-.png", "notes.png"] {
        let json = serde_json::json!({ "profile_picture": { "drawn": "Fern", "photo": path } }).to_string();
        assert_eq!(read(&json), Picture { drawn: Drawn::Fern, photo: None }, "{path}");
        assert_eq!(copy_of(path), None);
    }
    for drawn in Drawn::ALL {
        let picture = Picture { drawn, photo: Some("picture-0193a.png".into()) };
        let settings = SettingsState { profile_picture: picture.clone(), ..Default::default() };
        assert_eq!(read(&serde_json::to_string(&settings).unwrap()), picture);
    }
}

#[test]
fn a_photo_starts_centred_and_never_leaves_a_gap_in_the_circle() {
    for size in [[1200.0, 1600.0], [1600.0, 900.0], [1024.0, 1024.0], [4096.0, 205.0], [1.0, 3.0]] {
        let view = View::new(size);
        let [x, y, w, h] = view.place();
        assert!((x + w / 2.0 - 0.5).abs() < 1e-3 && (y + h / 2.0 - 0.5).abs() < 1e-3, "{size:?} is centred");
        assert!((w.min(h) - 1.0).abs() < 1e-4, "{size:?} just covers the circle");
        let mut view = view;
        for step in 0..400 {
            // Far throws, out of step with the zooms, which go past both ends.
            let by = [(step as f32 * 1.7).sin() * 3.0, (step as f32 * 2.3).cos() * 3.0];
            view = if step % 3 == 0 {
                view.zoomed((step as f32 * 0.7).sin() * 4.0 + 2.0, [by[0] / 6.0, by[1] / 6.0])
            } else {
                view.moved(by)
            };
            let [x, y, w, h] = view.place();
            assert!(
                x <= 1e-3 && y <= 1e-3 && x + w >= 0.999 && y + h >= 0.999,
                "{size:?} step {step}: {:?}",
                view.place()
            );
            let [left, top, side] = view.square();
            assert!(
                side >= 1 && left + side <= size[0] as u32 && top + side <= size[1] as u32,
                "{size:?} step {step}: {:?}",
                view.square()
            );
        }
    }
}

#[test]
fn a_photo_follows_the_pointer_and_zooms_about_it() {
    let view = View::new([1000.0, 2000.0]).zoomed(2.0, [0.0, 0.0]);
    let (before, after) = (view.place(), view.moved([0.1, -0.2]).place());
    assert!((after[0] - before[0] - 0.1).abs() < 1e-4 && (after[1] - before[1] + 0.2).abs() < 1e-4);
    // The pixel under the pointer, as a fraction of the photo, stays under it.
    let under = |view: View, at: [f32; 2]| {
        let [x, y, w, h] = view.place();
        [(0.5 + at[0] - x) / w, (0.5 + at[1] - y) / h]
    };
    let at = [0.3, -0.25];
    let (was, is) = (under(view, at), under(view.zoomed(3.1, at), at));
    assert!((was[0] - is[0]).abs() < 1e-4 && (was[1] - is[1]).abs() < 1e-4, "{was:?} {is:?}");

    // A drag past an edge and back is where it would have been without the detour.
    let photo = Photo { size: [40, 60], rgba: vec![255; 40 * 60 * 4].into() };
    let mut crop = Crop::new(photo, &rune::ImageCache::new(std::sync::Arc::new(|| {})));
    crop.slide_to(0.5);
    crop.hold();
    crop.drag([20.0, 0.0]);
    let there = crop.points();
    crop.drag([900.0, 0.0]);
    crop.drag([20.0, 0.0]);
    assert_eq!(crop.points(), there);
    assert_eq!(crop.place.get(), there, "what is drawn is where it is");
    crop.let_go(true);
    assert!((crop.points()[0] - there[0] + 20.0).abs() < 1e-2, "a cancelled drag goes back");
}

#[test]
fn a_phone_photo_stands_the_way_up_it_was_taken() {
    // Stored on its side, with a note to turn it a quarter clockwise: its left is its top.
    let mut bytes = encoded(halves(64, 32, [220, 30, 30, 255], [30, 30, 220, 255]), ImageFormat::Jpeg);
    bytes.splice(2..2, *b"\xff\xe1\x00\x22Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0");
    let photo = read(&file("phone.jpg", &bytes)).unwrap();
    assert_eq!(photo.size, [32, 64]);
    let at = |x: usize, y: usize| photo.rgba[(y * 32 + x) * 4];
    assert!(at(16, 4) > 180 && at(16, 60) < 80, "red on top, blue below");
}

#[test]
fn each_kind_of_picture_opens_and_clear_parts_get_a_mat() {
    let clear = halves(40, 40, [0, 0, 0, 0], [10, 200, 30, 255]);
    for format in [ImageFormat::Png, ImageFormat::WebP, ImageFormat::Gif] {
        let photo = read(&file("clear", &encoded(clear.clone(), format))).unwrap();
        assert_eq!(photo.rgba[..3], theme::AVATAR_MAT, "{format:?}");
        assert!(photo.rgba.chunks(4).all(|pixel| pixel[3] == 255), "{format:?} is solid");
    }
    // What is clear is stored as black, and none of it shows where the photo shrinks.
    let stripes = RgbaImage::from_fn(2400, 2400, |x, _| if x / 3 % 2 == 0 { Rgba([0; 4]) } else { Rgba([255; 4]) });
    let photo = read(&file("stripes.png", &encoded(stripes, ImageFormat::Png))).unwrap();
    assert!(photo.rgba.iter().all(|&v| v >= 0xE0), "darkest {:?}", photo.rgba.iter().min());
    // The first frame of a film, not the last.
    let mut film = Vec::new();
    let mut encoder = image::codecs::gif::GifEncoder::new(&mut film);
    for ink in [[240, 20, 20, 255], [20, 20, 240, 255]] {
        encoder.encode_frame(image::Frame::new(halves(8, 8, ink, ink))).unwrap();
    }
    drop(encoder);
    let photo = read(&file("film.gif", &film)).unwrap();
    assert!(photo.rgba[0] > 200 && photo.rgba[2] < 60);
    // However long the photo, what is held stays small.
    let long = read(&file("long.png", &encoded(RgbaImage::new(9000, 60), ImageFormat::Png))).unwrap();
    assert_eq!(long.size[0], LONG as u32);
}

#[test]
fn a_photo_that_never_says_it_ends_opens_if_all_of_it_is_there() {
    let whole = encoded(scenes::photo(200, 200), ImageFormat::Jpeg);
    let unmarked = whole.strip_suffix(&[0xff, 0xd9]).unwrap();
    assert_eq!((end(&whole), end(unmarked), end(&whole[..200])), (End::Marked, End::Unmarked, End::Short));
    let scan = whole.windows(2).position(|pair| pair == [0xff, 0xda]).unwrap();
    assert_eq!(
        end(&[&whole[..scan], &[0; 3], &whole[scan..]].concat()),
        End::Marked,
        "stray bytes between its parts are stepped over"
    );
    let (a, b) = (read(&file("whole.jpg", &whole)).unwrap(), read(&file("unmarked.jpg", unmarked)).unwrap());
    assert!(a.size == b.size && a.rgba == b.rgba, "the same picture, to its last row");
    for missing in [40, 400, whole.len() / 2] {
        assert!(read(&file("short.jpg", &unmarked[..unmarked.len() - missing])).is_err(), "{missing} bytes short");
    }
}

#[test]
fn a_file_that_cannot_be_used_is_answered_where_it_was_chosen() {
    let whole = encoded(scenes::photo(200, 200), ImageFormat::Jpeg);
    let png = encoded(scenes::photo(200, 200), ImageFormat::Png);
    let huge = file("huge.png", b"");
    std::fs::File::options().write(true).open(&huge).unwrap().set_len(crate::backdrop::MAX_BYTES + 1).unwrap();
    let mut rt = settings();
    for (path, says) in [
        (file("notes.png", b"Not a picture."), "Use PNG, JPEG, WebP or GIF"),
        (file("half.jpg", &whole[..whole.len() / 2]), "damaged or incomplete"),
        (file("half.png", &png[..png.len() / 2]), "damaged or incomplete"),
        (huge, "larger than 48 MB"),
        (PathBuf::from("/nonexistent/photo.png"), "couldn't read that file"),
    ] {
        drop_on(&mut rt, "settings-picture", path);
        assert!(rt.state.picture.crop.is_none() && !rt.state.picture.opening);
        assert!(rt.state.picture.error.as_ref().unwrap().contains(says), "{:?}", rt.state.picture.error);
        assert!(rt.find("picture-error").is_some(), "{says} shows in the picker");
        assert!(rt.state.toast.is_none(), "not as a toast");
        key(&mut rt, Key::Escape);
        assert!(rt.state.overlay.is_none() && rt.state.picture.error.is_none(), "closing forgets it");
    }
}

#[test]
fn using_replacing_and_removing_a_photo_keeps_one_small_copy() {
    let path = lighthouse();
    let original = std::fs::read(&path).unwrap();
    // One left by a crash before the settings named it, and what a full disk left of another.
    let mut copies = vec![copy_of(&save(scenes::photo(8, 8)).unwrap()).unwrap()];
    copies.push(copies[0].with_extension("json.tmp"));
    std::fs::write(&copies[1], b"half").unwrap();
    let mut rt = settings();
    for _ in 0..2 {
        drop_on(&mut rt, "settings-picture", path.clone());
        press(&mut rt, "picture-use");
        assert_eq!(rt.state.overlay, None, "it closes on the picture it changed");
        let copy = copy_of(chosen(&rt).photo.as_deref().unwrap()).unwrap();
        assert_eq!(image::image_dimensions(&copy).unwrap(), (SIDE, SIDE));
        copies.push(copy);
    }
    assert_eq!(
        copies.iter().map(|copy| copy.exists()).collect::<Vec<_>>(),
        [false, false, false, true],
        "those before are gone"
    );
    press(&mut rt, "settings-picture");
    press(&mut rt, "picture-remove");
    assert_eq!(chosen(&rt), &Picture::default());
    assert!(!copies[3].exists());
    assert!(rt.find("picture-remove").is_none(), "only while there is one");
    assert_eq!(std::fs::read(&path).unwrap(), original, "the file chosen is never touched");
}

#[test]
fn a_missing_or_damaged_copy_shows_the_drawn_picture() {
    let good = save(scenes::photo(SIDE, SIDE)).unwrap();
    let first = shown(&good, 40).unwrap();
    assert_eq!(first.size(), (40, 40), "exactly the pixels it covers");
    assert_eq!(first.signature(), shown(&good, 40).unwrap().signature(), "and the same ones on the next frame");
    let largest = shown(&good, 300).unwrap();
    assert_eq!(
        (largest.size(), largest.signature()),
        ((SIDE, SIDE), shown(&good, 300).unwrap().signature()),
        "larger than the copy too"
    );
    let damaged = save(scenes::photo(SIDE, SIDE)).unwrap();
    std::fs::write(copy_of(&damaged).unwrap(), b"\x89PNG\r\n\x1a\nnot really").unwrap();
    assert!(shown(&damaged, 40).is_none() && shown("picture-gone.png", 40).is_none());
    let mut rt = settings();
    rt.state.settings.profile_picture = Picture { drawn: Drawn::Moon, photo: Some(damaged) };
    settle(&mut rt);
    assert!(rt.find("settings-picture").is_some());
    press(&mut rt, "settings-picture");
    assert!(rt.find("picture-remove").is_some(), "it can still be cleared");
}

#[test]
fn only_the_last_photo_asked_for_opens() {
    let mut s = hermetic();
    s.overlay = Some(Overlay::ProfilePicture(SETTINGS_KEY));
    s.defer_jobs();
    s.open_photo(lighthouse());
    s.open_photo(file("wide.png", &encoded(halves(60, 20, [1, 1, 1, 255], [2, 2, 2, 255]), ImageFormat::Png)));
    s.finish_jobs();
    assert_eq!(s.picture.crop.as_ref().unwrap().photo.size, [60, 20]);

    // Closed while a photo was read: it doesn't come back up later.
    s.leave_photo(false);
    s.defer_jobs();
    s.open_photo(lighthouse());
    s.overlay = None;
    s.finish_jobs();
    assert!(s.picture.crop.is_none());
}

#[test]
fn the_keyboard_chooses_places_and_leaves() {
    let (mut rt, id) = (settings(), SETTINGS_KEY);
    rt.update(|_, tx| tx.focus(id, true));
    key(&mut rt, Key::Enter);
    assert_eq!(rt.state.overlay, Some(Overlay::ProfilePicture(id)));
    for (arrow, want) in [
        (Key::Right, Drawn::Tide),
        (Key::Down, Drawn::Ripple),
        (Key::Left, Drawn::Bloom),
        (Key::Up, Drawn::Name),
        (Key::End, Drawn::Honey),
    ] {
        key(&mut rt, arrow);
        assert_eq!(chosen(&rt).drawn, want);
    }
    let page = rt.state.route;
    key(&mut rt, Key::Escape);
    assert_eq!((rt.state.overlay, &rt.state.route), (None, &page), "Escape only closes the picker");

    rt.update(|s, _| {
        s.overlay = Some(Overlay::ProfilePicture(id));
        s.open_photo(lighthouse());
    });
    settle(&mut rt);
    let before = rt.state.picture.crop.as_ref().unwrap().points();
    key(&mut rt, Key::Text("+".into()));
    key(&mut rt, Key::Left);
    let crop = rt.state.picture.crop.as_ref().unwrap();
    assert!(crop.zoom() > 1.0 && crop.points()[0] < before[0], "the photo has the keyboard from the start");
    key(&mut rt, Key::Enter);
    assert!(rt.state.overlay.is_none() && chosen(&rt).photo.is_some(), "Return uses it");

    // Over a photo the arrows only look; Space chooses.
    rt.update(|s, _| s.overlay = Some(Overlay::ProfilePicture(id)));
    settle(&mut rt);
    rt.update(|_, tx| tx.focus("picture-Tide", true));
    key(&mut rt, Key::Right);
    assert!(chosen(&rt).photo.is_some());
    key(&mut rt, Key::Text(" ".into()));
    assert_eq!(chosen(&rt), &Picture { drawn: Drawn::Fern, photo: None });
}

#[test]
fn a_drag_moves_the_photo_by_as_much_and_the_picker_fits_the_smallest_window() {
    let mut s = hermetic();
    s.open_settings(SettingsSection::General);
    let mut rt = window(s, (560.0, 480.0));
    press(&mut rt, "settings-picture");
    let card = |rt: &Runtime<Molly>| {
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some("picture-card") && !e.exiting).unwrap().rect
    };
    let pictures = card(&rt);
    rt.update(|s, _| s.open_photo(lighthouse()));
    settle(&mut rt);
    assert_eq!(card(&rt), pictures, "placing a photo changes nothing around the pointer");
    let [x, y, w, h] = pictures;
    assert!(x >= 8.0 && y >= 8.0 && x + w <= 552.0 && y + h <= 472.0, "{pictures:?}");

    rt.update(|s, _| s.picture.crop.as_mut().unwrap().slide_to(0.6));
    settle(&mut rt);
    let before = rt.state.picture.crop.as_ref().unwrap().points();
    let (x, y) = rt.find(STAGE_KEY).unwrap();
    rt.pointer_down(x, y);
    rt.pointer_move(x + 17.0, y - 9.0);
    rt.frame(0.016);
    let after = rt.state.picture.crop.as_ref().unwrap().points();
    assert!(
        (after[0] - before[0] - 17.0).abs() < 0.01 && (after[1] - before[1] + 9.0).abs() < 0.01,
        "{before:?} {after:?}"
    );
    rt.pointer_up(x + 17.0, y - 9.0);
    // Clicking away closes it.
    rt.pointer_down(20.0, 460.0);
    rt.pointer_up(20.0, 460.0);
    settle(&mut rt);
    assert!(rt.state.overlay.is_none() && rt.state.picture.crop.is_none());
}
