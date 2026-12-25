//! The menu of a page. Molly draws it from what the engine tells, and Chromium's own never shows.

use browser_shared::address;
use browser_shared::message::{Id, Menu, MenuChoice, ToMolly};
use cef::*;

use crate::asks::Ask;
use crate::channel::{say, say_with};
use crate::tabs::{self, Tab};
use crate::{input, popups, text, tools};

/// The most of the selected text that Molly is told, in characters. Its menu only needs to know whether
/// there is any, and copying is Chromium's work. The chat takes 2000, and one more tells it that there
/// was more.
const LONGEST_SELECTION: usize = 2001;
/// Chromium takes no longer word into a person's own dictionary (`kMaxCustomDictionaryWordBytes`).
const LONGEST_WORD: usize = 99;

/// What the menu was opened on. A choice is only ever about this.
pub struct Target {
    image: Option<String>,
    spellings: Vec<String>,
}

const CAN_CUT: u32 = 1 << 2;
const CAN_COPY: u32 = 1 << 3;
const CAN_PASTE: u32 = 1 << 4;
const CAN_SELECT_ALL: u32 = 1 << 6;

wrap_context_menu_handler! {
    pub struct Menus { tab: u64 }

    impl ContextMenuHandler {
        fn on_before_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _params: Option<&mut ContextMenuParams>,
            model: Option<&mut MenuModel>,
        ) {
            let Some(model) = model else { return };
            model.clear();
            // Chromium doesn't ask who draws an empty menu.
            model.add_item(1, Some(&text::cef("-")));
        }

        fn run_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            params: Option<&mut ContextMenuParams>,
            _model: Option<&mut MenuModel>,
            callback: Option<&mut RunContextMenuCallback>,
        ) -> i32 {
            let (Some(params), Some(callback)) = (params, callback) else { return 0 };
            let Some(tab) = tabs::get(self.tab) else {
                callback.cancel();
                return 1;
            };
            open(&tab, params, callback);
            1
        }
    }
}

fn open(tab: &Tab, params: &ContextMenuParams, callback: &RunContextMenuCallback) {
    // In a preview an address could be of a program beside the page, which "open" would start.
    let web = |url: String| {
        Some(url)
            .filter(|u| tab.preview.is_none() && u.len() <= popups::LONGEST_ADDRESS && address::origin(u).is_some())
    };
    let image = Some(text::owned(params.source_url())).filter(|u| params.has_image_contents() != 0 && !u.is_empty());
    let mut spellings = CefStringList::new();
    params.dictionary_suggestions(Some(&mut spellings));
    // Chromium never offers more than five (`kMaxSuggestions`).
    let spellings: Vec<String> = spellings.into_iter().map(|s| text::line(&s, LONGEST_WORD)).collect();
    #[allow(clippy::unnecessary_cast, reason = "its type differs between systems")]
    let can = AsRef::<cef_dll_sys::cef_context_menu_edit_state_flags_t>::as_ref(&params.edit_state_flags()).0 as u32;
    let menu = Menu {
        x: params.xcoord().into(),
        y: params.ycoord().into(),
        link: web(text::owned(params.link_url())),
        image: image.is_some(),
        image_address: image.clone().and_then(web),
        selection: text::shown(&text::owned(params.selection_text()), LONGEST_SELECTION),
        editable: params.is_editable() != 0,
        cut: can & CAN_CUT != 0,
        copy: can & CAN_COPY != 0,
        paste: can & CAN_PASTE != 0,
        select_all: can & CAN_SELECT_ALL != 0,
        misspelled: text::line(&text::owned(params.misspelled_word()), LONGEST_WORD),
        spellings: spellings.clone(),
    };
    let id = tab.asks.hold(Ask::Menu { callback: callback.clone(), target: Target { image, spellings } });
    say(ToMolly::AsksMenu { tab: tab.number, id, menu });
}

pub fn answer(tab: &Tab, id: Id, choice: Option<MenuChoice>) {
    let Some(Ask::Menu { callback, target }) = tab.asks.take(id, |a| matches!(a, Ask::Menu { .. })) else { return };
    callback.cancel();
    let Some(host) = tab.host() else { return };
    match (choice, target.image) {
        (Some(MenuChoice::Edit(edit)), _) => input::edit(tab, edit),
        (Some(MenuChoice::Spelling(word)), _) if target.spellings.contains(&word) => {
            host.replace_misspelling(Some(&text::cef(&word)))
        }
        (Some(MenuChoice::CopyImage), Some(image)) => tools::measure(tab, &image.clone(), move |tab| {
            // With a longest side given, Chromium would also make small ones that big.
            if let Some(host) = tab.host() {
                host.download_image(Some(&text::cef(&image)), 0, 0, 0, Some(&mut Copied::new()));
            }
        }),
        (Some(MenuChoice::SaveImage), Some(image)) => host.start_download(Some(&text::cef(&image))),
        _ => {}
    }
}

wrap_download_image_callback! {
    struct Copied;

    impl DownloadImageCallback {
        fn on_download_image_finished(&self, _url: Option<&CefString>, _status: i32, image: Option<&mut Image>) {
            // A server can give another picture than the one that was measured.
            let Some(image) = image.filter(|i| i.is_empty() == 0 && tools::may_copy(i.width(), i.height())) else { return };
            let (mut width, mut height) = (0, 0);
            let Some(png) = image.as_png(1.0, 1, Some(&mut width), Some(&mut height)) else { return };
            let mut bytes = vec![0; png.size()];
            png.data(Some(&mut bytes), 0);
            say_with(ToMolly::CopiedPicture, bytes);
        }
    }
}
