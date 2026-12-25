//! What lies straight on the page, without a card around it: words, shapes, arrows and lines
//! drawn by hand.

use rune::text::RichLayoutOptions;
use rune::{
    Align, Color, El, LineCap, LineHeightMode, Path, PointerEvent, Shape, TextEdit, TextStyle, canvas_with, col, el,
    row,
};
use rune_kit::Kit;

use super::{EDITOR, Look, finish_card, leave_card, pressed, turn_down, written_in};
use crate::board::BoardKey;
use crate::board::model::{Card, CardId, Form, Kind, MAX_TEXT, MAX_TITLE, TextSize, Tone};
use crate::board::wire::Wire;
use crate::state::Molly;
use crate::streamer::text;
use crate::theme::{self, MollyColors, Toned};

/// The room around words, so a line around them doesn't touch them.
pub(crate) const ROOM: [f32; 2] = [6.0, 4.0];
/// The least room between a shape's side and its words.
const SHAPE_PAD: f32 = 12.0;
/// How thick a shape's side, an arrow and a pen's line are.
const SIDE: f32 = 1.5;
const LINE: f32 = 1.75;
const PEN: f32 = 2.5;
const LINES: LineHeightMode = LineHeightMode::TopAligned;

fn wrap() -> RichLayoutOptions {
    RichLayoutOptions::new().wrap_anywhere().line_height_mode(LINES)
}

/// How large `said` is in `font`, in lines at most `w` points long.
pub(crate) fn size(said: &str, font: TextStyle, w: Option<f32>) -> [f32; 2] {
    let (wide, tall) = rune::text::measure_with(said, &[], font, w, wrap());
    [wide, tall.max(font.line_height)]
}

// ── Measures ──

pub(super) fn text_height(said: &str, of: TextSize, w: f32) -> f32 {
    size(said, theme::board_text(of), Some(w - 2.0 * ROOM[0]))[1] + 2.0 * ROOM[1]
}

/// How wide words are that nobody has made narrower, up to `most`.
pub(crate) fn text_width(said: &str, of: TextSize, most: f32) -> f32 {
    let said = if said.trim().is_empty() { "Text" } else { said };
    // A hair more than they need, so the last word never wraps.
    (size(said, theme::board_text(of), None)[0].ceil() + 1.0 + 2.0 * ROOM[0]).min(most)
}

/// The part of a shape's box its words have to themselves.
fn inside(form: Form, [w, h]: [f32; 2]) -> [f32; 2] {
    let k = match form {
        Form::Box => 1.0,
        Form::Oval => 0.76,
        Form::Diamond => 0.56,
    };
    [(w * k - 2.0 * SHAPE_PAD).max(12.0), (h * k - SHAPE_PAD).max(12.0)]
}

fn shape_font() -> TextStyle {
    theme::board_text(TextSize::Small)
}

/// The least height that holds a shape's words.
pub(super) fn shape_height(said: &str, form: Form, w: f32) -> f32 {
    if said.trim().is_empty() {
        return 0.0;
    }
    let k = match form {
        Form::Box => 1.0,
        Form::Oval => 0.76,
        Form::Diamond => 0.56,
    };
    ((size(said, shape_font(), Some(inside(form, [w, 0.0])[0]))[1] + SHAPE_PAD) / k).ceil()
}

/// An arrow's words, as the box they take in the middle of its line.
pub(crate) fn label_rect(said: &str, wire: &Wire) -> [f32; 4] {
    let ([w, h], [x, y]) = (label_size(said), wire.middle());
    [x - w / 2.0, y - h / 2.0, w, h]
}

pub(crate) fn label_size(said: &str) -> [f32; 2] {
    let [w, h] = size(if said.trim().is_empty() { " " } else { said }, shape_font(), Some(LABEL));
    [w.ceil().max(8.0) + 1.0 + 2.0 * ROOM[0], h + 2.0]
}

/// The longest line of an arrow's words.
const LABEL: f32 = 200.0;

// ── Drawing ──

/// The colour of words straight on the page.
fn words_ink(tone: Tone, toned: &Toned, mc: &MollyColors) -> rune::Color {
    if tone == Tone::Plain { mc.text } else { toned.ink }
}

pub(super) fn words(
    key: BoardKey,
    c: &Card,
    said: &str,
    of: TextSize,
    writing: Option<&TextEdit>,
    toned: &Toned,
    k: &Kit,
    mc: &MollyColors,
) -> El {
    let (font, ink) = (theme::board_text(of), words_ink(c.tone, toned, mc));
    let w = c.w - 2.0 * ROOM[0];
    let body = match writing {
        Some(edit) => field(key, c.id, edit, font, ink, "Text", ("text on the board", MAX_TEXT), Align::Start, k).w(w),
        None => text(said.to_owned()).font(font).color(ink).line_height_mode(LINES).wrap_anywhere().w(w),
    };
    col().w(c.w).px(ROOM[0]).py(ROOM[1]).child(body)
}

pub(super) fn shape(
    key: BoardKey,
    c: &Card,
    form: Form,
    said: &str,
    writing: Option<&TextEdit>,
    toned: &Toned,
    k: &Kit,
) -> El {
    let on = &toned.on;
    let (fill, line) = (on.composer_surface, toned.side);
    let figure = canvas_with(move |[w, h], _| {
        let r = [SIDE / 2.0, SIDE / 2.0, w - SIDE, h - SIDE];
        let path = outline(form, r);
        Shape::new().fill_path(&path, fill).stroke_path(&path, SIDE, LineCap::Round, line)
    })
    .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
    .a11y_hidden();
    let [w, _] = inside(form, [c.w, c.h]);
    let words = match writing {
        Some(edit) => Some(
            field(
                key,
                c.id,
                edit,
                shape_font(),
                on.text,
                "Words in the shape",
                ("a shape", MAX_TITLE),
                Align::Center,
                k,
            )
            .w(w),
        ),
        None if said.trim().is_empty() => None,
        None => Some(
            text(said.to_owned())
                .font(shape_font())
                .color(on.text)
                .line_height_mode(LINES)
                .wrap_anywhere()
                .align(Align::Center)
                .w(w),
        ),
    };
    col().size(c.w, c.h).center().child(figure).children(words)
}

/// A line `width` thick all the way round a shape, `off` away from its side.
pub(super) fn ring(form: Form, off: f32, width: f32, ink: Color) -> El {
    let out = Some(-off - width);
    canvas_with(move |[w, h], _| {
        let far = width / 2.0;
        // A slanted side moves out by more than its corners stand off across and down.
        let [dx, dy] = if form == Form::Diamond {
            let [a, b] = [w / 2.0 - off - width, h / 2.0 - off - width].map(|v| v.max(1.0));
            let long = a.hypot(b);
            [b, a].map(|side| (off + far) * (long / side - 1.0))
        } else {
            [0.0; 2]
        };
        let r = [far - dx, far - dy, w - width + 2.0 * dx, h - width + 2.0 * dy];
        Shape::new().stroke_path(&outline(form, r), width, LineCap::Round, ink)
    })
    .pin(out, out, out, out)
    .inert()
    .a11y_hidden()
}

/// A shape's outline in `r`.
fn outline(form: Form, [x, y, w, h]: [f32; 4]) -> Path {
    let round = |r: [f32; 2]| {
        // How far a quarter turn's middle points stand, for a curve that's nearly a circle's.
        let k = [r[0] * 0.447_715, r[1] * 0.447_715];
        Path::new()
            .move_to([x + r[0], y])
            .line_to([x + w - r[0], y])
            .cubic_to([x + w - k[0], y], [x + w, y + k[1]], [x + w, y + r[1]])
            .line_to([x + w, y + h - r[1]])
            .cubic_to([x + w, y + h - k[1]], [x + w - k[0], y + h], [x + w - r[0], y + h])
            .line_to([x + r[0], y + h])
            .cubic_to([x + k[0], y + h], [x, y + h - k[1]], [x, y + h - r[1]])
            .line_to([x, y + r[1]])
            .cubic_to([x, y + k[1]], [x + k[0], y], [x + r[0], y])
            .close()
    };
    match form {
        Form::Box => {
            let r = theme::RADIUS_OVERLAY.min(w / 2.0).min(h / 2.0);
            round([r, r])
        }
        Form::Oval => round([w / 2.0, h / 2.0]),
        Form::Diamond => {
            // Its corners are rounded a little, as a box's are.
            let (mx, my) = (x + w / 2.0, y + h / 2.0);
            let points = [[mx, y], [x + w, my], [mx, y + h], [x, my]];
            let r = (8.0 / (w / 2.0).hypot(h / 2.0)).min(0.4);
            let toward = |a: [f32; 2], b: [f32; 2]| [a[0] + (b[0] - a[0]) * r, a[1] + (b[1] - a[1]) * r];
            let mut path = Path::new().move_to(toward(points[0], points[1]));
            for i in 1..=4 {
                let (was, at, next) = (points[i - 1], points[i % 4], points[(i + 1) % 4]);
                path = path.line_to(toward(at, was)).quad_to(at, toward(at, next));
            }
            path.close()
        }
    }
}

/// An arrow as `wire` runs, laid out at the corner of `wire.bounds()`. Its words break the line, on
/// the colour of the page under them.
pub(crate) fn arrow(s: &Molly, key: BoardKey, c: &Card, wire: &Wire, look: Look, k: &Kit, dark: bool) -> El {
    let Kind::Arrow { text: said, heads, .. } = &c.kind else { return el() };
    let mc = &theme::colors(dark);
    let toned = theme::toned(c.tone, mc, dark);
    let [x, y, w, h] = wire.bounds();
    let ends = heads.ends();
    let path = wire.path([x, y], ends);
    let ink = toned.ink;
    // Seen from far away a line still has to be one.
    let thick = LINE.max(1.0 / look.scale.max(0.01));
    let mut shape = Shape::new();
    if look.selected {
        shape = shape.stroke_path(&path, thick + 5.0, LineCap::Round, ink.alpha(0.20));
    }
    let line = canvas_with(move |_, _| shape.clone().stroke_path(&path, thick, LineCap::Round, ink))
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .a11y_hidden();
    let writing =
        s.boards.get(&key).and_then(|ui| ui.editing.as_ref()).filter(|(id, _)| *id == c.id).map(|(_, edit)| edit);
    let words = (writing.is_some() || !said.trim().is_empty()).then(|| {
        let [lx, ly, lw, lh] = label_rect(writing.map_or(said.as_str(), |edit| edit.text.as_str()), wire);
        let (lx, lw) = if writing.is_some() { (lx - 12.0, lw + 24.0) } else { (lx, lw) };
        let words = match writing {
            Some(edit) => field(
                key,
                c.id,
                edit,
                shape_font(),
                mc.text,
                "Words on the arrow",
                ("an arrow", MAX_TITLE),
                Align::Center,
                k,
            )
            .w(lw - 2.0 * ROOM[0]),
            None => text(said.clone())
                .font(shape_font())
                .color(mc.text)
                .line_height_mode(LINES)
                .wrap_anywhere()
                .align(Align::Center)
                .w(lw - 2.0 * ROOM[0]),
        };
        row()
            .absolute(lx - x, ly - y)
            .size(lw, lh)
            .center()
            .radius(theme::RADIUS_MARK)
            .fill(theme::board_ground(mc))
            .child(words)
    });
    el().key(format!("board-card-{}", c.id))
        .role("group")
        .label(crate::streamer::plain(&super::label(s, c)))
        .size(w, h)
        .child(line)
        .children(words)
}

pub(super) fn ink(path: &str, tone: Tone, toned: &Toned, selected: bool, mc: &MollyColors) -> El {
    let (path, color) = (Path::from_svg(path), if tone == Tone::Plain { mc.text } else { toned.ink });
    canvas_with(move |_, _| {
        let shape = Shape::new();
        let shape =
            if selected { shape.stroke_path(&path, PEN + 5.0, LineCap::Round, color.alpha(0.20)) } else { shape };
        shape.stroke_path(&path, PEN, LineCap::Round, color)
    })
    .a11y_hidden()
}

/// A pen's line as it's kept: `points` of the board as path data from their own corner, and the
/// rect they fill. Points that say nothing new are left out, and the rest are joined by curves.
pub(crate) fn ink_from(points: &[[f32; 2]]) -> Option<(String, [f32; 4])> {
    let points = thinned(points, 0.6);
    let [x, y, w, h] = crate::board::model::bounds(points.iter().map(|p| [p[0], p[1], 0.0, 0.0]))?;
    let at = |p: [f32; 2]| format!("{} {}", tenth(p[0] - x), tenth(p[1] - y));
    let mid = |a: [f32; 2], b: [f32; 2]| [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
    let mut path = format!("M{}", at(points[0]));
    match points.as_slice() {
        // A tap is a dot.
        [one] => path.push_str(&format!("L{}", at([one[0] + 0.1, one[1]]))),
        [_, two] => path.push_str(&format!("L{}", at(*two))),
        more => {
            for pair in more[1..].windows(2) {
                path.push_str(&format!("Q{} {}", at(pair[0]), at(mid(pair[0], pair[1]))));
            }
            path.push_str(&format!("L{}", at(more[more.len() - 1])));
        }
    }
    Some((path, [x, y, w.max(1.0), h.max(1.0)]))
}

fn tenth(v: f32) -> f32 {
    (v * 10.0).round() / 10.0
}

/// `points` without those within `near` of the line the rest make.
fn thinned(points: &[[f32; 2]], near: f32) -> Vec<[f32; 2]> {
    let mut keep = vec![false; points.len()];
    let mut todo = Vec::new();
    if let Some(last) = points.len().checked_sub(1) {
        (keep[0], keep[last]) = (true, true);
        todo.push((0, last));
    }
    while let Some((a, b)) = todo.pop() {
        let far = |p: [f32; 2]| {
            let (dx, dy) = (points[b][0] - points[a][0], points[b][1] - points[a][1]);
            let long = dx.hypot(dy);
            if long < 0.001 {
                (p[0] - points[a][0]).hypot(p[1] - points[a][1])
            } else {
                ((p[0] - points[a][0]) * dy - (p[1] - points[a][1]) * dx).abs() / long
            }
        };
        let Some((at, gap)) = (a + 1..b).map(|i| (i, far(points[i]))).max_by(|x, y| x.1.total_cmp(&y.1)) else {
            continue;
        };
        if gap > near {
            keep[at] = true;
            todo.extend([(a, at), (at, b)]);
        }
    }
    points.iter().zip(keep).filter(|(_, keep)| *keep).map(|(p, _)| *p).collect()
}

/// The points a pen's line goes by, near enough to tell what's on it.
pub(crate) fn ink_points(path: &str) -> Vec<[f32; 2]> {
    let numbers: Vec<f32> = path
        .split(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | 'e')))
        .filter_map(|n| n.parse().ok())
        .collect();
    numbers.as_chunks::<2>().0.iter().map(|p| [p[0], p[1]]).collect()
}

// ── Writing ──

/// The place to write the words of `id`, over the very words it changes: `what` it is, and how many
/// characters that holds.
fn field(
    key: BoardKey,
    id: CardId,
    edit: &TextEdit,
    font: TextStyle,
    ink: rune::Color,
    label: &'static str,
    (what, most): (&'static str, usize),
    align: Align,
    k: &Kit,
) -> El {
    rune::text_input(edit, font)
        .key(EDITOR)
        .label(label)
        .min_h(font.line_height)
        .color(ink)
        .caret(ink, k.selection())
        .line_height_mode(LINES)
        .wrap_anywhere()
        .align(align)
        .max_len(most)
        .on_input_paste(move |s: &mut Molly, pasted, _| turn_down(s, key, id, pasted.text(), what, most))
        .on_edit_opt(move |s: &mut Molly| written_in(s, key, id))
        .return_inserts_newline(true)
        .on_submit(move |s: &mut Molly, tx| leave_card(s, key, id, tx))
        .on_escape(move |s: &mut Molly, tx| leave_card(s, key, id, tx))
        .chain_on_focus_change(move |s: &mut Molly, focused, _| {
            if !focused {
                finish_card(s, key, id)
            }
        })
        .on_any_press(move |s: &mut Molly, _, p: PointerEvent, _| pressed(s, key, id, p))
}
