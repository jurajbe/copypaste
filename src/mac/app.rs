//! The running app: menu bar icon, shortcut, clipboard watching, popup.
//!
//! AppKit may call back into the controller while it is being told to do
//! something, so `engine` must never stay borrowed across an AppKit call that
//! can do that (reloading the table, showing or hiding the panel).

use super::clipboard::{self, Clipboard, Reading};
use super::popup::{IMAGE_ROW, Popup, TEXT_ROW, THUMB, row_view};
use copypaste::engine::{Engine, Snapshot};
use copypaste::history::Content;
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate, NSControlStateValueOff,
    NSControlStateValueOn, NSControlTextEditingDelegate, NSEvent, NSEventModifierFlags, NSImage,
    NSMenu, NSMenuDelegate, NSMenuItem, NSSearchFieldDelegate, NSStatusBar, NSStatusItem,
    NSTableColumn, NSTableView, NSTableViewDataSource, NSTableViewDelegate, NSTextFieldDelegate,
    NSTextInputClient, NSTextView, NSVariableStatusItemLength, NSView, NSWindowDelegate,
};
use objc2_foundation::{
    NSActivityOptions, NSIndexSet, NSNotification, NSProcessInfo, NSRunLoop, NSRunLoopCommonModes,
    NSString, NSTimer, NSUserDefaults, ns_string,
};
use objc2_service_management::{SMAppService, SMAppServiceStatus};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::time::Duration;

/// macOS doesn't announce clipboard changes, so this is how often we look.
const POLL_SECONDS: f64 = 0.25;
/// How many looks an app gets to finish writing before we take it as it is.
const SETTLE_POLLS: u8 = 2;
/// Time for focus to return to the user's app before pressing ⌘V.
const PASTE_DELAY_SECONDS: f64 = 0.08;

const SHORTCUT_SETTING: &str = "shortcut";
const SHORTCUTS: [(&str, &str); 4] = [
    ("⌃⌘V", "control+super+KeyV"),
    ("⇧⌘V", "shift+super+KeyV"),
    ("⌥⌘V", "alt+super+KeyV"),
    ("⌃⌥V", "control+alt+KeyV"),
];

pub struct State {
    clipboard: Clipboard,
    engine: RefCell<Engine>,
    /// The last clipboard change we have fully dealt with.
    seen: Cell<isize>,
    /// Looks spent waiting on a change that isn't readable yet.
    waited: Cell<u8>,
    /// Looks left to notice a secret tag that arrives after the content.
    recheck: Cell<u8>,
    last_second: Cell<u64>,
    popup: OnceCell<Popup>,
    visible: RefCell<Vec<u64>>,
    selected: Cell<usize>,
    thumbs: RefCell<HashMap<u64, Retained<NSImage>>>,
    status_item: OnceCell<Retained<NSStatusItem>>,
    hotkeys: OnceCell<GlobalHotKeyManager>,
    hotkey: Cell<Option<(usize, HotKey)>>,
    offered_settings: Cell<bool>,
}

thread_local! {
    static CONTROLLER: OnceCell<Retained<Controller>> = const { OnceCell::new() };
}

fn controller() -> Option<Retained<Controller>> {
    CONTROLLER.with(|c| c.get().cloned())
}

/// Offers a key press to the popup. Returns whether it was used.
pub fn handle_key(event: &NSEvent) -> bool {
    controller().is_some_and(|c| c.key_down(event))
}

/// Time that keeps counting while the Mac sleeps, unlike `Instant`, so that a
/// password doesn't outlive a closed lid.
fn now() -> Duration {
    let mut t = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and Controller does
    // not implement Drop.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[name = "CopyPasteController"]
    #[ivars = State]
    pub struct Controller;

    unsafe impl NSObjectProtocol for Controller {}

    unsafe impl NSApplicationDelegate for Controller {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn did_finish_launching(&self, _: &NSNotification) {
            self.start();
        }

        #[unsafe(method(applicationWillTerminate:))]
        fn will_terminate(&self, _: &NSNotification) {
            // Nobody will be around to do this later.
            let state = self.ivars();
            if state.engine.borrow().holds_secret(state.clipboard.change()) {
                state.clipboard.wipe();
            }
        }
    }

    unsafe impl NSWindowDelegate for Controller {
        #[unsafe(method(windowDidResignKey:))]
        fn did_resign_key(&self, _: &NSNotification) {
            self.hide();
        }
    }

    unsafe impl NSControlTextEditingDelegate for Controller {
        #[unsafe(method(controlTextDidChange:))]
        fn text_did_change(&self, _: &NSNotification) {
            self.ivars().selected.set(0);
            self.refresh();
        }
    }

    unsafe impl NSTextFieldDelegate for Controller {}
    unsafe impl NSSearchFieldDelegate for Controller {}

    unsafe impl NSTableViewDataSource for Controller {
        #[unsafe(method(numberOfRowsInTableView:))]
        fn number_of_rows(&self, _: &NSTableView) -> isize {
            self.ivars().visible.borrow().len() as isize
        }
    }

    unsafe impl NSTableViewDelegate for Controller {
        #[unsafe(method(tableView:heightOfRow:))]
        fn height_of_row(&self, _: &NSTableView, row: isize) -> f64 {
            let has_thumb = self
                .id_at(row)
                .is_some_and(|id| self.ivars().thumbs.borrow().contains_key(&id));
            if has_thumb { IMAGE_ROW } else { TEXT_ROW }
        }

        #[unsafe(method_id(tableView:viewForTableColumn:row:))]
        fn view_for_row(
            &self,
            _: &NSTableView,
            _: Option<&NSTableColumn>,
            row: isize,
        ) -> Option<Retained<NSView>> {
            self.row(row)
        }
    }

    unsafe impl NSMenuDelegate for Controller {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            self.fill_menu(menu);
        }
    }

    impl Controller {
        #[unsafe(method(poll:))]
        fn on_poll(&self, _: &NSTimer) {
            self.poll();
        }

        #[unsafe(method(pressPaste:))]
        fn on_press_paste(&self, _: &NSTimer) {
            clipboard::press_paste();
            // Afterwards, since System Settings takes the focus. Once is enough
            // for someone who prefers to press ⌘V themselves.
            let offered = &self.ivars().offered_settings;
            if !clipboard::can_paste() && !offered.replace(true) {
                clipboard::ask_to_paste();
                clipboard::open_paste_settings();
            }
        }

        #[unsafe(method(rowClicked:))]
        fn on_row_clicked(&self, table: &NSTableView) {
            self.paste_row(table.clickedRow());
        }

        #[unsafe(method(toggleHistory:))]
        fn on_toggle_history(&self, _: Option<&AnyObject>) {
            self.toggle();
        }

        #[unsafe(method(clearHistory:))]
        fn on_clear_history(&self, _: Option<&AnyObject>) {
            self.ivars().engine.borrow_mut().history.clear();
            self.refresh();
        }

        #[unsafe(method(allowPasting:))]
        fn on_allow_pasting(&self, _: Option<&AnyObject>) {
            clipboard::ask_to_paste();
            clipboard::open_paste_settings();
        }

        #[unsafe(method(pickShortcut:))]
        fn on_pick_shortcut(&self, item: &NSMenuItem) {
            self.use_shortcut(item.tag() as usize);
        }

        #[unsafe(method(toggleLogin:))]
        fn on_toggle_login(&self, _: Option<&AnyObject>) {
            let service = unsafe { SMAppService::mainAppService() };
            let result = if starts_at_login() {
                unsafe { service.unregisterAndReturnError() }
            } else {
                unsafe { service.registerAndReturnError() }
            };
            if result.is_err() {
                unsafe { SMAppService::openSystemSettingsLoginItems() };
            }
        }
    }
);

fn starts_at_login() -> bool {
    unsafe { SMAppService::mainAppService().status() == SMAppServiceStatus::Enabled }
}

impl Controller {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let clipboard = Clipboard::new();
        let seen = Cell::new(clipboard.change());
        let this = Self::alloc(mtm).set_ivars(State {
            clipboard,
            engine: RefCell::default(),
            seen,
            waited: Cell::new(0),
            recheck: Cell::new(0),
            last_second: Cell::new(0),
            popup: OnceCell::new(),
            visible: RefCell::default(),
            selected: Cell::new(0),
            thumbs: RefCell::default(),
            status_item: OnceCell::new(),
            hotkeys: OnceCell::new(),
            hotkey: Cell::new(None),
            offered_settings: Cell::new(false),
        });
        unsafe { msg_send![super(this), init] }
    }

    fn start(&self) {
        let state = self.ivars();
        let mtm = self.mtm();
        let _ = state.popup.set(Popup::new(self, mtm));

        let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
        if let Some(button) = item.button(mtm) {
            match NSImage::imageWithSystemSymbolName_accessibilityDescription(
                ns_string!("doc.on.clipboard"),
                Some(ns_string!("Clipboard history")),
            ) {
                Some(icon) => button.setImage(Some(&icon)),
                None => button.setTitle(ns_string!("📋")),
            }
        }
        let menu = NSMenu::new(mtm);
        menu.setDelegate(Some(ProtocolObject::from_ref(self)));
        item.setMenu(Some(&menu));
        let _ = state.status_item.set(item);

        if let Ok(manager) = GlobalHotKeyManager::new() {
            let _ = state.hotkeys.set(manager);
            GlobalHotKeyEvent::set_event_handler(Some(|event: GlobalHotKeyEvent| {
                if event.state() == HotKeyState::Pressed
                    && let Some(controller) = controller()
                {
                    controller.toggle();
                }
            }));
            let saved = NSUserDefaults::standardUserDefaults()
                .stringForKey(&NSString::from_str(SHORTCUT_SETTING))
                .map(|s| s.to_string());
            let index = SHORTCUTS
                .iter()
                .position(|(_, keys)| Some(*keys) == saved.as_deref());
            self.use_shortcut(index.unwrap_or(0));
        }

        // Without this, macOS slows down timers of apps that look idle, and
        // passwords would overstay. It doesn't keep the Mac awake.
        let activity = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
            NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
            ns_string!("Watching the clipboard"),
        );
        std::mem::forget(activity);

        let timer = self.timer(POLL_SECONDS, sel!(poll:), true);
        timer.setTolerance(POLL_SECONDS / 5.0);

        if !clipboard::can_paste() {
            clipboard::ask_to_paste();
        }
    }

    /// Runs in every mode, so an open menu doesn't hold it up.
    fn timer(&self, seconds: f64, action: Sel, repeats: bool) -> Retained<NSTimer> {
        unsafe {
            let timer = NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
                seconds, self, action, None, repeats,
            );
            NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
            timer
        }
    }

    // MARK: Clipboard

    fn poll(&self) {
        let state = self.ivars();
        let now = now();
        let mut changed = self.look(now);

        let change = state.clipboard.change();
        if state.engine.borrow().must_wipe(change, now) {
            state.clipboard.wipe();
            state.seen.set(state.clipboard.change());
            state.engine.borrow_mut().wiped();
        }
        changed |= state.engine.borrow_mut().expire(now);

        // Keep the countdown next to passwords moving.
        let second = now.as_secs();
        let has_secret = || {
            let engine = state.engine.borrow();
            engine.history.entries().iter().any(|e| e.is_secret())
        };
        if changed || (state.last_second.replace(second) != second && has_secret()) {
            self.refresh();
        }
    }

    /// Picks up a clipboard change, if there is one.
    fn look(&self, now: Duration) -> bool {
        let state = self.ivars();
        let change = state.clipboard.change();
        if change == state.seen.get() {
            let left = state.recheck.get();
            if left > 0 {
                state.recheck.set(left - 1);
                if state.clipboard.is_tagged_secret() {
                    state.recheck.set(0);
                    state.engine.borrow_mut().tag_current_as_secret(change, now);
                    self.update_thumbs();
                    return true;
                }
            }
            return false;
        }

        // Apps empty the clipboard and then fill it without the counter moving
        // again, so "empty" may just mean we looked in between.
        let reading = state.clipboard.read();
        let snapshot = match reading {
            Reading::Ready(snapshot) => snapshot,
            _ if state.waited.get() < SETTLE_POLLS => {
                state.waited.set(state.waited.get() + 1);
                return false;
            }
            Reading::Empty => Snapshot::Cleared,
            Reading::Unreadable => Snapshot::Ignored,
        };
        state.waited.set(0);
        state.seen.set(change);
        state.recheck.set(SETTLE_POLLS);
        state.engine.borrow_mut().observe(change, snapshot, now);
        self.update_thumbs();
        true
    }

    fn update_thumbs(&self) {
        let state = self.ivars();
        let engine = state.engine.borrow();
        let mut thumbs = state.thumbs.borrow_mut();
        thumbs.retain(|id, _| engine.history.get(*id).is_some_and(|e| !e.is_secret()));
        for entry in engine.history.entries() {
            if let Content::Png { data, .. } = &entry.content
                && !entry.is_secret()
                && !thumbs.contains_key(&entry.id)
                && let Some(thumb) = clipboard::thumbnail(data, THUMB.0, THUMB.1)
            {
                thumbs.insert(entry.id, thumb);
            }
        }
    }

    // MARK: Popup

    fn row(&self, row: isize) -> Option<Retained<NSView>> {
        let state = self.ivars();
        let id = self.id_at(row)?;
        let label = state.engine.borrow().history.get(id)?.label(now());
        let thumb = state.thumbs.borrow().get(&id).cloned();
        Some(row_view(row as usize, &label, thumb.as_deref(), self.mtm()))
    }

    fn is_open(&self) -> bool {
        let popup = self.ivars().popup.get();
        popup.is_some_and(|p| p.panel.isVisible())
    }

    fn toggle(&self) {
        if self.is_open() {
            return self.hide();
        }
        let state = self.ivars();
        let Some(popup) = state.popup.get() else {
            return;
        };
        // Include something copied a moment ago.
        self.poll();
        popup.search.setStringValue(ns_string!(""));
        state.selected.set(0);
        popup.show(self.mtm());
        self.refresh();
    }

    fn hide(&self) {
        if self.is_open()
            && let Some(popup) = self.ivars().popup.get()
        {
            popup.panel.orderOut(None);
        }
    }

    /// Brings the list on screen up to date, keeping the same entry selected.
    fn refresh(&self) {
        let state = self.ivars();
        let Some(popup) = state.popup.get().filter(|_| self.is_open()) else {
            return;
        };
        let query = popup.search.stringValue().to_string();
        let ids = state.engine.borrow().history.search(&query);
        let row = state.selected.get();
        // The top row stays the top row; it's what Return is expected to paste.
        let selected = if row == 0 {
            None
        } else {
            self.id_at(row as isize)
        };
        let row = selected
            .and_then(|id| ids.iter().position(|i| *i == id))
            .unwrap_or(row);
        state.visible.replace(ids);
        popup.table.reloadData();
        self.select(row);
    }

    fn select(&self, row: usize) {
        let state = self.ivars();
        let count = state.visible.borrow().len();
        let row = row.min(count.saturating_sub(1));
        state.selected.set(row);
        if let Some(popup) = state.popup.get()
            && count > 0
        {
            popup
                .table
                .selectRowIndexes_byExtendingSelection(&NSIndexSet::indexSetWithIndex(row), false);
            popup.table.scrollRowToVisible(row as isize);
        }
    }

    fn id_at(&self, row: isize) -> Option<u64> {
        let row = usize::try_from(row).ok()?;
        self.ivars().visible.borrow().get(row).copied()
    }

    fn key_down(&self, event: &NSEvent) -> bool {
        let state = self.ivars();
        let Some(popup) = state.popup.get() else {
            return false;
        };
        // Leave keys alone while an accent or character is being composed.
        let composing = popup
            .search
            .currentEditor()
            .and_then(|e| e.downcast::<NSTextView>().ok())
            .is_some_and(|e| e.hasMarkedText());
        if composing {
            return false;
        }
        let command = event
            .modifierFlags()
            .contains(NSEventModifierFlags::Command);
        let row = state.selected.get();
        match event.keyCode() {
            53 => self.hide(),                         // Escape
            36 | 76 => self.paste_row(row as isize),   // Return, Enter
            125 => self.select(row + 1),               // Down
            126 => self.select(row.saturating_sub(1)), // Up
            51 if command => {
                // Backspace
                if let Some(id) = self.id_at(row as isize) {
                    state.engine.borrow_mut().history.remove(id);
                    self.refresh();
                }
            }
            code => {
                // ⌘ with the number row works on every layout and while
                // searching. A plain digit works until a search is begun.
                const NUMBER_ROW: [u16; 9] = [18, 19, 20, 21, 23, 22, 26, 28, 25];
                let index = if command {
                    NUMBER_ROW.iter().position(|c| *c == code)
                } else if popup.search.stringValue().length() == 0 {
                    event
                        .characters()
                        .and_then(|c| c.to_string().parse::<usize>().ok())
                        .and_then(|digit| digit.checked_sub(1))
                } else {
                    None
                };
                let Some(id_row) = index.filter(|i| self.id_at(*i as isize).is_some()) else {
                    return false;
                };
                self.paste_row(id_row as isize);
            }
        }
        true
    }

    fn paste_row(&self, row: isize) {
        let state = self.ivars();
        let Some(id) = self.id_at(row) else {
            return;
        };
        let written = {
            let engine = state.engine.borrow();
            let entry = engine.history.get(id);
            entry.is_some_and(|entry| state.clipboard.write(entry))
        };
        let change = state.clipboard.change();
        state.seen.set(change);
        state.waited.set(0);
        state.recheck.set(0);
        if written {
            state.engine.borrow_mut().restored(id, change);
        }
        self.hide();
        if !written {
            return;
        }
        // Try even when it looks forbidden, as the check can be wrong. If it
        // fails, the entry is on the clipboard and ⌘V by hand works.
        self.timer(PASTE_DELAY_SECONDS, sel!(pressPaste:), false);
    }

    // MARK: Menu

    fn use_shortcut(&self, index: usize) {
        let state = self.ivars();
        let (Some(manager), Some((_, keys))) = (state.hotkeys.get(), SHORTCUTS.get(index)) else {
            return;
        };
        let Ok(hotkey) = keys.parse::<HotKey>() else {
            return;
        };
        let previous = state.hotkey.take();
        if let Some((_, old)) = previous {
            let _ = manager.unregister(old);
        }
        if manager.register(hotkey).is_ok() {
            state.hotkey.set(Some((index, hotkey)));
            unsafe {
                NSUserDefaults::standardUserDefaults().setObject_forKey(
                    Some(&NSString::from_str(keys)),
                    &NSString::from_str(SHORTCUT_SETTING),
                );
            }
        } else if let Some((old_index, old)) = previous
            && manager.register(old).is_ok()
        {
            // Taken by another app, so keep what worked.
            state.hotkey.set(Some((old_index, old)));
        }
    }

    fn fill_menu(&self, menu: &NSMenu) {
        let mtm = self.mtm();
        let current = self.ivars().hotkey.get().map(|(index, _)| index);
        menu.removeAllItems();
        let show = match current {
            Some(index) => format!("Show History  ({})", SHORTCUTS[index].0),
            None => "Show History".into(),
        };
        menu.addItem(&self.item(&show, sel!(toggleHistory:)));
        menu.addItem(&self.item("Clear History", sel!(clearHistory:)));
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        if !clipboard::can_paste() {
            menu.addItem(&self.item("Allow Pasting…", sel!(allowPasting:)));
        }

        let shortcuts = NSMenu::new(mtm);
        for (index, (name, _)) in SHORTCUTS.iter().enumerate() {
            let item = self.item(name, sel!(pickShortcut:));
            item.setTag(index as isize);
            check(&item, current == Some(index));
            shortcuts.addItem(&item);
        }
        let shortcut = NSMenuItem::new(mtm);
        shortcut.setTitle(ns_string!("Shortcut"));
        shortcut.setSubmenu(Some(&shortcuts));
        menu.addItem(&shortcut);

        let login = self.item("Start at Login", sel!(toggleLogin:));
        check(&login, starts_at_login());
        menu.addItem(&login);
        menu.addItem(&NSMenuItem::separatorItem(mtm));

        let quit = NSMenuItem::new(mtm);
        quit.setTitle(ns_string!("Quit CopyPaste"));
        unsafe {
            quit.setTarget(Some(&NSApplication::sharedApplication(mtm)));
            quit.setAction(Some(sel!(terminate:)));
        }
        menu.addItem(&quit);
    }

    fn item(&self, title: &str, action: Sel) -> Retained<NSMenuItem> {
        let item = NSMenuItem::new(self.mtm());
        item.setTitle(&NSString::from_str(title));
        unsafe {
            item.setTarget(Some(self));
            item.setAction(Some(action));
        }
        item
    }
}

fn check(item: &NSMenuItem, on: bool) {
    item.setState(if on {
        NSControlStateValueOn
    } else {
        NSControlStateValueOff
    });
}

pub fn run() {
    let mtm = MainThreadMarker::new().expect("main() runs on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let controller = Controller::new(mtm);
    CONTROLLER.with(|c| {
        let _ = c.set(controller.clone());
    });
    app.setDelegate(Some(ProtocolObject::from_ref(&*controller)));
    app.run();
}
