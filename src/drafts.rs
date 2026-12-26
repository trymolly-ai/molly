//! Composer drafts: what you typed (and attached) in each chat, and in a new chat, stays put
//! when you switch chats and when Molly quits. The composer holds the draft of
//! `draft_thread`; `sync_draft` (run from `poll`, before the view) swaps it for the active
//! chat's whenever the two differ, so nothing that switches chats has to know about drafts.
//!
//! A chat can hold several drafts. One is in its box, exactly as when it was the only one; the
//! others wait on the chat's `Shelf`, before and after it. Nothing on a shelf is ever empty, and
//! nothing leaves it by itself: sending empties the box and brings nothing up in its place.

use std::collections::{BTreeSet, HashMap};

use rune::TextEdit;
use serde::{Deserialize, Serialize};

use crate::board::model::{Author, CardId, Kind, MAX_CARDS, MAX_TEXT, NOTE_W};
use crate::chat_org::Undo;
use crate::state::{Molly, Overlay};
use crate::thread::{Attachment, ContextRef, Item, Thread};

/// The most drafts one chat takes, so a held key can't fill a chat with them.
pub(crate) const MAX_DRAFTS: usize = 50;

/// One unsent message; `thread` is `None` for the new-chat composer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Draft {
    pub thread: Option<usize>,
    pub text: String,
    pub attachments: Vec<Attachment>,
    pub context: Vec<ContextRef>,
    /// Pictures still being prepared for it. Each lands in the draft that holds its id, wherever
    /// that draft has gone by then.
    #[serde(skip)]
    pub(crate) preparing: Vec<uuid::Uuid>,
}

impl Draft {
    pub(crate) fn is_empty(&self) -> bool {
        self.text.trim().is_empty()
            && self.attachments.is_empty()
            && self.context.is_empty()
            && self.preparing.is_empty()
    }

    pub(crate) fn image_paths(&self) -> impl Iterator<Item = String> + '_ {
        image_paths(&self.attachments, &self.context)
    }

    /// Adds what `other` holds that this draft doesn't.
    fn merge(&mut self, other: Draft) {
        if self.text.trim().is_empty() {
            self.text = other.text;
        } else if !other.text.trim().is_empty() && other.text != self.text {
            self.text.push_str("\n\n");
            self.text.push_str(&other.text);
        }
        for a in other.attachments {
            if !self.attachments.contains(&a) {
                self.attachments.push(a);
            }
        }
        for c in other.context {
            if !self.context.contains(&c) {
                self.context.push(c);
            }
        }
    }
}

/// A chat's other drafts, in order: the ones before the draft in its box, and the ones after.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shelf {
    pub(crate) before: Vec<Draft>,
    pub(crate) after: Vec<Draft>,
}

impl Shelf {
    pub(crate) fn drafts(&self) -> impl Iterator<Item = &Draft> {
        self.before.iter().chain(&self.after)
    }

    fn drafts_mut(&mut self) -> impl Iterator<Item = &mut Draft> {
        self.before.iter_mut().chain(&mut self.after)
    }

    fn is_empty(&self) -> bool {
        self.before.is_empty() && self.after.is_empty()
    }

    fn keep_written(&mut self) {
        self.before.retain(|d| !d.is_empty());
        self.after.retain(|d| !d.is_empty());
    }
}

/// Saved shelves by chat. Each draft says whose it is, so a shelf needn't.
pub(crate) fn shelves_from(saved: Vec<Shelf>) -> HashMap<Option<usize>, Shelf> {
    let mut shelves: HashMap<_, Shelf> = HashMap::new();
    for mut shelf in saved {
        shelf.keep_written();
        let Some(chat) = shelf.drafts().next().map(|d| d.thread) else { continue };
        shelf.drafts_mut().for_each(|d| d.thread = chat);
        let kept = shelves.entry(chat).or_default();
        kept.before.append(&mut shelf.before);
        kept.after.append(&mut shelf.after);
    }
    shelves
}

/// A draft taken out of its chat's box, and what Undo needs to put it back.
#[derive(Clone, Debug, PartialEq)]
pub struct TakenDraft {
    /// Its place among the chat's drafts, from zero.
    pub(crate) at: usize,
    pub(crate) draft: Draft,
    /// The note it became on the chat's board.
    pub(crate) note: Option<CardId>,
}

impl Undo {
    /// The draft this change holds on to, which its pictures live as long as.
    pub(crate) fn draft(&self) -> Option<&Draft> {
        match self {
            Undo::Followup(_, _, draft) => Some(draft),
            Undo::Draft(taken) => Some(&taken.draft),
            _ => None,
        }
    }
}

/// The pictures removed chats leave behind: sent or drafted ones, and ones agents showed.
#[derive(Default)]
pub struct Pictures {
    pub(crate) sent: Vec<String>,
    pub(crate) shown: Vec<String>,
}

fn image_paths<'a>(files: &'a [Attachment], context: &'a [ContextRef]) -> impl Iterator<Item = String> + 'a {
    files
        .iter()
        .map(|a| a.path.clone())
        .chain(context.iter().filter_map(|c| crate::browser_annotate::annotation_path(c).or_else(|| c.picture.clone())))
}

/// The pictures on a board, in its notes or by themselves.
pub(crate) fn board_image_paths(board: &crate::board::model::Board) -> impl Iterator<Item = String> + '_ {
    card_image_paths(&board.cards)
}

pub(crate) fn card_image_paths<'a>(
    cards: impl IntoIterator<Item = &'a crate::board::model::Card> + 'a,
) -> impl Iterator<Item = String> + 'a {
    use crate::board::model::Kind;
    cards.into_iter().flat_map(|c| {
        let (files, context, own): (&[Attachment], &[ContextRef], _) = match &c.kind {
            Kind::Note { files, context, .. } => (files, context, None),
            Kind::File { path } => (&[], &[], Some(path.clone())),
            _ => (&[], &[], None),
        };
        image_paths(files, context).chain(own)
    })
}

pub(crate) fn thread_image_paths(thread: &Thread) -> impl Iterator<Item = String> + '_ {
    thread
        .items
        .iter()
        .filter_map(|item| match item {
            Item::User { attachments, context, .. } => Some(image_paths(attachments, context)),
            _ => None,
        })
        .flatten()
        .chain(thread.followups.iter().flat_map(Draft::image_paths))
        .chain(board_image_paths(&thread.board))
        .chain(thread.held.iter().chain(&thread.queued).flat_map(|prompt| image_paths(&prompt.files, &[])))
}

fn managed_image(path: &str) -> bool {
    crate::agent::is_pasted(path) || crate::browser_annotate::is_annotation(path)
}

impl Molly {
    fn image_in_use(&self, path: &str) -> bool {
        image_paths(&self.composer_files, &self.composer_context).any(|p| p == path)
            || self
                .drafts
                .values()
                .chain(self.shelves.values().flat_map(Shelf::drafts))
                .chain(self.undo_stack.iter().filter_map(Undo::draft))
                .flat_map(Draft::image_paths)
                .any(|p| p == path)
            || self.threads.iter().flat_map(thread_image_paths).any(|p| p == path)
            || self.board_has(path)
            || self.store.as_ref().is_some_and(crate::store::Store::has_hidden_history)
    }

    pub(crate) fn discard_unused_image(&mut self, path: &str) {
        self.discard_unused_images(std::iter::once(path.to_owned()));
    }

    pub(crate) fn discard_unused_images(&mut self, paths: impl IntoIterator<Item = String>) {
        let unused: Vec<_> = paths.into_iter().filter(|path| managed_image(path) && !self.image_in_use(path)).collect();
        self.discard_once_saved(unused);
    }

    /// One used again since it was let go of before waits for a newer save.
    fn discard_once_saved(&mut self, paths: impl IntoIterator<Item = String>) {
        self.discarded.extend(paths.into_iter().map(|path| (path, None)));
        if self.store.is_none() {
            // Nothing is ever saved, so nothing can come back.
            self.discard_after(Some(0));
        }
    }

    pub(crate) fn clear_composer_attachments(&mut self) {
        let files = std::mem::take(&mut self.composer_files);
        let context = std::mem::take(&mut self.composer_context);
        // One still being prepared finds no draft waiting for it, and goes.
        self.preparing_attachments.clear();
        for f in &files {
            self.missing_attachments.remove(&f.path);
        }
        for path in image_paths(&files, &context) {
            self.discard_unused_image(&path);
        }
    }

    /// Marks which of `files` can't be found now, and clears the mark on any that are back.
    /// Returns the first one missing.
    pub(crate) fn note_missing(&mut self, files: &[Attachment]) -> Option<String> {
        let mut first = None;
        for f in files {
            if f.is_there() {
                self.missing_attachments.remove(&f.path);
            } else {
                self.missing_attachments.insert(f.path.clone());
                first.get_or_insert_with(|| f.name.clone());
            }
        }
        first
    }

    /// Saves right away without the removed chats, and lets go of the pictures they had.
    pub(crate) fn discard_after_save(&mut self, pictures: Pictures) {
        if pictures.sent.is_empty() && pictures.shown.is_empty() {
            return;
        }
        self.discard_once_saved(pictures.sent.into_iter().chain(pictures.shown));
        self.persist_now();
    }

    /// `save` has everything as it is now, so it's the one that pictures let go of since the last
    /// wait for.
    pub(crate) fn discard_after(&mut self, save: Option<u64>) {
        if save.is_some() {
            self.discarded.values_mut().for_each(|waits_for| *waits_for = waits_for.or(save));
        }
        self.poll_discarded_images();
    }

    /// Deletes the pictures whose save is on disk, unless something has them again.
    pub(crate) fn poll_discarded_images(&mut self) {
        if self.discarded.is_empty() {
            return;
        }
        let landed = match &self.store {
            Some(store) => store.landed(),
            None if cfg!(test) || rune::is_headless() => 0,
            None => return,
        };
        let ready = self.discarded.extract_if(|_, save| save.is_some_and(|save| save <= landed));
        for path in ready.map(|(path, _)| path).collect::<Vec<_>>() {
            if crate::shown::is_stored(&path) {
                self.discard_shown(&path);
            } else if managed_image(&path) && !self.image_in_use(&path) {
                if crate::agent::is_pasted(&path) {
                    crate::attachment_image::remove_copy(&path);
                } else {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
    }

    /// Every unsent text and the chat it is for, detached windows' included.
    pub(crate) fn unsent_texts(&self) -> Vec<(String, String)> {
        let title = |id: Option<usize>| match id {
            None => Some("New chat".to_owned()),
            Some(id) => self.threads.iter().find(|t| t.id == id).map(|t| t.title.clone()),
        };
        let mut windows: Vec<_> = self
            .window_text
            .iter()
            .filter_map(|(key, edit)| Some((key.strip_prefix("chat-")?.parse::<usize>().ok()?, edit.text.clone())))
            .collect();
        windows.sort();
        let boxes = self.saved_drafts();
        let chats: BTreeSet<Option<usize>> =
            boxes.iter().map(|d| d.thread).chain(self.shelves.keys().copied()).collect();
        let shelf = |chat| self.shelves.get(chat);
        chats
            .iter()
            .flat_map(|chat| {
                shelf(chat)
                    .into_iter()
                    .flat_map(|s| &s.before)
                    .chain(boxes.iter().filter(move |d| d.thread == *chat))
                    .chain(shelf(chat).into_iter().flat_map(|s| &s.after))
            })
            .map(|d| (d.thread, d.text.clone()))
            .chain(windows.into_iter().map(|(id, text)| (Some(id), text)))
            .filter(|(_, text)| !text.trim().is_empty())
            .filter_map(|(id, text)| Some((title(id)?, text)))
            .collect()
    }

    pub(crate) fn copy_unsent_texts(&mut self) {
        let texts = self.unsent_texts();
        match texts.as_slice() {
            [] => {}
            [(_, text)] => self.copy_text(text.clone(), "copy-draft"),
            all => {
                let all = all.iter().map(|(title, text)| format!("{title}\n{text}")).collect::<Vec<_>>().join("\n\n");
                self.copy_text(all, "copy-draft");
            }
        }
    }

    pub(crate) fn draft_protection(&self, thread: Option<usize>) -> Option<&'static str> {
        let store = self.store.as_ref()?;
        if store.write_protected() {
            Some(if self.has_unsent_text(None) {
                "Molly can’t save right now. Copy your draft before you close it."
            } else {
                "Molly can’t save right now."
            })
        } else if let Some(id) = thread.filter(|&id| store.timeline_write_protected(id)) {
            Some(if self.has_unsent_text(Some(id)) {
                "Molly can’t read this chat’s saved history. Copy your draft to a new chat."
            } else {
                "Molly can’t read this chat’s saved history. Start a new chat."
            })
        } else {
            None
        }
    }

    /// Whether something typed in `thread` (or anywhere) hasn't been sent.
    fn has_unsent_text(&self, thread: Option<usize>) -> bool {
        let here = |id: Option<usize>| thread.is_none() || id == thread;
        let typed = |text: &str| !text.trim().is_empty();
        here(self.draft_thread) && typed(&self.composer.text)
            || self.drafts.values().any(|d| d.thread != self.draft_thread && here(d.thread) && typed(&d.text))
            || self.shelves.iter().any(|(id, shelf)| here(*id) && shelf.drafts().any(|d| typed(&d.text)))
            || self.window_text.iter().any(|(key, edit)| {
                let id = key.rsplit_once('-').and_then(|(_, id)| id.parse().ok());
                here(id) && typed(&edit.text)
            })
    }

    /// Which draft is in the box, from one, and how many this chat has. An empty box keeps its
    /// place while other drafts wait.
    pub(crate) fn draft_place(&self) -> (usize, usize) {
        let (before, after) = self.shelves.get(&self.draft_thread).map_or((0, 0), |s| (s.before.len(), s.after.len()));
        (before + 1, before + 1 + after)
    }

    /// Every draft of this chat in order, by its first words; `None` for an empty box's place.
    pub(crate) fn draft_lines(&self) -> Vec<Option<String>> {
        let line = |text: &str, files: &[Attachment], context: &[ContextRef], preparing: &[uuid::Uuid]| {
            first_words(text, files, context).or_else(|| (!preparing.is_empty()).then(|| "Image".to_owned()))
        };
        let waiting = |drafts: &[Draft]| {
            drafts.iter().map(|d| line(&d.text, &d.attachments, &d.context, &d.preparing)).collect::<Vec<_>>()
        };
        let (before, after) =
            self.shelves.get(&self.draft_thread).map(|s| (waiting(&s.before), waiting(&s.after))).unwrap_or_default();
        let now = line(&self.composer.text, &self.composer_files, &self.composer_context, &self.preparing_attachments);
        before.into_iter().chain([now]).chain(after).collect()
    }

    pub(crate) fn box_is_empty(&self) -> bool {
        self.composer.text.trim().is_empty()
            && !self.composer.is_composing()
            && self.composer_files.is_empty()
            && self.composer_context.is_empty()
            && self.preparing_attachments.is_empty()
    }

    /// Takes the draft out of the box, with the word an input method was still composing.
    fn empty_box(&mut self) -> Draft {
        self.composer.finish_composition();
        Draft {
            thread: self.draft_thread,
            text: std::mem::take(&mut self.composer.text),
            attachments: std::mem::take(&mut self.composer_files),
            context: std::mem::take(&mut self.composer_context),
            preparing: std::mem::take(&mut self.preparing_attachments),
        }
    }

    fn fill_box(&mut self, draft: Draft) {
        let focused = self.composer.focused;
        self.composer = TextEdit::new(draft.text);
        self.composer.focused = focused;
        self.composer_files = draft.attachments;
        self.composer_context = draft.context;
        self.preparing_attachments = draft.preparing;
        (self.command_sel, self.mention_sel) = (0, 0);
        (self.command_off, self.mention_off) = (false, false);
    }

    /// Takes the chat's drafts as one list, with the place of the box's draft in it, and whether
    /// it's there: nothing written is no draft.
    fn gather_drafts(&mut self) -> (Vec<Draft>, usize, bool) {
        self.sync_draft();
        let now = self.empty_box();
        let Shelf { before: mut all, after } = self.shelves.remove(&self.draft_thread).unwrap_or_default();
        let (at, written) = (all.len(), !now.is_empty());
        all.extend(written.then_some(now));
        all.extend(after);
        (all, at, written)
    }

    /// Puts draft `to` of `all` in the box and the others on either side of it.
    fn lay_out_drafts(&mut self, mut all: Vec<Draft>, to: usize) {
        let after = all.split_off((to + 1).min(all.len()));
        let shown = all.pop().unwrap_or_default();
        let shelf = Shelf { before: all, after };
        if !shelf.is_empty() {
            self.shelves.insert(self.draft_thread, shelf);
        }
        // Only the draft on screen needs its files looked for.
        self.note_missing(&shown.attachments);
        self.fill_box(shown);
        self.tiles.settle(self.draft_thread, self.composer_context.len(), self.composer_files.len());
        // An open menu or chip was about the draft that left.
        if matches!(self.overlay, Some(Overlay::ComposerMenu(_))) {
            self.overlay = None;
        }
        let (at, of) = self.draft_place();
        self.say(format!("Draft {at} of {of}"));
    }

    /// Brings draft `to` (from zero) into the box. The one there goes back to its place, or away
    /// when nothing is written in it.
    pub(crate) fn open_draft(&mut self, to: usize) {
        self.sync_draft();
        let (at, of) = self.draft_place();
        if to + 1 == at || to >= of {
            return;
        }
        let (all, at, written) = self.gather_drafts();
        self.lay_out_drafts(all, if !written && to > at { to - 1 } else { to });
    }

    /// The next draft, or the one before, round the ends.
    pub(crate) fn step_draft(&mut self, forward: bool) {
        self.sync_draft();
        let (at, of) = self.draft_place();
        if let Some(to) = crate::navigation::adjacent(Some(at - 1), of, forward) {
            self.open_draft(to);
        }
    }

    /// Puts what's written on the shelf and gives an empty box right after it. A box with nothing
    /// in it is that already.
    pub(crate) fn new_draft(&mut self) {
        self.sync_draft();
        if let Some(reason) = self.draft_protection(self.draft_thread) {
            return self.notify(reason);
        }
        if !self.box_is_empty() {
            if self.draft_place().1 >= MAX_DRAFTS {
                return self.notify(format!("A chat holds up to {MAX_DRAFTS} drafts. Send or delete one first."));
            }
            self.add_draft(Draft::default());
        }
        self.focus_composer_soon();
    }

    /// Brings `draft` into the chat box. An empty box takes it; otherwise it goes right after
    /// what's written there, which waits beside it.
    pub(crate) fn add_draft(&mut self, draft: Draft) {
        let (mut all, at, written) = self.gather_drafts();
        let to = at + usize::from(written);
        all.insert(to, Draft { thread: self.draft_thread, ..draft });
        self.lay_out_drafts(all, to);
        self.focus_composer_soon();
    }

    /// Takes the draft out of the box and shows its neighbour: the next one, or else the one
    /// before. `None` when nothing was written.
    fn take_draft(&mut self) -> Option<TakenDraft> {
        let (mut all, at, written) = self.gather_drafts();
        let draft = written.then(|| all.remove(at));
        let to = at.min(all.len().saturating_sub(1));
        self.lay_out_drafts(all, to);
        self.focus_composer_soon();
        draft.map(|draft| TakenDraft { at, draft, note: None })
    }

    #[cfg(all(test, unix))]
    pub(crate) fn shelves_for_test(&self) -> String {
        format!("{:?} {:?}", self.shelves, self.drafts)
    }

    #[cfg(all(test, unix))]
    pub(crate) fn undo_texts_for_test(&self) -> Vec<&str> {
        self.undo_stack.iter().filter_map(|u| u.draft()).map(|d| d.text.as_str()).collect()
    }

    pub(crate) fn delete_draft(&mut self) {
        if let Some(reason) = self.draft_protection(self.active_thread) {
            return self.notify(reason);
        }
        if let Some(taken) = self.take_draft() {
            self.push_undo(Undo::Draft(Box::new(taken)), "Draft deleted".into());
        }
    }

    /// Puts a deleted draft back in its place, in the box when its chat is the one open.
    pub(crate) fn put_draft_back(&mut self, taken: TakenDraft) {
        let TakenDraft { at, draft, note } = taken;
        let chat = draft.thread;
        let title = chat
            .map(|id| self.threads.iter().find(|t| t.id == id).map(|t| crate::overlays::toast::short_title(&t.title)));
        if let Some(None) = title {
            draft.image_paths().for_each(|path| self.discard_unused_image(&path));
            return self.notify("Can’t restore the draft because its chat was deleted.");
        }
        self.take_note_back(note, &draft);
        self.sync_draft();
        if chat == self.draft_thread {
            let (mut all, _, _) = self.gather_drafts();
            let at = at.min(all.len());
            all.insert(at, draft);
            self.lay_out_drafts(all, at);
            return self.focus_composer_soon();
        }
        // What waits in another chat's box stays there.
        let shelf = self.shelves.entry(chat).or_default();
        if at <= shelf.before.len() {
            shelf.before.insert(at, draft);
        } else {
            shelf.after.insert((at - shelf.before.len() - 1).min(shelf.after.len()), draft);
        }
        let place = title.flatten().map_or("a new chat".into(), |t| format!("“{t}”"));
        self.notify_activity(format!("Restored the draft in {place}"));
    }

    /// The note a draft became leaves the board as the draft comes back, unless the note has been
    /// changed since: then both stay.
    fn take_note_back(&mut self, note: Option<CardId>, draft: &Draft) {
        let Some(id) = note else { return };
        let same = |kind: &Kind| *kind == note_of(draft);
        if self.board(draft.thread).is_some_and(|b| b.cards.iter().any(|c| c.id == id && same(&c.kind))) {
            self.edit_board(draft.thread, Author::You, "Bring back to chat", |b| b.cards.retain(|c| c.id != id));
        }
    }

    /// Makes the draft in the box a note on this chat's board. One the board can't hold whole
    /// stays where it is.
    pub(crate) fn save_draft_to_board(&mut self) {
        self.sync_draft();
        self.composer.finish_composition();
        if self.box_is_empty() {
            return;
        }
        let key = self.board_key();
        let full = self.board(key).is_none_or(|b| b.cards.len() >= MAX_CARDS);
        let refusal = if let Some(reason) = self.draft_protection(key) {
            reason.to_owned()
        } else if !self.preparing_attachments.is_empty() {
            "Wait for Molly to prepare the image attachments.".into()
        } else if self.composer.text.trim().chars().count() > MAX_TEXT {
            "This draft is too long for one note. Split it, then save it.".into()
        } else if full {
            "The board is full. Delete something on it first.".into()
        } else {
            String::new()
        };
        if !refusal.is_empty() {
            return self.notify(refusal);
        }
        let near = self.board_middle(key);
        let Some(mut taken) = self.take_draft() else { return };
        let kind = note_of(&taken.draft);
        let height = crate::board::cards::natural_height(&kind, NOTE_W).unwrap_or(crate::board::model::MIN_H);
        taken.note = self
            .edit_board(key, Author::You, "Save to board", |board| {
                let [x, y] = board.free_spot([NOTE_W, height], near, None);
                board.add(kind, [x, y, NOTE_W, height], Author::You)
            })
            .flatten();
        if taken.note.is_none() {
            return self.put_draft_back(taken);
        }
        // On the board the note itself says so; anywhere else it went out of sight.
        if self.board_showing() {
            self.remember_undo(Undo::Draft(Box::new(taken)));
            self.say("Saved to board");
        } else {
            self.push_undo(Undo::Draft(Box::new(taken)), "Saved to board".into());
        }
    }

    /// The new chat became chat `id`: the drafts waiting beside the one just sent were written
    /// for the same work, so they go with it.
    pub(crate) fn hand_over_new_drafts(&mut self, id: usize) {
        if let Some(mut shelf) = self.shelves.remove(&None) {
            shelf.drafts_mut().for_each(|d| d.thread = Some(id));
            self.shelves.insert(Some(id), shelf);
        }
        for undo in &mut self.undo_stack {
            if let Undo::Draft(taken) = undo {
                taken.draft.thread = taken.draft.thread.or(Some(id));
            }
        }
    }

    /// The pictures on their way to the draft in a chat's box.
    pub(crate) fn pictures_due(&self, chat: Option<usize>) -> usize {
        if chat == self.draft_thread {
            self.preparing_attachments.len()
        } else {
            self.drafts.get(&chat).map_or(0, |d| d.preparing.len())
        }
    }

    /// A picture is ready, or couldn't be: the files of the draft it was made for, wherever that
    /// draft is now. `None` when the draft is gone.
    pub(crate) fn picture_done(&mut self, picture: uuid::Uuid) -> Option<&mut Vec<Attachment>> {
        self.draft_waiting_for(picture).map(|(files, _)| files)
    }

    /// The files and the context of the draft a picture was made for, which waits for it no more.
    pub(crate) fn draft_waiting_for(
        &mut self,
        picture: uuid::Uuid,
    ) -> Option<(&mut Vec<Attachment>, &mut Vec<ContextRef>)> {
        let take =
            |due: &mut Vec<uuid::Uuid>| due.iter().position(|d| *d == picture).map(|at| due.remove(at)).is_some();
        if take(&mut self.preparing_attachments) {
            return Some((&mut self.composer_files, &mut self.composer_context));
        }
        let undone = self.undo_stack.iter_mut().filter_map(|u| match u {
            Undo::Draft(taken) => Some(&mut taken.draft),
            _ => None,
        });
        self.drafts
            .values_mut()
            .chain(self.shelves.values_mut().flat_map(Shelf::drafts_mut))
            .chain(undone)
            .find_map(|d| take(&mut d.preparing).then_some((&mut d.attachments, &mut d.context)))
    }

    /// Drops what a picture that couldn't be prepared leaves empty.
    pub(crate) fn drop_empty_drafts(&mut self) {
        self.drafts.retain(|_, d| !d.is_empty());
        self.shelves.values_mut().for_each(Shelf::keep_written);
        self.shelves.retain(|_, shelf| !shelf.is_empty());
    }

    pub fn submit_composer(&mut self) {
        self.submit_composer_with(self.settings.followup_behavior);
    }

    /// Starts a chat from New chat and stays there, with the same folder, copy and agent chosen,
    /// so the next one only needs its words.
    pub(crate) fn submit_and_stay(&mut self) {
        if self.active_thread.is_some() {
            return self.submit_composer();
        }
        let copy = self.env_mode;
        self.send_composer();
        let Some(started) = self.active_thread else { return };
        self.start_new_chat();
        self.env_mode = copy;
        // The sidebar shows it at work. Without one, say where it went.
        if !self.sidebar_visible() {
            self.chat_toast(started, "started");
        }
    }

    pub(crate) fn submit_composer_with(&mut self, behavior: crate::state::FollowupBehavior) {
        if let Some(id) = self.active_thread
            && self.answer_typed(id, &self.composer.text.clone())
        {
            self.composer.clear();
            self.overlay = None;
            return;
        }
        if !self.active_turn_running() {
            return self.send_composer();
        }
        if !self.composer_ready() {
            return;
        }
        if !self.box_is_empty() {
            crate::board::input::add_about(self);
        }
        let Some(t) = self.threads.iter_mut().find(|t| Some(t.id) == self.active_thread && !t.archived) else { return };
        let draft = Draft {
            thread: Some(t.id),
            text: self.composer.text.trim().to_owned(),
            attachments: std::mem::take(&mut self.composer_files),
            context: std::mem::take(&mut self.composer_context),
            ..Draft::default()
        };
        if draft.is_empty() {
            return;
        }
        self.composer.clear();
        self.overlay = None;
        let id = t.id;
        self.submit_followup_draft(id, draft, behavior);
    }

    pub(crate) fn submit_followup_draft(&mut self, id: usize, draft: Draft, behavior: crate::state::FollowupBehavior) {
        if self.followup_behavior_for(id, behavior) == crate::state::FollowupBehavior::Steer {
            self.send_to_chat(id, draft.text, draft.attachments, draft.context);
        } else {
            self.enqueue_draft(id, draft);
        }
    }

    pub(crate) fn enqueue_draft(&mut self, id: usize, draft: Draft) {
        let access = self.access(id);
        let Some(t) = self.threads.iter_mut().find(|t| t.id == id && !t.archived) else { return };
        if t.followups.is_empty() {
            t.queue_access = Some(access);
        }
        t.followups.push(draft);
        t.only_its_task = false;
        t.touch();
    }

    /// Takes a queued message back into the box; what's written there waits as a draft beside it.
    pub fn edit_followup(&mut self, id: usize, index: usize) {
        if self.active_thread != Some(id) {
            return;
        }
        let Some(t) = self.threads.iter_mut().find(|t| t.id == id && index < t.followups.len()) else { return };
        let draft = t.followups.remove(index);
        t.queue_access = None;
        t.queue_later = None;
        t.touch();
        self.add_draft(draft);
    }

    pub fn remove_followup(&mut self, id: usize, index: usize) {
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == id && index < t.followups.len()) {
            let draft = t.followups.remove(index);
            if t.followups.is_empty() {
                t.queue_access = None;
                t.queue_later = None;
                t.panel = None;
            }
            t.touch();
            self.push_undo(crate::chat_org::Undo::Followup(id, index, Box::new(draft)), "Removed message".into());
        }
    }

    /// Puts the composer's text and files away under the chat they were typed in, and brings
    /// out the active chat's. Cheap when the chat didn't change; true when it did.
    pub fn sync_draft(&mut self) -> bool {
        let to = self.active_thread;
        if self.draft_thread == to {
            return false;
        }
        let from = self.draft_thread;
        let outgoing = self.empty_box();
        if outgoing.is_empty() {
            self.drafts.remove(&from);
        } else {
            self.drafts.insert(from, outgoing);
        }
        let incoming = self.drafts.remove(&to).unwrap_or_default();
        self.fill_box(incoming);
        self.draft_thread = to;
        self.carry_pane_drafts(from, to);
        self.drop_orphaned_drafts();
        true
    }

    /// Lets go of the drafts of chats that are gone, and the pictures only they held.
    fn drop_orphaned_drafts(&mut self) {
        let threads = &self.threads;
        let here = |id: &Option<usize>| id.is_none_or(|id| threads.iter().any(|t| t.id == id));
        let mut pictures = Vec::new();
        self.drafts.retain(|id, d| {
            here(id) || {
                pictures.extend(d.image_paths());
                false
            }
        });
        self.shelves.retain(|id, shelf| {
            here(id) || {
                pictures.extend(shelf.drafts().flat_map(Draft::image_paths));
                false
            }
        });
        for path in pictures {
            self.discard_unused_image(&path);
        }
    }

    /// The draft a chat will resume, or the nearest one waiting beside an empty box. An empty
    /// string can still have files or context.
    pub(crate) fn chat_draft(&self, id: usize) -> Option<&str> {
        self.box_draft(id).or_else(|| {
            let shelf = self.shelves.get(&Some(id))?;
            shelf.after.first().or(shelf.before.last()).map(|d| d.text.as_str())
        })
    }

    pub(crate) fn box_draft(&self, id: usize) -> Option<&str> {
        if self.draft_thread == Some(id) {
            return (!self.box_is_empty()).then_some(self.composer.text.as_str());
        }
        if !self.window_text.is_empty()
            && let Some(edit) = self.window_text.get(&crate::panes::text_key(id))
            && !edit.text.is_empty()
        {
            return Some(&edit.text);
        }
        self.drafts.get(&Some(id)).map(|draft| draft.text.as_str())
    }

    /// Every unsent draft, the one in the composer included, for the store.
    pub fn saved_drafts(&self) -> Vec<Draft> {
        let live = Draft {
            thread: self.draft_thread,
            text: self.composer.text.clone(),
            attachments: self.composer_files.clone(),
            context: self.composer_context.clone(),
            ..Draft::default()
        };
        let mut out: Vec<Draft> = self
            .drafts
            .values()
            .filter(|d| d.thread != self.draft_thread)
            .filter(|d| d.thread.is_none_or(|id| self.threads.iter().any(|t| t.id == id)))
            .cloned()
            .chain((!live.is_empty()).then_some(live))
            .collect();
        // Docking moves only the text into a pane editor. Attachments and context still
        // belong to the ordinary draft. Detached windows have independent drafts.
        for (key, edit) in &self.window_text {
            let Some(id) = key.strip_prefix("pane-").and_then(|id| id.parse::<usize>().ok()) else { continue };
            if edit.text.is_empty() || Some(id) == self.draft_thread || !self.threads.iter().any(|t| t.id == id) {
                continue;
            }
            if let Some(draft) = out.iter_mut().find(|d| d.thread == Some(id)) {
                draft.text.clone_from(&edit.text);
            } else {
                out.push(Draft { thread: Some(id), text: edit.text.clone(), ..Draft::default() });
            }
        }
        out.sort_by_key(|d| d.thread);
        out
    }

    /// The drafts waiting beside each chat's box, for the store.
    pub(crate) fn saved_shelves(&self) -> Vec<&Shelf> {
        let mut out: Vec<_> = self
            .shelves
            .iter()
            .filter(|(chat, _)| chat.is_none_or(|id| self.threads.iter().any(|t| t.id == id)))
            .collect();
        out.sort_by_key(|(chat, _)| **chat);
        out.into_iter().map(|(_, shelf)| shelf).collect()
    }

    /// Restores drafts from the last run and loads the active chat's into the composer. A file
    /// that can't be found stays, marked: its drive may only be disconnected. A file with two
    /// drafts for one chat keeps the words of both.
    pub fn restore_drafts(&mut self, saved: Vec<Draft>) {
        self.drafts.clear();
        for d in saved {
            self.note_missing(&d.attachments);
            if d.is_empty() {
                continue;
            }
            if let Some(kept) = self.drafts.get_mut(&d.thread) {
                kept.merge(d);
            } else {
                self.drafts.insert(d.thread, d);
            }
        }
        let active = self.drafts.remove(&self.active_thread).unwrap_or_default();
        self.fill_box(active);
        self.draft_thread = self.active_thread;
        self.drop_orphaned_drafts();
    }
}

/// What a message goes by in a list: its first line without the Markdown, or else the first
/// thing that goes with it.
pub(crate) fn first_words(text: &str, files: &[Attachment], context: &[ContextRef]) -> Option<String> {
    let line = Some(crate::activity::plain_line(text)).filter(|line| !line.is_empty());
    line.or_else(|| files.first().map(|a| a.name.clone()))
        .or_else(|| context.first().map(|c| c.title.clone()))
        // Marks alone (`---`) are still something written.
        .or_else(|| text.lines().find(|l| !l.trim().is_empty()).map(|l| crate::agent::first_line(l.trim())))
}

fn note_of(draft: &Draft) -> Kind {
    Kind::Note { text: draft.text.trim().to_owned(), files: draft.attachments.clone(), context: draft.context.clone() }
}

#[cfg(test)]
mod tests {
    use super::Draft;
    use crate::tests::hermetic;
    use crate::thread::{Attachment, Item, NOT_SENT_YET, NoticeAction, Prompt, Thread};

    fn note(path: &str) -> Attachment {
        Attachment { path: path.into(), name: "notes.md".into(), image: None }
    }

    #[test]
    fn a_sent_pasted_image_lives_until_the_last_chat_or_draft_releases_it() {
        let dir = crate::agent::pasted_dir().unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("pasted-{}.png", uuid::Uuid::now_v7()));
        std::fs::write(&path, b"fixture").unwrap();
        crate::attachment_image::record_copy(&path);
        let a = note(path.to_str().unwrap());
        let mut s = hermetic();
        let mut t = Thread::new(1, "Original".into(), None);
        t.push(crate::thread::Item::User {
            text: "Look".into(),
            attachments: vec![a.clone()],
            context: vec![],
            checkpoint: None,
        });
        s.threads.push(t);
        s.next_thread_id = 2;
        let fork = s.fork_thread(1, 0).unwrap();
        s.sync_draft();
        s.delete_thread(1);
        assert!(path.exists(), "the fork still references the image");
        s.drafts.insert(None, Draft { attachments: vec![a.clone()], ..Default::default() });
        s.delete_thread(fork);
        assert!(path.exists(), "the new-chat draft still references the image");
        s.sync_draft();
        assert_eq!(s.composer_files, vec![a.clone()]);
        s.remove_attachment(&a.path);
        assert!(!path.exists(), "no chat or draft references the image");

        std::fs::write(&path, b"fixture").unwrap();
        crate::attachment_image::record_copy(&path);
        let mut t = Thread::new(3, "Only chat".into(), None);
        t.push(crate::thread::Item::User {
            text: "Look".into(),
            attachments: vec![a],
            context: vec![],
            checkpoint: None,
        });
        s.threads.push(t);
        s.delete_thread(3);
        assert!(!path.exists(), "deleting the only referencing chat releases the image");
    }

    #[test]
    fn switching_chats_keeps_each_draft() {
        let mut s = hermetic();
        s.threads.push(Thread::new(1, "One".into(), None));
        s.threads.push(Thread::new(2, "Two".into(), None));

        s.composer.text = "new chat idea".into();
        s.active_thread = Some(1);
        s.sync_draft();
        assert_eq!(s.composer.text, "", "chat 1 starts empty");
        s.composer.text = "for chat one".into();
        s.composer_files = vec![note("/tmp/one.md")];

        s.active_thread = Some(2);
        s.sync_draft();
        assert_eq!(s.composer.text, "");
        assert!(s.composer_files.is_empty());

        s.active_thread = Some(1);
        s.sync_draft();
        assert_eq!(s.composer.text, "for chat one");
        assert_eq!(s.composer_files, vec![note("/tmp/one.md")]);

        s.start_new_chat();
        s.sync_draft();
        assert_eq!(s.composer.text, "new chat idea");

        // A deleted chat's draft goes with it.
        s.threads.retain(|t| t.id != 1);
        assert!(s.saved_drafts().iter().all(|d| d.thread != Some(1)));
    }

    #[test]
    fn sending_clears_the_draft() {
        let mut s = hermetic();
        s.composer.text = "hello".into();
        s.send_composer();
        s.sync_draft();
        assert!(s.saved_drafts().is_empty(), "nothing unsent is left: {:?}", s.saved_drafts());
        s.start_new_chat();
        s.sync_draft();
        assert_eq!(s.composer.text, "");
    }

    #[test]
    fn restoring_loads_the_active_chats_draft() {
        let mut s = hermetic();
        s.threads.push(Thread::new(4, "Four".into(), None));
        s.active_thread = Some(4);
        let here = env!("CARGO_MANIFEST_DIR").to_owned() + "/Cargo.toml";
        s.restore_drafts(vec![
            Draft {
                thread: Some(4),
                text: "keep going".into(),
                attachments: vec![note(&here), note("/nope/gone.md")],
                ..Default::default()
            },
            Draft { thread: None, text: "later".into(), attachments: Vec::new(), ..Default::default() },
            Draft { thread: Some(99), text: "orphan".into(), attachments: Vec::new(), ..Default::default() },
        ]);
        assert_eq!(s.composer.text, "keep going");
        assert_eq!(
            s.composer_files,
            vec![note(&here), note("/nope/gone.md")],
            "a file on a drive that isn't connected stays"
        );
        assert!(
            s.missing_attachments.contains("/nope/gone.md") && !s.missing_attachments.contains(&here),
            "and shows as missing"
        );
        let saved = s.saved_drafts();
        assert_eq!(saved.len(), 2, "the orphan is dropped: {saved:?}");
        s.start_new_chat();
        s.sync_draft();
        assert_eq!(s.composer.text, "later");
    }

    #[test]
    fn two_saved_drafts_for_one_chat_keep_the_words_of_both() {
        let mut s = hermetic();
        s.threads.push(Thread::new(4, "Four".into(), None));
        s.active_thread = Some(4);
        let here = env!("CARGO_MANIFEST_DIR").to_owned() + "/Cargo.toml";
        let draft =
            |thread, text: &str, attachments| Draft { thread, text: text.into(), attachments, ..Default::default() };
        s.restore_drafts(vec![
            draft(Some(4), "first", vec![note(&here)]),
            draft(None, "new chat", vec![]),
            draft(Some(4), "second", vec![note(&here)]),
            draft(None, "new chat", vec![]),
        ]);
        assert_eq!(s.composer.text, "first\n\nsecond");
        assert_eq!(s.composer_files, vec![note(&here)]);
        assert_eq!(s.drafts[&None::<usize>].text, "new chat", "the same words aren't doubled");
    }

    /// Archiving turns a held message into a draft. Sending that draft settles the notice under
    /// the message it was, also after a relaunch.
    #[test]
    fn sending_a_message_paused_by_archiving_settles_the_original_notice() {
        let user =
            |text: &str| Item::User { text: text.into(), attachments: vec![], context: vec![], checkpoint: None };
        let sent = |message: usize| {
            let mut p = Prompt::new("sent", vec![]);
            p.checkpoint_message = Some(message);
            p
        };
        let mut t = Thread::new(1, "Release".into(), None);
        t.push(user("Ship it"));
        t.push(Item::Notice { text: NOT_SENT_YET.into(), error: false, action: Some(NoticeAction::SendAgain) });
        let mut held = Prompt::new("Ship it", vec![]);
        held.checkpoint_message = Some(0);
        t.held.push(held);
        t.pause_queue();
        assert_eq!(t.followups.len(), 1);

        let items = std::mem::take(&mut t.items);
        let mut t: Thread = serde_json::from_str(&serde_json::to_string(&t).unwrap()).unwrap();
        t.items = items;
        let offers = |t: &Thread| matches!(&t.items[1], Item::Notice { action: Some(NoticeAction::SendAgain), .. });

        t.push(user("Something else"));
        t.settle_unsent_notices(&sent(1));
        assert!(offers(&t), "another message settles nothing");

        let draft = t.followups.remove(0);
        t.push(user(&draft.text));
        t.settle_unsent_notices(&sent(2));
        assert!(!offers(&t) && t.paused.is_empty());
        assert!(matches!(&t.items[1], Item::Notice { text, .. } if text != NOT_SENT_YET));
    }
}
