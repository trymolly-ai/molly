//! What Chromium tells about a tab, handed to where it's dealt with.

use browser_shared::message::ToMolly;
use cef::*;

use crate::channel::say;
use crate::requests::{Ground, Requests};
use crate::tabs::{self, Tab};
use crate::{asks, downloads, input, menus, permissions, popups, text, view};

wrap_client! {
    struct Page {
        asks: JsdialogHandler,
        commands: CommandHandler,
        display: DisplayHandler,
        downloads: DownloadHandler,
        files: DialogHandler,
        finds: FindHandler,
        focus: FocusHandler,
        life: LifeSpanHandler,
        loading: LoadHandler,
        menus: ContextMenuHandler,
        permissions: PermissionHandler,
        requests: RequestHandler,
        drawing: RenderHandler,
    }

    impl Client {
        fn jsdialog_handler(&self) -> Option<JsdialogHandler> { Some(self.asks.clone()) }
        fn command_handler(&self) -> Option<CommandHandler> { Some(self.commands.clone()) }
        fn display_handler(&self) -> Option<DisplayHandler> { Some(self.display.clone()) }
        fn download_handler(&self) -> Option<DownloadHandler> { Some(self.downloads.clone()) }
        fn dialog_handler(&self) -> Option<DialogHandler> { Some(self.files.clone()) }
        fn find_handler(&self) -> Option<FindHandler> { Some(self.finds.clone()) }
        fn focus_handler(&self) -> Option<FocusHandler> { Some(self.focus.clone()) }
        fn life_span_handler(&self) -> Option<LifeSpanHandler> { Some(self.life.clone()) }
        fn load_handler(&self) -> Option<LoadHandler> { Some(self.loading.clone()) }
        fn context_menu_handler(&self) -> Option<ContextMenuHandler> { Some(self.menus.clone()) }
        fn permission_handler(&self) -> Option<PermissionHandler> { Some(self.permissions.clone()) }
        fn request_handler(&self) -> Option<RequestHandler> { Some(self.requests.clone()) }
        fn render_handler(&self) -> Option<RenderHandler> { Some(self.drawing.clone()) }
    }
}

pub fn of(tab: &Tab) -> Client {
    let number = tab.number;
    let ground = tab.preview.clone().map_or(Ground::Web, Ground::Preview);
    Page::new(
        asks::Dialogs::new(number),
        Commands::new(),
        Showing::new(number),
        downloads::Downloads::new(number),
        Files::new(tab.preview.is_some()),
        input::Finds::new(number),
        input::Focusing::new(number),
        popups::Life::new(number),
        Loading::new(number),
        menus::Menus::new(number),
        permissions::Permissions::new(number),
        Requests::new(number, ground),
        view::Drawing::new(number),
    )
}

/// Going back and forward, editing and zooming. Chromium knows many more commands, such as printing
/// or its task manager, and some have keys. Molly has none of their windows.
const COMMANDS: [i32; 8] = [33000, 33001, 36000, 36001, 36003, 38001, 38002, 38003];

wrap_command_handler! {
    struct Commands;

    impl CommandHandler {
        fn on_chrome_command(&self, _browser: Option<&mut Browser>, command: i32, _disposition: WindowOpenDisposition) -> i32 {
            // Chromium's own menu for text has the numbers from 50150 to 50157.
            (!COMMANDS.contains(&command) && !(50150..=50157).contains(&command)).into()
        }
    }
}

// Choosing a file for a page. On the web that's the system's own window. A preview gets none.
wrap_dialog_handler! {
    struct Files { preview: bool }

    impl DialogHandler {
        fn on_file_dialog(
            &self,
            _browser: Option<&mut Browser>,
            _mode: FileDialogMode,
            _title: Option<&CefString>,
            _path: Option<&CefString>,
            _filters: Option<&mut CefStringList>,
            _extensions: Option<&mut CefStringList>,
            _descriptions: Option<&mut CefStringList>,
            callback: Option<&mut FileDialogCallback>,
        ) -> i32 {
            if !self.preview { return 0; }
            if let Some(callback) = callback { callback.cancel(); }
            1
        }
    }
}

wrap_display_handler! {
    struct Showing { tab: u64 }

    impl DisplayHandler {
        fn on_address_change(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, url: Option<&CefString>) {
            let Some(tab) = tabs::get(self.tab).filter(|t| t.under_way() && frame.is_some_and(|f| f.is_main() != 0)) else { return };
            let url = tab.shown(&text::given(url));
            tab.moved(|at| at.url = url);
        }

        fn on_title_change(&self, _browser: Option<&mut Browser>, title: Option<&CefString>) {
            if let Some(tab) = tabs::get(self.tab).filter(|t| t.under_way()) { tab.titled(&text::given(title)); }
        }

        fn on_console_message(
            &self,
            _browser: Option<&mut Browser>,
            _level: LogSeverity,
            _message: Option<&CefString>,
            _source: Option<&CefString>,
            _line: i32,
        ) -> i32 {
            // What a page writes stays out of the log.
            1
        }

        #[cfg(target_os = "linux")]
        fn on_cursor_change(&self, _browser: Option<&mut Browser>, _cursor: std::ffi::c_ulong, kind: CursorType, _own: Option<&CursorInfo>) -> i32 {
            input::cursor(self.tab, kind);
            1
        }

        #[cfg(target_os = "macos")]
        fn on_cursor_change(&self, _browser: Option<&mut Browser>, _cursor: *mut u8, kind: CursorType, _own: Option<&CursorInfo>) -> i32 {
            input::cursor(self.tab, kind);
            1
        }

        #[cfg(windows)]
        fn on_cursor_change(&self, _browser: Option<&mut Browser>, _cursor: sys::HCURSOR, kind: CursorType, _own: Option<&CursorInfo>) -> i32 {
            input::cursor(self.tab, kind);
            1
        }
    }
}

const ABORTED: i32 = -3;
/// Chromium's own words for an address it doesn't open.
const REFUSED: [i32; 3] = [-301, -302, -311];

wrap_load_handler! {
    struct Loading { tab: u64 }

    impl LoadHandler {
        fn on_loading_state_change(&self, _browser: Option<&mut Browser>, loading: i32, back: i32, forward: i32) {
            let Some(tab) = tabs::get(self.tab) else { return };
            if !tab.under_way() {
                if loading == 0 { tab.blank_done(); }
                return;
            }
            let back = back != 0 && !tab.empty();
            tab.moved(|at| (at.loading, at.back, at.forward) = (loading != 0, back, forward != 0));
        }

        fn on_load_start(&self, _browser: Option<&mut Browser>, frame: Option<&mut Frame>, _how: TransitionType) {
            let (Some(tab), Some(frame)) = (tabs::get(self.tab), frame.filter(|f| f.is_main() != 0)) else { return };
            tab.new_document(&text::owned(frame.url()));
        }

        fn on_load_error(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            code: Errorcode,
            words: Option<&CefString>,
            url: Option<&CefString>,
        ) {
            let Some(tab) = tabs::get(self.tab).filter(|_| frame.is_some_and(|f| f.is_main() != 0)) else { return };
            #[allow(clippy::unnecessary_cast, reason = "its type differs between systems")]
            let code = code.get_raw() as i32;
            if code != ABORTED { tab.begun(); }
            match code {
                // Another page or a download took its place.
                ABORTED => {}
                code if REFUSED.contains(&code) => say(ToMolly::Refused { tab: self.tab }),
                _ => say(ToMolly::LoadFailed { tab: self.tab, url: tab.shown(&text::given(url)), why: text::given(words) }),
            }
        }
    }
}
