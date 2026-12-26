//! The last moments before Molly is killed: one small file with what changed since the last save.
//! Rewriting everything after each letter would keep the disk busy for nothing. This names the
//! exact save it follows, so after any other save it's never read. The next save clears it.
use super::{HashMap, Item, WORKSPACE_FILE, Workspace, patiently, place, read_optional, workspace_out};
use crate::state::Molly;
use crate::thread::Thread;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fs, io,
    ops::Range,
    path::Path,
    sync::Arc,
    time::UNIX_EPOCH,
};

pub(super) const LATEST_FILE: &str = "latest.json";
const VERSION: u32 = 1;

/// One save of the workspace: what it says, and when it was written. Molly writes the file anew for
/// every save, also when only a chat's history changed, so no other save has both.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Save {
    sum: String,
    at: u128,
}

impl Save {
    pub fn of(root: &Path, workspace: &[u8]) -> io::Result<Self> {
        let at = fs::metadata(root.join(WORKSPACE_FILE))?.modified()?;
        Ok(Self { sum: sum(workspace), at: at.duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos() })
    }
}

fn sum(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// The first line of the file. The rest is a `Latest`.
#[derive(Serialize, Deserialize)]
struct Head {
    version: u32,
    follows: Save,
    sum: String,
}

/// Chat items that changed, by their place, and how many there were and are.
#[derive(Serialize, Deserialize)]
pub(super) struct Items<T> {
    was: usize,
    now: usize,
    changed: Vec<(usize, T)>,
}

#[derive(Serialize, Deserialize)]
struct Body<T> {
    /// The workspace without its chats.
    workspace: Box<RawValue>,
    order: Vec<usize>,
    chats: Vec<Box<RawValue>>,
    items: BTreeMap<usize, Items<T>>,
}

/// What changed since the last save, on its way to the writer.
pub(super) struct Latest(Body<Arc<Item>>);

impl Latest {
    pub fn write(&self, root: &Path, follows: &Save) -> io::Result<()> {
        let Body { workspace, order, chats, items } = &self.0;
        let items = items
            .iter()
            .map(|(&id, i)| {
                let changed = i.changed.iter().map(|(at, item)| (*at, item.as_ref())).collect();
                (id, Items { was: i.was, now: i.now, changed })
            })
            .collect();
        let body = Body { workspace: workspace.clone(), order: order.clone(), chats: chats.clone(), items };
        let body = serde_json::to_vec(&body)?;
        let mut out = serde_json::to_vec(&Head { version: VERSION, follows: follows.clone(), sum: sum(&body) })?;
        out.push(b'\n');
        out.extend(body);
        // The system has it from here on, whatever becomes of Molly. Only a save waits for the disk.
        place(&root.join(LATEST_FILE), &out, false)
    }
}

pub(super) fn clear(root: &Path) {
    let path = root.join(LATEST_FILE);
    let _ = fs::remove_file(path.with_extension("json.tmp"));
    let _ = fs::remove_file(path);
}

/// What was read back, for the save it follows.
pub(super) struct Found {
    workspace: Workspace,
    order: Vec<usize>,
    chats: HashMap<usize, Thread>,
    pub items: BTreeMap<usize, Items<Item>>,
}

/// What changed after the save that `workspace` is, if that was kept whole. An error isn't an answer:
/// the file may well hold the last changes.
pub(super) fn read(root: &Path, workspace: &[u8]) -> io::Result<Option<Found>> {
    let Some(bytes) = patiently(|| read_optional(&root.join(LATEST_FILE)))? else { return Ok(None) };
    let saved = patiently(|| Save::of(root, workspace))?;
    Ok(found(&bytes, &saved))
}

fn found(bytes: &[u8], saved: &Save) -> Option<Found> {
    let end = bytes.iter().position(|b| *b == b'\n')?;
    let head: Head = serde_json::from_slice(&bytes[..end]).ok()?;
    let body = &bytes[end + 1..];
    if head.version != VERSION || head.sum != sum(body) || head.follows != *saved {
        return None;
    }
    let body: Body<Item> = serde_json::from_slice(body).ok()?;
    let workspace = Workspace::writable(body.workspace.get().as_bytes()).ok()?;
    let chats = body.chats.iter().map(|chat| serde_json::from_str::<Thread>(chat.get()).map(|t| (t.id, t)));
    Some(Found { workspace, order: body.order, chats: chats.collect::<Result<_, _>>().ok()?, items: body.items })
}

impl Found {
    /// Brings `saved` up to date, and says which chats went. Leaves it alone if they don't fit.
    pub fn bring(&mut self, saved: &mut Workspace) -> Option<HashSet<usize>> {
        let mut gone: HashSet<usize> = saved.threads.iter().map(|t| t.id).collect();
        let mut seen = HashSet::new();
        if !self.order.iter().all(|id| seen.insert(*id) && (self.chats.contains_key(id) || gone.contains(id))) {
            return None;
        }
        gone.retain(|id| !seen.contains(id));
        let mut chats: HashMap<usize, Thread> = saved.threads.drain(..).map(|t| (t.id, t)).collect();
        chats.extend(self.chats.drain());
        *saved = std::mem::take(&mut self.workspace);
        saved.threads = self.order.iter().filter_map(|id| chats.remove(id)).collect();
        Some(gone)
    }
}

impl Items<Item> {
    /// Whether these items were the ones it follows, and now are the latest.
    pub fn bring(self, items: &mut Vec<Item>) -> bool {
        let grown = self.changed.iter().filter(|(at, _)| *at >= self.was).map(|(at, _)| *at);
        if items.len() != self.was || !grown.eq(self.was..self.now.max(self.was)) {
            return false;
        }
        for (at, item) in self.changed {
            match items.get_mut(at) {
                Some(old) => *old = item,
                None => items.push(item),
            }
        }
        items.truncate(self.now);
        true
    }
}

/// The workspace at one moment: all but its chats, then each chat, one after another.
#[derive(Default)]
struct Moment {
    text: Vec<u8>,
    rest: usize,
    chats: Vec<(usize, Range<usize>, u64)>,
}

impl Moment {
    fn look(&mut self, s: &Molly) {
        self.text.clear();
        self.chats.clear();
        let words = "workspace contains only JSON values";
        serde_json::to_writer(&mut self.text, &workspace_out(s, &[])).expect(words);
        self.rest = self.text.len();
        for t in &s.threads {
            let from = self.text.len();
            serde_json::to_writer(&mut self.text, t).expect(words);
            self.chats.push((t.id, from..self.text.len(), t.rev));
        }
    }

    fn raw(&self, range: Range<usize>) -> Box<RawValue> {
        let text = std::str::from_utf8(&self.text[range]).expect("JSON is UTF-8");
        RawValue::from_string(text.to_owned()).expect("serde_json wrote it")
    }
}

pub(super) enum Change {
    None,
    Small(Latest),
    /// A chat's history changed that there's no copy of to compare with.
    Large,
}

/// What the last save held, and what was last seen since.
#[derive(Default)]
pub(super) struct Watch {
    saved: Moment,
    seen: Moment,
    next: Moment,
}

impl Watch {
    pub fn saved(&mut self, s: &Molly) {
        self.saved.look(s);
        self.seen.text.clear();
        self.seen.text.extend_from_slice(&self.saved.text);
        self.seen.chats.clone_from(&self.saved.chats);
        self.seen.rest = self.saved.rest;
    }

    /// What changed since the last save, if that's news. `handed` has the items saved then, and
    /// `skip` the chats whose items are never saved.
    pub fn change(&mut self, s: &Molly, handed: &HashMap<usize, Vec<Arc<Item>>>, skip: &HashSet<usize>) -> Change {
        self.next.look(s);
        if self.next.text == self.seen.text && self.next.chats == self.seen.chats {
            return Change::None;
        }
        let saved: HashMap<usize, (&Range<usize>, u64)> =
            self.saved.chats.iter().map(|(id, range, rev)| (*id, (range, *rev))).collect();
        let (mut chats, mut items) = (Vec::new(), BTreeMap::new());
        for (t, (id, range, rev)) in s.threads.iter().zip(&self.next.chats) {
            let was = saved.get(id);
            if was.is_none_or(|(was, _)| self.saved.text[(*was).clone()] != self.next.text[range.clone()]) {
                chats.push(self.next.raw(range.clone()));
            }
            if was.is_some_and(|(_, was)| was == rev) || skip.contains(id) {
                continue;
            }
            let Some(old) = handed.get(id) else { return Change::Large };
            let changed =
                t.items.iter().enumerate().filter(|(at, item)| old.get(*at).is_none_or(|old| **old != **item));
            let changed = changed.map(|(at, item)| (at, Arc::new(item.clone()))).collect();
            items.insert(*id, Items { was: old.len(), now: t.items.len(), changed });
        }
        let latest = Latest(Body {
            workspace: self.next.raw(0..self.next.rest),
            order: s.threads.iter().map(|t| t.id).collect(),
            chats,
            items,
        });
        std::mem::swap(&mut self.seen, &mut self.next);
        Change::Small(latest)
    }
}
