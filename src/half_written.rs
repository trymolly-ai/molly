//! Words begun outside the chat box: a review of a pull request, a commit message, comments on changed lines, files
//! and pages, a workflow being edited. They're saved as they're typed, so nothing that stops
//! Molly takes them. A review, a commit message and a workflow wait where they were written. What a comment is on
//! may be gone by then, so it goes where it was headed: its chat's box, with the lines or the
//! element it's about.

use rune::TextEdit;
use serde::{Deserialize, Serialize};

use crate::drafts::Draft;
use crate::state::Molly;
use crate::thread::ContextRef;

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct HalfWritten {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    reviews: Vec<Review>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    commits: Vec<Commit>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    workflows: Vec<crate::workflow::Edits>,
    /// Each chat's comments (`thread` is `None` for the new chat).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    comments: Vec<Draft>,
}

#[derive(Serialize, Deserialize)]
struct Review {
    folder: String,
    number: u64,
    words: String,
}

#[derive(Serialize, Deserialize)]
struct Commit {
    folder: String,
    branch: String,
    words: String,
}

impl HalfWritten {
    pub(crate) fn is_empty(&self) -> bool {
        self.reviews.is_empty() && self.commits.is_empty() && self.workflows.is_empty() && self.comments.is_empty()
    }

    /// The comments, as drafts for `Molly::restore_drafts` to add to the ones it has.
    pub(crate) fn take_comments(&mut self) -> Vec<Draft> {
        std::mem::take(&mut self.comments)
    }
}

pub(crate) fn half_written(s: &Molly) -> HalfWritten {
    let mut reviews: Vec<Review> = s
        .pr_detail
        .replies
        .iter()
        .filter(|(_, edit)| !edit.text.trim().is_empty())
        .map(|((folder, number), edit)| Review { folder: folder.clone(), number: *number, words: edit.text.clone() })
        .collect();
    // The same words are the same file.
    reviews.sort_by(|a, b| (&a.folder, a.number).cmp(&(&b.folder, b.number)));
    let mut commits: Vec<Commit> = s
        .git
        .drafts
        .iter()
        .filter(|(_, edit)| !edit.text.trim().is_empty())
        .map(|((folder, branch), edit)| Commit {
            folder: folder.clone(),
            branch: branch.clone(),
            words: edit.text.clone(),
        })
        .collect();
    commits.sort_by(|a, b| (&a.folder, &a.branch).cmp(&(&b.folder, &b.branch)));
    let mut workflows: Vec<_> =
        s.workflow_drafts.values().chain([&s.workflow_editor]).filter_map(crate::workflow::Editor::edits).collect();
    workflows.sort_by_key(crate::workflow::Edits::chat);

    let on_lines = s.diff_note.iter().map(|n| (n.chat, &n.context, &n.edit));
    let mut on_files: Vec<_> =
        s.file_note.iter().chain(s.files_watch.notes.values()).map(|n| (s.draft_thread, &n.context, &n.edit)).collect();
    on_files.sort_by_key(|(_, context, _)| (&context.title, &context.source));
    let mut comments: Vec<Draft> = on_lines
        .chain(on_files)
        .filter(|(.., edit)| !edit.text.trim().is_empty())
        .map(|(thread, context, edit)| Draft {
            thread,
            context: vec![with_note(context.clone(), &edit.text)],
            ..Draft::default()
        })
        .collect();
    comments.extend(
        s.browser
            .notes
            .sets
            .iter()
            .map(|set| Draft { thread: set.chat, context: set.contexts(), ..Draft::default() })
            .filter(|d| !d.context.is_empty()),
    );
    HalfWritten { reviews, commits, workflows, comments }
}

pub(crate) fn restore(s: &mut Molly, saved: HalfWritten) {
    s.pr_detail.replies.extend(saved.reviews.into_iter().map(|r| ((r.folder, r.number), TextEdit::new(r.words))));
    s.git.drafts.extend(saved.commits.into_iter().map(|c| ((c.folder, c.branch), TextEdit::new(c.words))));
    for edits in saved.workflows {
        let Some(t) = s.threads.iter().find(|t| t.id == edits.chat()) else { continue };
        s.workflow_drafts.insert(t.id, crate::workflow::Editor::resume(t, edits));
    }
}

pub(crate) fn with_note(mut context: ContextRef, note: &str) -> ContextRef {
    context.note = note.trim().to_owned();
    context
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;
    use crate::tests::hermetic;
    use crate::thread::Thread;
    use rune_kit::diff::{FileDiff, LineRange, LineRef, Side};

    /// Molly opened again, after `write` and no goodbye, twice: the second must not add to the first.
    fn after(write: impl FnOnce(&mut Molly)) -> Molly {
        let root = std::env::temp_dir().join(format!("molly-half-written-{}", uuid::Uuid::now_v7()));
        let (mut store, loaded) = Store::open_at(root.clone());
        let mut s = hermetic();
        s.apply_workspace(loaded);
        s.threads = vec![Thread::new(7, "Trip".into(), None), Thread::new(8, "Shop".into(), None)];
        (s.active_thread, s.draft_thread, s.next_thread_id) = (Some(7), Some(7), 9);
        write(&mut s);
        for _ in 0..2 {
            store.sync(&s);
            assert!(store.saved());
            drop(store);
            let (next, loaded) = Store::open_at(root.clone());
            store = next;
            s = hermetic();
            s.apply_workspace(loaded);
        }
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
        s
    }

    fn comment(s: &mut Molly, words: &str) {
        s.rail_diffs.set_files(vec![FileDiff::from_texts("a.rs", "one\ntwo\n", "one\n2\n")]);
        let mut tx = rune::Tx::default();
        crate::rail::open_diff_note(s, LineRange::line(0, LineRef::new(Side::New, 2)), &mut tx);
        s.diff_note.as_mut().unwrap().edit = TextEdit::new(words);
    }

    #[test]
    fn a_review_a_commit_message_and_a_workflow_wait_where_they_were_written() {
        let s = after(|s| {
            s.pr_detail.replies.insert(("/work/app".into(), 12), TextEdit::new("This needs a test.\n"));
            s.pr_detail.replies.insert(("/work/app".into(), 13), TextEdit::new(" "));
            s.git.drafts.insert(("/work/app".into(), "main".into()), TextEdit::new("Take a discount code"));
            s.edit_workflow(8);
            *s.workflow_editor.step(0, 0) = TextEdit::new("Read the notes");
            s.workflow_editor.add();
            s.edit_workflow(7);
            assert_eq!(half_written(s).workflows.len(), 1, "one opened and left as it was isn't kept");
        });
        assert_eq!(s.pr_detail.replies.len(), 1);
        assert_eq!(s.pr_detail.replies[&("/work/app".to_owned(), 12)].text, "This needs a test.\n");
        assert_eq!(s.git.drafts[&("/work/app".to_owned(), "main".to_owned())].text, "Take a discount code");
        assert!(s.workflow_unsaved(8) && !s.workflow_unsaved(7));
        let mut s = s;
        s.edit_workflow(8);
        assert_eq!(s.workflow_editor.steps.iter().map(|e| e.text.as_str()).collect::<Vec<_>>(), ["Read the notes", ""]);
        assert!(s.threads.iter().all(|t| t.workflow.is_none()), "it's still only being written");
    }

    #[test]
    fn a_comment_half_written_is_in_its_chats_box() {
        let s = after(|s| {
            s.composer = TextEdit::new("Also check");
            comment(s, "Rename this ");
        });
        assert_eq!(s.composer.text, "Also check");
        let [chip] = s.composer_context.as_slice() else { panic!("{:?}", s.composer_context) };
        assert_eq!((chip.source.as_str(), chip.note.as_str()), ("After · L2", "Rename this"));
        let s = after(|s| comment(s, " "));
        assert!(s.composer_context.is_empty() && s.diff_note.is_none(), "a box nobody wrote in is no comment");
    }

    #[test]
    fn going_to_another_project_leaves_the_comment_with_its_chat() {
        let mut s = hermetic();
        s.threads = vec![Thread::new(7, "Trip".into(), None), Thread::new(8, "Shop".into(), Some(3))];
        (s.active_thread, s.draft_thread) = (Some(7), Some(7));
        comment(&mut s, "Rename this");
        s.active_thread = Some(8);
        s.sync_draft();
        s.select_project(Some(3));
        assert!(s.diff_note.is_none() && s.composer_context.is_empty());
        s.active_thread = Some(7);
        s.sync_draft();
        assert_eq!(s.composer_context.iter().map(|c| c.note.as_str()).collect::<Vec<_>>(), ["Rename this"]);
    }

    #[test]
    fn comments_on_a_page_are_in_their_chats_box() {
        let mark = |tag| {
            serde_json::json!({
                "kind": "element", "at": [0.5, 0.5],
                "anchor": { "path": "body > a", "tag": tag, "text": "" },
                "about": { "selector": tag, "name": "Buy", "text": "" },
            })
        };
        let s = after(|s| {
            let mut set = crate::browser_notes::Set::new(1, Some(8));
            set.keep(1, "https://x.test/", &mark("button"), "Make it green");
            set.draft(2, "https://x.test/", &mark("a"), [0.0; 6]);
            set.edit = TextEdit::new("Too small");
            s.browser.notes.sets.push(set);
        });
        let notes: Vec<_> = s.drafts[&Some(8)].context.iter().map(|c| (c.title.as_str(), c.note.as_str())).collect();
        assert_eq!(notes, [("button \"Buy\"", "Make it green"), ("a \"Buy\"", "Too small")]);
        assert!(s.composer_context.is_empty());
    }

    #[test]
    fn a_failed_read_of_changes_keeps_the_comment() {
        let mut s = hermetic();
        s.active_project = None;
        comment(&mut s, "Rename this");
        s.reset_changes(Some("Git took too long.".into()));
        assert_eq!(s.diff_note.as_ref().map(|n| n.edit.text.as_str()), Some("Rename this"));
        comment(&mut s, "");
        s.diff_note.as_mut().unwrap().edit = TextEdit::default();
        s.reset_changes(None);
        assert!(s.diff_note.is_none(), "an empty box goes with its lines");
    }
}
