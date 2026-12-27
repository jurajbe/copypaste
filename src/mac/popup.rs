//! The history window: a search field above a list. Layout only.

use super::app::{self, Controller};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSEvent, NSEventType, NSFont, NSImage, NSImageScaling,
    NSImageView, NSLineBreakMode, NSPanel, NSPopUpMenuWindowLevel, NSScreen, NSScrollView,
    NSSearchField, NSTableColumn, NSTableView, NSTableViewStyle, NSTextAlignment, NSTextField,
    NSView, NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView,
    NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString, ns_string};

const WIDTH: f64 = 400.0;
const HEIGHT: f64 = 440.0;
const MARGIN: f64 = 10.0;
const LIST_WIDTH: f64 = WIDTH - 2.0 * MARGIN;
pub const TEXT_ROW: f64 = 32.0;
pub const IMAGE_ROW: f64 = 68.0;
pub const THUMB: (f64, f64) = (120.0, 56.0);

define_class!(
    // SAFETY: NSPanel allows subclassing, and Panel does not implement Drop.
    #[unsafe(super = NSPanel)]
    #[thread_kind = MainThreadOnly]
    #[name = "CopyPastePanel"]
    pub struct Panel;

    impl Panel {
        // Windows without a title bar refuse keyboard focus by default.
        #[unsafe(method(canBecomeKeyWindow))]
        fn can_become_key_window(&self) -> bool {
            true
        }

        #[unsafe(method(sendEvent:))]
        fn send_event(&self, event: &NSEvent) {
            if event.r#type() == NSEventType::KeyDown && app::handle_key(event) {
                return;
            }
            let _: () = unsafe { msg_send![super(self), sendEvent: event] };
        }
    }
);

pub struct Popup {
    pub panel: Retained<Panel>,
    pub search: Retained<NSSearchField>,
    pub table: Retained<NSTableView>,
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

impl Popup {
    pub fn new(controller: &Controller, mtm: MainThreadMarker) -> Self {
        // NonactivatingPanel is what keeps the user's app active underneath,
        // so that ⌘V lands there.
        let panel: Retained<Panel> = unsafe {
            msg_send![
                Panel::alloc(mtm),
                initWithContentRect: rect(0.0, 0.0, WIDTH, HEIGHT),
                styleMask: NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
                backing: NSBackingStoreType::Buffered,
                defer: false,
            ]
        };
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setLevel(NSPopUpMenuWindowLevel);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::MoveToActiveSpace
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        panel.setHidesOnDeactivate(false);
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(true);
        panel.setDelegate(Some(ProtocolObject::from_ref(controller)));

        let background = NSVisualEffectView::initWithFrame(
            NSVisualEffectView::alloc(mtm),
            rect(0.0, 0.0, WIDTH, HEIGHT),
        );
        background.setMaterial(NSVisualEffectMaterial::Menu);
        background.setState(NSVisualEffectState::Active);
        background.setWantsLayer(true);
        if let Some(layer) = background.layer() {
            layer.setCornerRadius(12.0);
            layer.setMasksToBounds(true);
        }
        panel.setContentView(Some(&background));

        let search = NSSearchField::initWithFrame(
            NSSearchField::alloc(mtm),
            rect(MARGIN, HEIGHT - MARGIN - 26.0, LIST_WIDTH, 26.0),
        );
        search.setPlaceholderString(Some(ns_string!("Type to search")));
        unsafe { search.setDelegate(Some(ProtocolObject::from_ref(controller))) };
        background.addSubview(&search);

        let table =
            NSTableView::initWithFrame(NSTableView::alloc(mtm), rect(0.0, 0.0, LIST_WIDTH, 100.0));
        let column = NSTableColumn::initWithIdentifier(NSTableColumn::alloc(mtm), ns_string!("c"));
        column.setWidth(LIST_WIDTH);
        table.addTableColumn(&column);
        table.setHeaderView(None);
        table.setStyle(NSTableViewStyle::Plain);
        table.setIntercellSpacing(NSSize::new(0.0, 0.0));
        table.setBackgroundColor(&NSColor::clearColor());
        // Typing always goes to the search field.
        table.setRefusesFirstResponder(true);
        unsafe {
            table.setDataSource(Some(ProtocolObject::from_ref(controller)));
            table.setDelegate(Some(ProtocolObject::from_ref(controller)));
            table.setTarget(Some(controller));
            table.setAction(Some(sel!(rowClicked:)));
        }

        let footer = 24.0;
        let list_height = HEIGHT - 3.0 * MARGIN - 26.0 - footer;
        let scroll = NSScrollView::initWithFrame(
            NSScrollView::alloc(mtm),
            rect(MARGIN, MARGIN + footer, LIST_WIDTH, list_height),
        );
        scroll.setDrawsBackground(false);
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(true);
        scroll.setDocumentView(Some(&table));
        background.addSubview(&scroll);

        let hint = label("↩ or 1–9 paste     ⌘⌫ delete     esc close", 11.0, mtm);
        hint.setTextColor(Some(&NSColor::secondaryLabelColor()));
        hint.setAlignment(NSTextAlignment::Center);
        hint.setFrame(rect(MARGIN, MARGIN, LIST_WIDTH, 16.0));
        background.addSubview(&hint);

        Self {
            panel,
            search,
            table,
        }
    }

    /// Opens below and to the right of the mouse, kept inside its screen.
    pub fn show(&self, mtm: MainThreadMarker) {
        let mouse = NSEvent::mouseLocation();
        let screens = NSScreen::screens(mtm);
        let inside = |r: NSRect| {
            (r.origin.x..=r.origin.x + r.size.width).contains(&mouse.x)
                && (r.origin.y..=r.origin.y + r.size.height).contains(&mouse.y)
        };
        let area = screens
            .iter()
            .find(|s| inside(s.frame()))
            .or_else(|| screens.firstObject())
            .map_or(rect(0.0, 0.0, 1280.0, 800.0), |s| s.visibleFrame());
        let fit = |wanted: f64, start: f64, available: f64, size: f64| {
            wanted.min(start + available - size).max(start)
        };
        self.panel.setFrameOrigin(NSPoint::new(
            fit(mouse.x, area.origin.x, area.size.width, WIDTH),
            fit(mouse.y - HEIGHT, area.origin.y, area.size.height, HEIGHT),
        ));
        self.panel.makeKeyAndOrderFront(None);
        self.panel.makeFirstResponder(Some(&self.search));
    }
}

fn label(text: &str, size: f64, mtm: MainThreadMarker) -> Retained<NSTextField> {
    let label = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    label.setFont(Some(&NSFont::systemFontOfSize(size)));
    label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    label
}

pub fn row_view(
    row: usize,
    text: &str,
    thumb: Option<&NSImage>,
    mtm: MainThreadMarker,
) -> Retained<NSView> {
    let height = if thumb.is_some() { IMAGE_ROW } else { TEXT_ROW };
    let view = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, LIST_WIDTH, height));
    let text_y = (height - 18.0) / 2.0;

    if row < 9 {
        let number = label(&(row + 1).to_string(), 11.0, mtm);
        number.setTextColor(Some(&NSColor::secondaryLabelColor()));
        number.setAlignment(NSTextAlignment::Center);
        number.setFrame(rect(4.0, text_y + 1.0, 18.0, 16.0));
        view.addSubview(&number);
    }

    let mut x = 28.0;
    if let Some(thumb) = thumb {
        let image = NSImageView::imageViewWithImage(thumb, mtm);
        image.setImageScaling(NSImageScaling::ScaleProportionallyDown);
        image.setFrame(rect(x, (height - THUMB.1) / 2.0, THUMB.0, THUMB.1));
        view.addSubview(&image);
        x += THUMB.0 + 10.0;
    }
    let text = label(text, 13.0, mtm);
    text.setFrame(rect(x, text_y, LIST_WIDTH - x - 12.0, 18.0));
    view.addSubview(&text);
    view
}
