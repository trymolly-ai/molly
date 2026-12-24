//! What can still be read of a damaged file. The file itself is kept beside it (`preserve`), so
//! nothing here has to be right about more than it can see.

use std::path::Path;

use serde::Deserialize;
use serde_json::{Map, Value};

use super::{Workspace, timeline_ids, timeline_path};
use crate::thread::{Item, Thread};

/// The messages of a damaged chat up to where the damage starts, leaving out any this Molly
/// can't read.
pub(super) fn timeline(bytes: &[u8]) -> Vec<Item> {
    let Some(Value::Array(items)) = whole_part(bytes) else { return Vec::new() };
    items.into_iter().filter_map(|item| serde_json::from_value(item).ok()).collect()
}

/// The workspace as far as either file says, with a chat for every history that neither lists.
pub(super) fn workspace(root: &Path, files: &[&[u8]]) -> Workspace {
    let mut best = files
        .iter()
        .filter_map(|bytes| fields(bytes))
        // The first is the newer one, so the backup has to know more chats to be chosen.
        .reduce(|best, next| if next.threads.len() > best.threads.len() { next } else { best })
        .unwrap_or_default();
    best.unique_bindings();
    let mut lost: Vec<usize> = timeline_ids(root)
        .unwrap_or_default()
        .into_iter()
        .filter(|id| best.threads.iter().all(|t| t.id != *id))
        .collect();
    lost.sort_unstable();
    best.threads.extend(lost.into_iter().filter_map(|id| unlisted(root, id)));
    best
}

/// A chat known only by its history: named by its first message, and as old as its file.
fn unlisted(root: &Path, id: usize) -> Option<Thread> {
    let path = timeline_path(root, id);
    let items = timeline(&std::fs::read(&path).ok()?);
    let asked = items.iter().find_map(|item| match item {
        Item::User { text, .. } => Some(text.as_str()),
        _ => None,
    })?;
    let mut chat = Thread::new(
        id,
        crate::overlays::toast::short_title(&asked.split_whitespace().collect::<Vec<_>>().join(" ")),
        None,
    );
    let saved = path
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|age| age.as_secs());
    if let Some(at) = saved {
        (chat.created_at, chat.updated_at) = (at, at);
    }
    Some(chat)
}

/// The workspace with every value left out that doesn't fit, such as a setting only another Molly
/// knows.
fn fields(bytes: &[u8]) -> Option<Workspace> {
    let kept = keep(whole_part(bytes)?, &|value| Workspace::deserialize(value).is_ok())?;
    Workspace::deserialize(&kept).ok()
}

/// `value` without the parts that keep it from fitting.
fn keep(value: Value, fits: &dyn Fn(&Value) -> bool) -> Option<Value> {
    if fits(&value) {
        return Some(value);
    }
    match value {
        Value::Array(items) => {
            let kept = items
                .into_iter()
                .filter_map(|item| keep(item, &|item| fits(&Value::Array(vec![item.clone()]))))
                .collect();
            Some(Value::Array(kept)).filter(fits)
        }
        Value::Object(all) if fits(&Value::Object(Map::new())) => {
            let mut kept = Map::new();
            for (name, value) in all {
                let alone = |value: &Value| fits(&Value::Object(Map::from_iter([(name.clone(), value.clone())])));
                if let Some(value) = keep(value, &alone) {
                    kept.insert(name, value);
                }
            }
            Some(Value::Object(kept)).filter(fits)
        }
        // Something it can't do without, such as a chat's id: at most one other value can go.
        Value::Object(all) => all.keys().find_map(|name| {
            let mut without = all.clone();
            without.remove(name);
            Some(Value::Object(without)).filter(fits)
        }),
        _ => None,
    }
}

/// The JSON in `bytes`, or of a file that was cut short or written over, what comes before that:
/// it ends after its last whole value, and everything still open there is closed.
fn whole_part(bytes: &[u8]) -> Option<Value> {
    let error = match serde_json::from_slice(bytes) {
        Ok(value) => return Some(value),
        Err(error) => error,
    };
    let line =
        bytes.split_inclusive(|b| *b == b'\n').take(error.line().saturating_sub(1)).map(<[u8]>::len).sum::<usize>();
    let sound = &bytes[..(line + error.column()).min(bytes.len())];
    let (mut open, mut ends) = (Vec::new(), Vec::new());
    let (mut quoted, mut escaped) = (false, false);
    for (at, byte) in sound.iter().enumerate() {
        match byte {
            _ if escaped => escaped = false,
            b'\\' if quoted => escaped = true,
            b'"' => quoted = !quoted,
            _ if quoted => {}
            b'{' => open.push(b'}'),
            b'[' => open.push(b']'),
            b'}' | b']' => {
                open.pop();
            }
            b',' => {
                ends.push((at, open.clone()));
                if ends.len() > 8 {
                    ends.remove(0);
                }
            }
            _ => {}
        }
    }
    // The damage can reach back past the last comma, never far.
    ends.into_iter().rev().find_map(|(at, open)| {
        let mut part = sound[..at].to_vec();
        part.extend(open.iter().rev());
        serde_json::from_slice(&part).ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_or_overwritten_file_keeps_what_comes_before() {
        let whole = r#"[{"kind":"user","text":"One, \"two\" [three]"},{"kind":"assistant","text":"Four"}]"#;
        assert_eq!(timeline(whole.as_bytes()).len(), 2);
        for end in 0..whole.len() {
            let kept = timeline(&whole.as_bytes()[..end]);
            assert_eq!(kept.len(), usize::from(end > whole.find("},{").unwrap() + 1), "{end}");
        }
        let mut wiped = whole.as_bytes().to_vec();
        wiped[60..].fill(0);
        assert!(matches!(&timeline(&wiped)[..], [Item::User { text, .. }] if text == "One, \"two\" [three]"));
        assert!(timeline(&[0; 4096]).is_empty());
    }

    #[test]
    fn only_what_another_molly_wrote_is_left_out() {
        let items =
            br#"[{"kind":"user","text":"Hello"},{"kind":"hologram","depth":3},{"kind":"assistant","text":"Hi"}]"#;
        assert_eq!(timeline(items).len(), 2);
        let kept = fields(br#"{"profile_name":"River","settings":{"color_mode":"Sepia","use_24h_time":true},
            "threads":[{"id":3,"title":"Kept","project":null,"pinned":"often"},{"title":"No id"},{"id":4,"title":"Also kept","project":null}],
            "active_thread":4}"#).unwrap();
        assert_eq!(kept.profile_name.as_deref(), Some("River"));
        assert!(kept.settings.use_24h_time);
        assert_eq!(
            kept.threads.iter().map(|t| (t.id, t.title.as_str())).collect::<Vec<_>>(),
            [(3, "Kept"), (4, "Also kept")]
        );
        assert_eq!(kept.active_thread, Some(4));
    }
}
