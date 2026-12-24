//! Keyboard shortcuts: one table, shown and searched in Settings › Shortcuts, which ⌘/ opens.

use rune::{El, row, text};
use rune_kit::Kit;

use crate::keymap::{Keymap, changeable};
use crate::theme;

/// One shortcut: where it works, what it's called, what it does, and its keys (alternatives).
pub struct Shortcut {
    pub group: &'static str,
    pub name: &'static str,
    pub desc: &'static str,
    pub keys: &'static [&'static str],
}

const fn sc(group: &'static str, name: &'static str, desc: &'static str, keys: &'static [&'static str]) -> Shortcut {
    Shortcut { group, name, desc, keys }
}

/// The groups, in the order they show.
pub const GROUPS: [&str; 8] = ["App", "Chat", "Composer", "Changes", "Board", "Notes", "Terminal", "Browser"];

/// Every shortcut Molly handles. A chord added to `shell::on_key`, `terminal_chord` or
/// `browser_key` belongs here too (a test holds them to it).
pub const SHORTCUTS: &[Shortcut] = &[
    sc("App", "New chat", "Start a new conversation", &["⌘N"]),
    sc("App", "Search chats", "Search commands, chats, notes and messages", &["⌘K"]),
    sc("App", "Next match", "Move forward through what a search found", &["⌘G"]),
    sc("App", "Previous match", "Move backward through what a search found", &["⇧⌘G"]),
    sc("App", "Search settings", "Find a preference while Settings is open", &["⌘F"]),
    sc("App", "Settings", "Open Settings, or go back from them", &["⌘,"]),
    sc("App", "Toggle sidebar", "Show or hide the sidebar", &["⇧⌘B", "⌃⌘S"]),
    sc("App", "Changes, Files, Browser and Terminal", "Show or hide them beside the chat", &["⌥⌘I"]),
    sc("App", "Next part of the window", "Go between the sidebar, the page and what’s beside it", &["F6", "⇧F6"]),
    #[cfg(target_os = "macos")]
    sc("App", "Full screen", "Fill the screen with this window, or go back", &["⌃⌘F"]),
    sc("App", "Keyboard shortcuts", "Open this list, or go back to where you were", &["⌘/"]),
    sc("App", "Undo", "Bring back a discarded change or a removed message, or undo a chat action", &["⌘Z"]),
    sc("App", "Close", "Close the open dialog, menu, or palette, or clear the chats you picked", &["Esc"]),
    sc("Chat", "Switch pane", "Focus the previous or next chat in the split", &["⌥⌘←", "⌥⌘→"]),
    sc("Chat", "Switch chat", "Open the previous or next visible chat in sidebar order", &["⌥⌘↑", "⌥⌘↓"]),
    sc("Chat", "Find", "Find words in this chat, or on its board", &["⌘F"]),
    sc(
        "Chat",
        "Open a chat by its number",
        "One of the first nine in the sidebar. Hold the key a moment to see their numbers",
        &["⌘1–9"],
    ),
    sc("Chat", "Next chat that needs you", "Open a chat waiting for your answer, or one that finished", &["⌘J"]),
    sc("Chat", "Scroll conversation", "Move one page up or down", &["PgUp", "PgDn"]),
    sc("Chat", "Your messages", "Go to your previous or next message in this chat", &["⌥↑", "⌥↓"]),
    sc("Chat", "Switch to the board", "Show the chat's board, or go back to the chat", &["⌥⌘B"]),
    sc(
        "Chat",
        "Focus the message box",
        "Put the cursor in the message box, with the words picked in the chat",
        &["⌘L"],
    ),
    sc("Chat", "Stop the agent", "Stop the turn running in this chat", &["⌘."]),
    sc("Composer", "Send message", "Send it, or let it wait while the agent works", &["Enter"]),
    sc("Composer", "Send and stay", "Start a chat from New chat, and stay there to start another", &["⌘Enter"]),
    sc("Composer", "New line", "Start a new line in the message", &["⇧Enter"]),
    sc("Composer", "Stop the agent", "Stop the running turn from the message box", &["Esc"]),
    sc("Composer", "Switch mode", "Go to the agent's next mode while writing a message", &["⇧Tab"]),
    sc("Composer", "Answer the agent", "Go from an empty message to the answers of a request", &["⇧Tab"]),
    sc("Composer", "New draft", "Keep what's written for later and start another", &["⌥⌘N"]),
    sc("Composer", "Switch draft", "Go to the previous or next draft in this chat", &["⌥⌘[", "⌥⌘]"]),
    sc("Changes", "Next or previous change", "Go through what changed, with Changes selected", &["J", "K"]),
    sc("Changes", "Next or previous file", "Go through the files that changed", &["]", "["]),
    sc("Changes", "Find in changes", "Go through the lines that say something", &["⌘F"]),
    sc("Changes", "Mark as reviewed", "Fold the file away and go on to the next", &["V"]),
    sc("Changes", "Move through lines", "Go up or down a line; with ⇧, pick several", &["↑", "↓"]),
    sc("Changes", "Comment", "Write to the agent about the line, or the lines picked", &["Enter"]),
    sc("Changes", "Discard a change", "Take the change the line is in back out of the file", &["⌫"]),
    sc("Board", "Next or previous", "Go through what's on the board", &["Tab", "⇧Tab"]),
    sc("Board", "Open or edit", "Write in a note, or open a file or chat", &["Enter"]),
    sc("Board", "Open as a page", "Write in the selected note with more room", &["⌘Enter"]),
    sc(
        "Board",
        "Go through a design",
        "While editing one: the next or previous part, or what a part is in",
        &["↓", "↑", "←"],
    ),
    sc("Board", "Pick several", "Keep what's selected as Tab goes on, or let go of it", &["⇧Enter"]),
    sc(
        "Board",
        "Tools",
        "Select, note, text, shape, oval, arrow, pen or design",
        &["V", "N", "T", "R", "O", "A", "P", "D"],
    ),
    sc("Board", "Add a chat", "Find a chat to put on the board", &["C"]),
    sc("Board", "Move", "Move the selection; with ⇧, a point at a time", &["↑", "↓", "←", "→"]),
    sc("Board", "Add the next one", "Put another beside the selection, with an arrow to it", &["⌘↑", "⌘↓", "⌘←", "⌘→"]),
    sc("Board", "Select all", "Select everything on the board", &["⌘A"]),
    sc("Board", "Copy, cut and paste", "Move things around a board, or to another one", &["⌘C", "⌘X", "⌘V"]),
    sc("Board", "Copy as a picture", "The selection or the whole board, to paste anywhere", &["⇧⌘C"]),
    sc("Board", "Duplicate", "Copy the selection beside itself", &["⌘D"]),
    sc("Board", "Drag a copy", "Hold it while dragging to leave the original where it is", &["⌥-drag"]),
    sc("Board", "Front or back", "Bring the selection to the front, or send it to the back", &["]", "["]),
    sc("Board", "Group", "Put a group around the selection", &["⌘G"]),
    sc("Board", "Ungroup", "Take the group away and leave what it holds", &["⇧⌘G"]),
    sc("Board", "Delete", "Delete the selection", &["⌫"]),
    sc("Board", "Undo and redo", "Take back the last change to the board, or put it back", &["⌘Z", "⇧⌘Z"]),
    sc("Board", "Zoom", "Look closer, or see more", &["+", "−"]),
    sc("Board", "Full size", "Zoom to 100%", &["1"]),
    sc("Board", "Show selection", "Fit the selection on the page", &["2"]),
    sc("Board", "Show everything", "Fit the whole board on the page", &["0"]),
    sc("Board", "Scroll the board", "Move one page up or down", &["PgUp", "PgDn"]),
    sc("Board", "Drag the page", "Hold it and drag from anywhere", &["Space"]),
    sc("Notes", "Headings, lists and more", "Choose what a line is, and go on writing", &["/"]),
    sc(
        "Notes",
        "Bold, italic and strikethrough",
        "Around the picked words, or what you type next",
        &["⌘B", "⌘I", "⇧⌘X"],
    ),
    sc("Notes", "Code", "Show the picked words as code", &["⌘E"]),
    sc("Notes", "Link", "Link the picked words, or paste an address over them", &["⌘K"]),
    sc("Notes", "Nest in a list", "Put an item under the one above, or back out", &["Tab", "⇧Tab"]),
    sc("Notes", "Stop writing", "Keep the note and go back to the board", &["Esc"]),
    sc("Terminal", "New terminal", "Open another terminal tab", &["⌘T"]),
    sc("Terminal", "Close terminal", "Close the terminal tab on screen", &["⌘W"]),
    sc("Terminal", "Switch terminal", "Go to the previous or next terminal tab", &["⇧⌘[", "⇧⌘]"]),
    sc("Terminal", "Find in terminal", "Search the terminal's screen and scrollback", &["⌘F"]),
    sc("Terminal", "Copy", "Copy the selected text", &["⌘C"]),
    sc("Terminal", "Paste", "Paste into the terminal", &["⌘V"]),
    sc("Terminal", "Open link", "Open a link in the Browser tab", &["⌘-click"]),
    sc("Browser", "New tab", "Open a new browser tab", &["⌘T"]),
    sc("Browser", "Close tab", "Close the browser tab on screen", &["⌘W"]),
    sc("Browser", "Address bar", "Put the cursor in the address bar", &["⌘L"]),
    sc("Browser", "Reload", "Reload the page, or stop it loading", &["⌘R", "⇧⌘R"]),
    sc("Browser", "Find in page", "Search the page's text", &["⌘F"]),
    sc("Browser", "Back and forward", "Go back or forward a page", &["⌘[", "⌘]"]),
    sc("Browser", "Switch tab", "Go to the previous or next browser tab", &["⇧⌘[", "⇧⌘]"]),
    sc("Browser", "Cancel", "Drop the comment, stop picking part of the page, or close Find", &["Esc"]),
];

/// The keys a row has now, as this desktop writes them; the terminal's own take Shift off macOS
/// (plain Ctrl is the shell's).
pub fn shortcut_keys(sh: &Shortcut, keymap: &Keymap) -> Vec<String> {
    let now: Vec<&str> =
        sh.keys.iter().filter_map(|key| if changeable(sh, key) { keymap.now(key) } else { Some(*key) }).collect();
    crate::keys::table(&now, sh.group == "Terminal")
}

/// The shortcuts matching `query` (by name, description, group or keys), each with its place in
/// [`SHORTCUTS`], in table order. With none, those whose names nearly match.
pub fn matching(query: &str, keymap: &Keymap) -> Vec<(usize, &'static Shortcut)> {
    let q = query.trim().to_lowercase();
    // `Ctrl + K` is how some write `Ctrl+K`.
    let keys = q.replace(" + ", "+");
    let wanted = crate::fuzzy::Query::new(&q);
    let all = || SHORTCUTS.iter().enumerate();
    let found: Vec<_> = all()
        .filter(|(_, s)| {
            wanted.fit(&format!("{} {} {}", s.group, s.name, s.desc), "").is_some()
                || s.keys.iter().any(|key| !(changeable(s, key) && keymap.changed(key)) && key.to_lowercase().contains(&keys))
                // As shown here too: `Ctrl+K` off macOS.
                || shortcut_keys(s, keymap).iter().any(|key| key.to_lowercase().contains(&keys))
        })
        .collect();
    if found.is_empty() { all().filter(|(_, s)| wanted.nearly(s.name, "")).collect() } else { found }
}

/// A shortcut's keycaps, one per alternative, written for this desktop (`⌘K` on a Mac, `Ctrl+K`
/// elsewhere).
pub fn keycaps(keys: &[&str], k: &Kit, mc: &theme::MollyColors) -> El {
    row().gap(4.0).center_y().children(crate::keys::table(keys, false).into_iter().map(|key| cap(key, k, mc)))
}

/// One keycap.
pub fn cap(keys: String, k: &Kit, mc: &theme::MollyColors) -> El {
    row()
        .h(22.0)
        .px(6.0)
        .center_y()
        .radius(theme::RADIUS_MARK)
        .fill(mc.hover)
        .child(text(keys).font(k.ty.text_xsmall).color(mc.text))
}

#[cfg(test)]
mod tests {
    use rune::{Key, KeyEvent, Mods, Tx};

    use super::*;
    use crate::state::{Molly, Overlay, RailTab};

    /// How the table writes a ⌘ chord: modifiers in the Mac's order, the key's unshifted face.
    fn chord(ev: &KeyEvent) -> String {
        let m = ev.mods;
        let Key::Command(c) = ev.key else { unreachable!("only ⌘ chords are swept") };
        // Off macOS Rune holds `ctrl` with every Ctrl chord: it is the ⌘ itself, not a ⌃ beside it.
        let extra_ctrl = m.ctrl && cfg!(target_os = "macos");
        let mut s: String =
            [(extra_ctrl, '⌃'), (m.alt, '⌥'), (m.shift, '⇧')].iter().filter(|(on, _)| *on).map(|(_, g)| *g).collect();
        s.push('⌘');
        s.push(match c {
            '{' => '[',
            '}' => ']',
            c => c.to_ascii_uppercase(),
        });
        s
    }

    /// Whether `keys` is in one of `group`'s rows, as this desktop writes both (off macOS the
    /// terminal's own shortcuts take Shift).
    fn listed(group: &[&str], keys: &str) -> bool {
        let keys = crate::keys::label(keys);
        SHORTCUTS
            .iter()
            .any(|s| group.contains(&s.group) && crate::keys::table(s.keys, s.group == "Terminal").contains(&keys))
    }

    type Handler = fn(&mut Molly, &KeyEvent, &mut Tx) -> bool;

    /// Every ⌘ chord (with ⇧, ⌥ or ⌃ too) one handler takes, from a state `setup` makes, with
    /// the modifiers Rune reports here: off macOS Ctrl is the command key, so `ctrl` comes with
    /// every chord and there is no separate ⌃ to add.
    fn handled(setup: fn() -> Molly, handler: Handler) -> Vec<String> {
        let mac = cfg!(target_os = "macos");
        let cmd = Mods { cmd: true, ctrl: !mac, ..Mods::default() };
        let mut mods = vec![cmd, Mods { shift: true, ..cmd }, Mods { alt: true, ..cmd }];
        if mac {
            mods.push(Mods { ctrl: true, ..cmd });
        }
        let mut found = Vec::new();
        let mut s = setup();
        for c in ('a'..='z').chain("0123456789[]\\/.,;'`-=".chars()) {
            for &m in &mods {
                let ev = KeyEvent { key: Key::Command(c), mods: m };
                if handler(&mut s, &ev, &mut Tx::default()) {
                    found.push(chord(&ev));
                    s = setup();
                }
            }
        }
        found
    }

    fn rail_on(tab: RailTab) -> Molly {
        let mut s = crate::tests::hermetic();
        s.rail.toggle();
        s.rail_tab = tab;
        s
    }

    #[test]
    fn every_chord_molly_handles_is_in_the_table() {
        let app = handled(crate::tests::hermetic, crate::shell::on_key);
        assert!(app.contains(&"⌘K".to_owned()) && app.contains(&"⇧⌘B".to_owned()), "{app:?}");
        for keys in &app {
            // ⇧⌘/ is ⌘/ on layouts where / needs ⇧.
            let keys = if keys == "⇧⌘/" { "⌘/" } else { keys };
            assert!(listed(&["App", "Chat", "Composer"], keys), "{keys} is handled by the app but not in SHORTCUTS");
        }
        let terminal = handled(
            || {
                let mut s = rail_on(RailTab::Terminal);
                s.new_terminal();
                s
            },
            |s, ev, tx| s.terminal_chord(ev, tx),
        );
        assert!(terminal.len() >= 4, "{terminal:?}");
        for keys in &terminal {
            assert!(listed(&["Terminal"], keys), "{keys} is handled in the terminal but not in SHORTCUTS");
        }
        let browser = handled(
            || {
                let mut s = rail_on(RailTab::Browser);
                s.browser.tabs = vec![1];
                s.browser.active = Some(1);
                s
            },
            |s, ev, tx| s.browser_key(ev, tx),
        );
        assert!(browser.len() >= 8, "{browser:?}");
        for keys in &browser {
            assert!(listed(&["Browser"], keys), "{keys} is handled in the browser but not in SHORTCUTS");
        }
        // Chords the sweep can't reach from a resting state: Esc over a dialog, ⌘. mid-turn, ⌘Z.
        let mut s = crate::tests::hermetic();
        s.overlay = Some(Overlay::CommandPalette);
        assert!(crate::shell::on_key(
            &mut s,
            &KeyEvent { key: Key::Escape, mods: Mods::default() },
            &mut Tx::default()
        ));
        for (group, keys) in
            [("App", "Esc"), ("Chat", "⌘."), ("App", "⌘Z"), ("Composer", "Enter"), ("Composer", "⇧Enter")]
        {
            assert!(listed(&[group], keys), "{keys} belongs in {group}");
        }
    }

    #[test]
    fn the_search_matches_groups_names_and_keys() {
        let none = Keymap::default();
        let keys = |q: &str| matching(q, &none).iter().flat_map(|(_, s)| s.keys.iter().copied()).collect::<Vec<_>>();
        let terminal = keys("terminal");
        for k in ["⌘T", "⌘W", "⇧⌘[", "⇧⌘]"] {
            assert!(terminal.contains(&k), "{k} in {terminal:?}");
        }
        assert!(
            matching("Terminal", &none)
                .iter()
                .all(|(_, s)| s.group == "Terminal" || s.name.contains("Terminal") || s.desc.contains("Terminal"))
        );
        assert_eq!(matching("⌘K", &none).iter().map(|(_, s)| s.name).collect::<Vec<_>>(), ["Search chats", "Link"]);
        let names = |q: &str| matching(q, &none).iter().map(|(_, s)| s.name).collect::<Vec<_>>();
        assert!(matching("no such shortcut", &none).is_empty());
        assert_eq!(names("sidebar toggle"), ["Toggle sidebar"], "words in any order");
        assert_eq!(names("toggle sidbar"), ["Toggle sidebar"], "a slip of the keyboard");
        assert_eq!(names(&crate::keys::label("⌘K").replace('+', " + ")), names("⌘K"));
        assert_eq!(matching("  ", &none).len(), SHORTCUTS.len());
        assert!(SHORTCUTS.iter().all(|s| GROUPS.contains(&s.group)));
        // The rail's tabs go by their names.
        assert!(!SHORTCUTS.iter().any(|s| s.desc.contains("Diff") || s.desc.contains("Plan")));
    }
}
