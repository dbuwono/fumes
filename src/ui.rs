use std::{
    cell::{Cell, OnceCell, RefCell},
    fmt::Write,
};

use block2::RcBlock;
use fumes::{
    creds::Provider,
    state::{Meter, State, WindowName},
};
use objc2::{
    AnyThread, ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class,
    msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject, Sel},
    sel,
};
use objc2_app_kit::{
    NSAccessibility, NSAppearance, NSApplication, NSBorderType, NSBox, NSBoxType, NSButton,
    NSButtonCell, NSColor, NSCompositingOperation, NSEvent, NSFont, NSFontAttributeName,
    NSFontWeightSemibold, NSForegroundColorAttributeName, NSGraphicsContext, NSImage,
    NSImageCacheMode, NSImageScaling, NSImageView, NSLineBreakMode, NSPopover, NSPopoverBehavior,
    NSRectFillUsingOperation, NSScreen, NSScrollView, NSStatusBar, NSStatusBarButton, NSStatusItem,
    NSStringDrawing, NSTextAlignment, NSTextField, NSTitlePosition, NSTrackingArea,
    NSTrackingAreaOptions, NSView, NSViewController,
};
use objc2_core_graphics::CGContext;
use objc2_foundation::{
    NSData, NSDictionary, NSObject, NSPoint, NSRect, NSRectEdge, NSSize, NSString, ns_string,
};
use time::OffsetDateTime;

use crate::{
    login_item,
    notification_center::NotificationCenter,
    presentation::{
        BarColor, CRITICAL_PCT, Projection, bar_color, countdown, expected_percent, pace_delta,
        pace_text, projection, status_numbers, tab_order, update_text,
    },
    run_loop,
};

const WIDTH: f64 = 340.0;
const INSET: f64 = 16.0;
const CONTENT: f64 = WIDTH - 2.0 * INSET;
const TAB_HEIGHT: f64 = 42.0;
const TAB_GAP: f64 = 4.0;
const ROW_HEIGHT: f64 = 48.0;
const ROW_TOP: f64 = 103.0;
const FOOTER_HEIGHT: f64 = 40.0;
const STATUS_GROUP_WIDTH: f64 = 43.0;
const HISTORY_HEIGHT: f64 = 58.0;
const HISTORY_BAR: f64 = 20.0;
const HISTORY_TOP: f64 = 19.0;
/// A seventh of the week: a day above this is ahead of an even pace.
const EVEN_DAY: f64 = 100.0 / 7.0;

define_class!(
    // SAFETY: These actions and the AppKit controls that target them stay on the main thread.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    struct Controls;

    impl Controls {
        #[unsafe(method(togglePopover:))]
        fn toggle_popover(&self, _sender: &NSStatusBarButton) {
            run_loop::on_main(crate::toggle_popover);
        }

        #[unsafe(method(selectTab:))]
        fn select_tab(&self, sender: &NSButton) {
            if let Ok(index) = usize::try_from(sender.tag()) {
                run_loop::on_main(move || crate::select_tab(index));
            }
        }

        #[unsafe(method(refresh:))]
        fn refresh(&self, _sender: &NSButton) {
            run_loop::on_main(crate::refresh);
        }

        #[unsafe(method(toggleLogin:))]
        fn toggle_login(&self, _sender: &NSButton) {
            run_loop::on_main(crate::toggle_login);
        }

        #[unsafe(method(quit:))]
        fn quit(&self, _sender: &NSButton) {
            NSApplication::sharedApplication(self.mtm()).terminate(None);
        }
    }
);

define_class!(
    // SAFETY: NSView allows subclasses to opt into top-down coordinates.
    #[unsafe(super = NSView)]
    struct Canvas;

    impl Canvas {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);

define_class!(
    // SAFETY: AppKit allows a decorative view to decline mouse hit testing.
    #[unsafe(super = Canvas)]
    struct Decoration;

    impl Decoration {
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> *mut NSView {
            std::ptr::null_mut()
        }
    }
);

#[derive(Clone, Copy)]
enum ButtonStyle {
    Tab,
    Footer,
}

struct ButtonState {
    style: ButtonStyle,
    background: OnceCell<Retained<NSBox>>,
    selected: Cell<bool>,
    hovered: Cell<bool>,
    pressed: Cell<bool>,
}

define_class!(
    // SAFETY: The button and its tracking area only receive AppKit events on the main thread.
    #[unsafe(super = NSButton)]
    #[ivars = ButtonState]
    struct HoverButton;

    impl HoverButton {
        #[unsafe(method(cellClass))]
        fn cell_class() -> &'static AnyClass {
            HoverButtonCell::class()
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            self.ivars().hovered.set(true);
            self.update_background();
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.ivars().hovered.set(false);
            self.update_background();
        }
    }
);

define_class!(
    // SAFETY: NSButtonCell allows subclasses to draw their own highlight during native tracking.
    #[unsafe(super = NSButtonCell)]
    struct HoverButtonCell;

    impl HoverButtonCell {
        #[unsafe(method(highlight:withFrame:inView:))]
        fn highlight(&self, pressed: bool, frame: NSRect, view: &NSView) {
            // SAFETY: Forward the original arguments to the inherited implementation.
            unsafe { let _: () = msg_send![super(self), highlight: pressed, withFrame: frame, inView: view]; }
            if let Some(button) = view.downcast_ref::<HoverButton>() {
                button.ivars().pressed.set(pressed);
                button.update_background();
                button.displayIfNeeded();
            }
        }
    }
);

impl HoverButton {
    fn new(
        view: &NSView,
        frame: NSRect,
        style: ButtonStyle,
    ) -> (Retained<Self>, Retained<Decoration>) {
        let mtm = view.mtm();
        let allocated = Self::alloc(mtm).set_ivars(ButtonState {
            style,
            background: OnceCell::new(),
            selected: Cell::new(false),
            hovered: Cell::new(false),
            pressed: Cell::new(false),
        });
        // SAFETY: Both subclasses inherit the frame initializer.
        let button: Retained<Self> = unsafe { msg_send![super(allocated), initWithFrame: frame] };
        button.setTitle(ns_string!(""));
        button.setBordered(false);
        let bounds = button.bounds();
        let decoration: Retained<Decoration> =
            unsafe { msg_send![Decoration::alloc(mtm), initWithFrame: bounds] };
        button.addSubview(&decoration);
        let radius = match style {
            ButtonStyle::Tab => 8.0,
            ButtonStyle::Footer => 6.0,
        };
        let background = rounded(&decoration, bounds, radius, &NSColor::clearColor(), mtm);
        background.setHidden(true);
        let _ = button.ivars().background.set(background);
        let options = NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::ActiveAlways
            | NSTrackingAreaOptions::InVisibleRect
            | NSTrackingAreaOptions::EnabledDuringMouseDrag;
        // SAFETY: The button owns the area and implements both requested event selectors.
        let tracking = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::ZERO,
                options,
                Some(&button),
                None,
            )
        };
        button.addTrackingArea(&tracking);
        view.addSubview(&button);
        (button, decoration)
    }

    fn update_background(&self) {
        let state = self.ivars();
        let Some(background) = state.background.get() else {
            return;
        };
        let pressed = state.pressed.get();
        let color = if state.selected.get() {
            Some(NSColor::controlAccentColor())
        } else if self.isEnabled() && (state.hovered.get() || pressed) {
            Some(match state.style {
                ButtonStyle::Tab if pressed => NSColor::tertiaryLabelColor(),
                ButtonStyle::Tab => NSColor::quaternaryLabelColor(),
                ButtonStyle::Footer => NSColor::selectedContentBackgroundColor()
                    .colorWithAlphaComponent(if pressed { 0.28 } else { 0.14 }),
            })
        } else {
            None
        };
        if let Some(color) = color.as_deref() {
            background.setFillColor(color);
        }
        background.setHidden(color.is_none());
    }
}

pub struct StatusBar {
    item: Retained<NSStatusItem>,
    fallback: Option<Retained<NSImage>>,
    logos: Logos,
    rendered: RefCell<Option<Vec<StatusReadings>>>,
    controls: Retained<Controls>,
}

impl StatusBar {
    pub fn new(mtm: MainThreadMarker) -> Self {
        let item = NSStatusBar::systemStatusBar().statusItemWithLength(26.0);
        let button = item.button(mtm).expect("status button");
        // SAFETY: NSObject implements init and each control action takes one sender.
        let controls: Retained<Controls> = unsafe { msg_send![Controls::alloc(mtm), init] };
        connect(&button, &controls, sel!(togglePopover:));
        let fallback = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            ns_string!("gauge.medium"),
            Some(ns_string!("fumes")),
        );
        if let Some(image) = &fallback {
            image.setTemplate(true);
        }
        Self {
            item,
            fallback,
            logos: Logos::new(),
            rendered: RefCell::new(None),
            controls,
        }
    }

    pub fn render(&self, state: &State, enabled: &[Provider], mtm: MainThreadMarker) {
        let now = OffsetDateTime::now_utc().unix_timestamp();
        let readings: Vec<_> = status_numbers(&state.meters, enabled, now)
            .into_iter()
            .map(|numbers| StatusReadings {
                provider: numbers.provider,
                session: StatusReading::new(numbers.session, false),
                weekly: StatusReading::new(numbers.weekly, numbers.weekly_off_pace),
            })
            .collect();
        if self.rendered.borrow().as_ref() == Some(&readings) {
            return;
        }
        let button = self.item.button(mtm).expect("status button");
        let mut description = String::from("fumes");
        for group in &readings {
            let _ = write!(
                description,
                ", {} session {}, weekly {}",
                group.provider.name(),
                group.session.text,
                group.weekly.text,
            );
        }
        button.setAccessibilityLabel(Some(&NSString::from_str(&description)));
        if readings.is_empty() {
            self.item.setLength(26.0);
            button.setImage(self.fallback.as_deref());
        } else {
            let width = 8.0 + readings.len() as f64 * STATUS_GROUP_WIDTH;
            let size = NSSize::new(width, button.bounds().size.height);
            let image = status_image(size, &readings, &self.logos);
            self.item.setLength(width);
            button.setImage(Some(&image));
        }
        self.rendered.replace(Some(readings));
    }

    pub fn make_popover(&self, state: &State, mtm: MainThreadMarker) -> Popover {
        Popover::new(state, &self.logos, &self.controls, mtm)
    }

    pub fn show(&self, popover: &Popover, mtm: MainThreadMarker) {
        let button = self.item.button(mtm).expect("status button");
        if button.window().is_none_or(|window| !window.isVisible()) {
            return;
        }
        popover.panel.showRelativeToRect_ofView_preferredEdge(
            NSRect::ZERO,
            &button,
            NSRectEdge::MinY,
        );
    }
}

#[derive(PartialEq, Eq)]
struct StatusReadings {
    provider: Provider,
    session: StatusReading,
    weekly: StatusReading,
}

#[derive(PartialEq, Eq)]
struct StatusReading {
    text: String,
    tone: Tone,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Normal,
    OffPace,
    Critical,
}

impl StatusReading {
    fn new(percent: Option<f64>, off_pace: bool) -> Self {
        Self {
            text: percent.map_or_else(|| "–".into(), |percent| format!("{percent:.0}%")),
            tone: if percent.is_some_and(|percent| percent >= CRITICAL_PCT) {
                Tone::Critical
            } else if off_pace {
                Tone::OffPace
            } else {
                Tone::Normal
            },
        }
    }
}

fn status_image(size: NSSize, readings: &[StatusReadings], logos: &Logos) -> Retained<NSImage> {
    let template = readings
        .iter()
        .all(|group| group.session.tone == Tone::Normal && group.weekly.tone == Tone::Normal);
    let groups: Vec<_> = readings
        .iter()
        .map(|group| {
            let number =
                |reading: &StatusReading| (NSString::from_str(&reading.text), reading.tone);
            (
                logos.get(group.provider).retain(),
                number(&group.session),
                number(&group.weekly),
            )
        })
        .collect();
    let draw = RcBlock::new(move |bounds: NSRect| {
        let ordinary = if template {
            NSColor::blackColor()
        } else {
            NSColor::labelColor()
        };
        let font = digits(8.5);
        let attributes = |color: &NSColor| {
            // SAFETY: These AppKit keys accept an NSFont and NSColor respectively.
            unsafe {
                NSDictionary::<_, AnyObject>::from_slices(
                    &[NSFontAttributeName, NSForegroundColorAttributeName],
                    &[&font, color],
                )
            }
        };
        let normal = attributes(&ordinary);
        let critical = attributes(&NSColor::systemRedColor());
        let off_pace = attributes(&NSColor::systemOrangeColor());
        let y = bounds.origin.y + ((bounds.size.height - 20.0) / 2.0).floor();
        for (index, (logo, session, weekly)) in groups.iter().enumerate() {
            let x = bounds.origin.x + 5.0 + index as f64 * STATUS_GROUP_WIDTH;
            let logo_rect = rect(x, y + 3.0, 14.0, 14.0);
            draw_status_logo(logo, logo_rect, (!template).then_some(&*ordinary));
            for ((text, tone), offset) in [(session, 0.0), (weekly, 9.0)] {
                let attrs = match tone {
                    Tone::Normal => &normal,
                    Tone::OffPace => &off_pace,
                    Tone::Critical => &critical,
                };
                // SAFETY: The attributes contain the font and foreground color for this text.
                unsafe {
                    text.drawInRect_withAttributes(
                        rect(x + 17.0, y + offset, 26.0, 11.0),
                        Some(&**attrs),
                    )
                };
            }
        }
        true.into()
    });
    let image = NSImage::imageWithSize_flipped_drawingHandler(size, true, &draw);
    image.setTemplate(template);
    if !template {
        // Resolve label and red colors in the destination appearance each time AppKit draws.
        image.setCacheMode(NSImageCacheMode::Never);
    }
    image
}

fn draw_status_logo(logo: &NSImage, bounds: NSRect, tint: Option<&NSColor>) {
    let draw = || {
        // SAFETY: No drawing hints are supplied.
        unsafe {
            logo.drawInRect_fromRect_operation_fraction_respectFlipped_hints(
                bounds,
                NSRect::ZERO,
                NSCompositingOperation::SourceOver,
                1.0,
                true,
                None,
            );
        }
    };
    if let Some(tint) = tint {
        let context = NSGraphicsContext::currentContext()
            .expect("image drawing context")
            .CGContext();
        // SAFETY: This layer is balanced below and takes no auxiliary options.
        unsafe { CGContext::begin_transparency_layer_with_rect(Some(&context), bounds, None) };
        draw();
        tint.setFill();
        // Isolate the tint to the logo's alpha, even when drawing onto an opaque surface.
        NSRectFillUsingOperation(bounds, NSCompositingOperation::SourceAtop);
        CGContext::end_transparency_layer(Some(&context));
    } else {
        draw();
    }
}

struct Logos([Retained<NSImage>; 3]);

impl Logos {
    fn new() -> Self {
        Self(
            [
                include_bytes!("../assets/claude.pdf").as_slice(),
                include_bytes!("../assets/openai.pdf").as_slice(),
                include_bytes!("../assets/opencode.pdf").as_slice(),
            ]
            .map(|bytes| {
                let logo = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(bytes))
                    .expect("embedded provider PDF");
                logo.setTemplate(true);
                logo
            }),
        )
    }

    fn get(&self, provider: Provider) -> &NSImage {
        &self.0[match provider {
            Provider::Claude => 0,
            Provider::Codex => 1,
            Provider::OpenCode => 2,
        }]
    }
}

pub struct Popover {
    panel: Retained<NSPopover>,
    tab_strip: Retained<Canvas>,
    tabs: Vec<Tab>,
    selected: Cell<Option<usize>>,
    header: Header,
    rows: [UsageRow; 3],
    history: History,
    footer: Retained<Canvas>,
    refresh: Retained<HoverButton>,
    login: Option<(Retained<HoverButton>, Retained<NSTextField>)>,
}

impl Popover {
    fn new(state: &State, logos: &Logos, controls: &Controls, mtm: MainThreadMarker) -> Self {
        let panel = NSPopover::new(mtm);
        panel.setBehavior(NSPopoverBehavior::Transient);

        let controller = NSViewController::new(mtm);
        // Only the bundled app can be a login item.
        let has_login = NotificationCenter::is_bundled();
        let frame = rect(0.0, 0.0, WIDTH, ROW_TOP + FOOTER_HEIGHT);
        // SAFETY: Canvas inherits NSView's frame initializer.
        let content: Retained<Canvas> =
            unsafe { msg_send![Canvas::alloc(mtm), initWithFrame: frame] };
        controller.setView(&content);
        panel.setContentViewController(Some(&controller));

        let order = tab_order(&state.meters);
        // Five tabs still fit side by side; more than that scroll.
        let tab_width = ((CONTENT + TAB_GAP) / order.len() as f64 - TAB_GAP).max(58.0);
        let strip_width = order.len() as f64 * (tab_width + TAB_GAP) - TAB_GAP;
        let scroll = NSScrollView::initWithFrame(
            NSScrollView::alloc(mtm),
            rect(INSET, 10.0, CONTENT, TAB_HEIGHT + 6.0),
        );
        scroll.setBorderType(NSBorderType::NoBorder);
        scroll.setDrawsBackground(false);
        // A legacy scroller would sit on top of the usage bars under the tabs.
        scroll.setHasHorizontalScroller(false);
        let strip_frame = rect(0.0, 0.0, strip_width, TAB_HEIGHT + 6.0);
        // SAFETY: Canvas inherits NSView's frame initializer.
        let tab_strip: Retained<Canvas> =
            unsafe { msg_send![Canvas::alloc(mtm), initWithFrame: strip_frame] };
        scroll.setDocumentView(Some(&tab_strip));
        content.addSubview(&scroll);
        rounded(
            &content,
            rect(INSET, 62.0, CONTENT, 1.0),
            0.0,
            &NSColor::separatorColor(),
            mtm,
        );

        let tabs = order
            .into_iter()
            .enumerate()
            .map(|(position, index)| {
                let meter = &state.meters[index];
                Tab::new(
                    &tab_strip,
                    rect(
                        position as f64 * (tab_width + TAB_GAP),
                        0.0,
                        tab_width,
                        TAB_HEIGHT,
                    ),
                    index,
                    meter.tab_label(),
                    logos.get(meter.source.provider()),
                    controls,
                )
            })
            .collect();
        let header = Header::new(&content, mtm);
        let rows = [WindowName::FiveHours, WindowName::Week, WindowName::Month]
            .map(|name| UsageRow::new(&content, name, mtm));
        let history = History::new(&content, mtm);

        let footer = canvas(&content, rect(0.0, ROW_TOP, WIDTH, FOOTER_HEIGHT), mtm);
        rounded(
            &footer,
            rect(0.0, 0.0, WIDTH, 1.0),
            0.0,
            &NSColor::separatorColor(),
            mtm,
        );
        let buttons = if has_login { 3.0 } else { 2.0 };
        let button_width = (WIDTH - 16.0 - (buttons - 1.0) * TAB_GAP) / buttons;
        let slot = |index: f64| {
            rect(
                8.0 + index * (button_width + TAB_GAP),
                7.0,
                button_width,
                26.0,
            )
        };
        let (refresh, _) = footer_button(
            &footer,
            slot(0.0),
            "Refresh",
            "⌘R",
            ns_string!("r"),
            controls,
            sel!(refresh:),
        );
        let login = has_login.then(|| {
            footer_button(
                &footer,
                slot(1.0),
                "Open at Login",
                "",
                ns_string!(""),
                controls,
                sel!(toggleLogin:),
            )
        });
        footer_button(
            &footer,
            slot(buttons - 1.0),
            "Quit",
            "⌘Q",
            ns_string!("q"),
            controls,
            sel!(quit:),
        );

        Self {
            panel,
            tab_strip,
            tabs,
            selected: Cell::new(None),
            header,
            rows,
            history,
            footer,
            refresh,
            login,
        }
    }

    pub fn set_demo_appearance(&self) {
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        let appearance = args.windows(2).find_map(|pair| {
            if pair[0] != "-AppleInterfaceStyle" {
                return None;
            }
            match pair[1].to_str() {
                Some("Light") => NSAppearance::appearanceNamed(ns_string!("NSAppearanceNameAqua")),
                Some("Dark") => {
                    NSAppearance::appearanceNamed(ns_string!("NSAppearanceNameDarkAqua"))
                }
                _ => None,
            }
        });
        if let Some(appearance) = appearance {
            self.panel.setAppearance(Some(&appearance));
        }
    }

    pub fn is_open(&self) -> bool {
        self.panel.isShown()
    }

    pub fn close(&self) {
        self.panel.close();
    }

    pub fn focus(&self, mtm: MainThreadMarker) {
        let app = NSApplication::sharedApplication(mtm);
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
        if let Some(window) = self.footer.window() {
            window.makeKeyWindow();
        }
    }

    pub fn log_demo_frame(&self, mtm: MainThreadMarker) {
        if let (Some(window), Some(primary)) =
            (self.footer.window(), NSScreen::screens(mtm).firstObject())
        {
            let frame = window.frame();
            let screen = primary.frame();
            // screencapture measures from the top-left of the primary screen.
            let x = frame.origin.x;
            let y = screen.origin.y + screen.size.height - frame.origin.y - frame.size.height;
            eprintln!(
                "fumes: popover frame {:.0},{:.0},{:.0},{:.0}",
                x.floor(),
                y.floor(),
                (x + frame.size.width).ceil() - x.floor(),
                (y + frame.size.height).ceil() - y.floor(),
            );
        }
    }

    pub fn render(&self, state: &State, status: &StatusBar, can_refresh: bool) {
        let selected = state.selected_meter();
        let now = OffsetDateTime::now_utc().unix_timestamp();
        for tab in &self.tabs {
            tab.render(&state.meters[tab.index], tab.index == selected, now);
            if tab.index == selected && self.selected.get() != Some(selected) {
                self.tab_strip.scrollRectToVisible(tab.button.frame());
            }
        }
        self.selected.set(Some(selected));
        let meter = &state.meters[selected];
        self.header
            .render(meter, status.logos.get(meter.source.provider()), now);
        let mut top = ROW_TOP;
        for row in &self.rows {
            if row.render(meter, now, top) {
                top += ROW_HEIGHT;
            }
        }
        let today = state.day(now);
        if self.history.render(meter.week_history(today), today, top) {
            top += HISTORY_HEIGHT;
        }
        self.footer.setFrameOrigin(NSPoint::new(0.0, top));
        self.refresh.setEnabled(can_refresh);
        self.refresh
            .setAlphaValue(if can_refresh { 1.0 } else { 0.44 });
        self.refresh.update_background();
        if let Some((button, mark)) = &self.login {
            let enabled = login_item::is_enabled();
            set_text(
                mark,
                if enabled {
                    "✓ Open at Login"
                } else {
                    "Open at Login"
                },
            );
            button.setAccessibilityLabel(Some(ns_string!("Open at Login")));
            button.setAccessibilityValueDescription(Some(if enabled {
                ns_string!("on")
            } else {
                ns_string!("off")
            }));
        }
        let size = NSSize::new(WIDTH, top + FOOTER_HEIGHT);
        if self.panel.contentSize() != size {
            self.panel.setContentSize(size);
        }
    }
}

struct Tab {
    index: usize,
    button: Retained<HoverButton>,
    icon: Retained<NSImageView>,
    label: Retained<NSTextField>,
    track: Retained<NSBox>,
    fill: Retained<NSBox>,
}

impl Tab {
    fn new(
        strip: &NSView,
        frame: NSRect,
        index: usize,
        name: &str,
        logo: &NSImage,
        controls: &Controls,
    ) -> Self {
        let mtm = controls.mtm();
        let (button, view) = HoverButton::new(strip, frame, ButtonStyle::Tab);
        button.setTag(index.try_into().expect("tab index"));
        button.setAccessibilityLabel(Some(&NSString::from_str(name)));
        button.setToolTip(Some(&NSString::from_str(name)));
        connect(&button, controls, sel!(selectTab:));
        let width = frame.size.width;
        let icon = image(
            &view,
            rect((width - 14.0) / 2.0, 4.0, 14.0, 14.0),
            Some(logo),
            None,
            mtm,
        );
        // Narrow tabs give the name the full width and a slightly smaller face.
        let (size, inset) = if width < 66.0 {
            (9.5, 0.0)
        } else {
            (10.5, 3.0)
        };
        let font = NSFont::systemFontOfSize_weight(size, semibold());
        let label = label(
            &view,
            rect(inset, 18.0, width - 2.0 * inset, 15.0),
            &font,
            mtm,
        );
        label.setAlignment(NSTextAlignment::Center);
        set_text(&label, name);
        let track = rounded(
            &view,
            rect(8.0, 34.0, width - 16.0, 3.0),
            1.5,
            &track_color(),
            mtm,
        );
        let fill = rounded(&view, track.frame(), 1.5, &NSColor::systemGreenColor(), mtm);
        Self {
            index,
            button,
            icon,
            label,
            track,
            fill,
        }
    }

    fn render(&self, meter: &Meter, selected: bool, now: i64) {
        self.button.ivars().selected.set(selected);
        self.button.update_background();
        let foreground = if selected {
            NSColor::whiteColor()
        } else {
            NSColor::secondaryLabelColor()
        };
        self.icon.setContentTintColor(Some(&foreground));
        self.label.setTextColor(Some(&foreground));
        let track = if selected {
            NSColor::whiteColor().colorWithAlphaComponent(0.35)
        } else {
            track_color()
        };
        self.track.setFillColor(&track);
        let reading = meter.reading(WindowName::FiveHours);
        self.fill.setHidden(reading.pct.is_none());
        if let Some(percent) = reading.pct {
            let delta = pace_delta(
                percent,
                expected_percent(WindowName::FiveHours, now, reading.resets_at),
            );
            self.fill.setFillColor(&fill_color(percent, delta));
            self.fill.setFrame(fill_frame(self.track.frame(), percent));
        }
        self.button.setAccessibilitySelected(selected);
    }
}

struct Header {
    icon: Retained<NSImageView>,
    name: Retained<NSTextField>,
    chip: Retained<NSBox>,
    account: Retained<NSTextField>,
    updated: Retained<NSTextField>,
}

impl Header {
    fn new(view: &NSView, mtm: MainThreadMarker) -> Self {
        let icon = image(view, rect(INSET, 74.0, 18.0, 18.0), None, None, mtm);
        let name = label(
            view,
            rect(INSET + 25.0, 73.0, 120.0, 20.0),
            &NSFont::boldSystemFontOfSize(14.0),
            mtm,
        );
        let chip = rounded(view, rect(0.0, 75.0, 54.0, 16.0), 5.0, &track_color(), mtm);
        let account = secondary_label(view, rect(0.0, 74.0, 54.0, 18.0), 11.0, mtm);
        account.setAlignment(NSTextAlignment::Center);
        let updated = secondary_label(view, rect(INSET, 75.0, CONTENT, 16.0), 11.5, mtm);
        updated.setAlignment(NSTextAlignment::Right);
        Self {
            icon,
            name,
            chip,
            account,
            updated,
        }
    }

    fn render(&self, meter: &Meter, logo: &NSImage, now: i64) {
        let provider = meter.source.provider();
        let tint = if provider == Provider::Claude {
            NSColor::colorWithSRGBRed_green_blue_alpha(
                217.0 / 255.0,
                119.0 / 255.0,
                87.0 / 255.0,
                1.0,
            )
        } else {
            NSColor::labelColor()
        };
        self.icon.setImage(Some(logo));
        self.icon.setContentTintColor(Some(&tint));
        let name = if provider == Provider::OpenCode {
            "OpenCode Go"
        } else {
            provider.name()
        };
        set_text(&self.name, name);
        self.name.sizeToFit();

        // The update time is short and matters most, so it is measured first and
        // the chip with the account and plan takes what is left of the row.
        set_text(
            &self.updated,
            &meter
                .failure_reason()
                .unwrap_or_else(|| update_text(meter.age(now))),
        );
        self.updated.sizeToFit();
        let mut left = self.name.frame().origin.x + self.name.frame().size.width + 7.0;
        let updated_width = self.updated.frame().size.width.min(WIDTH - INSET - left);
        let right = WIDTH - INSET - updated_width;

        let chip = match (meter.account_label.as_deref(), meter.note) {
            (Some(account), Some(plan)) => Some(format!("{account} · {plan}")),
            (Some(text), None) | (None, Some(text)) => Some(text.to_owned()),
            (None, None) => None,
        };
        self.chip.setHidden(chip.is_none());
        self.account.setHidden(chip.is_none());
        if let Some(chip) = chip {
            set_text(&self.account, &chip);
            self.account.setToolTip(Some(&NSString::from_str(&chip)));
            self.account.sizeToFit();
            let text = self.account.frame().size;
            let width = (text.width + 12.0).min(right - 7.0 - left);
            self.chip.setFrame(rect(left, 74.0, width, 18.0));
            self.account.setFrame(rect(
                left + 5.0,
                74.0 + ((18.0 - text.height) / 2.0).round(),
                width - 10.0,
                text.height,
            ));
            left += width + 7.0;
        }
        self.updated
            .setFrame(rect(left, 75.0, WIDTH - INSET - left, 16.0));
    }
}

struct UsageRow {
    name: WindowName,
    view: Retained<Canvas>,
    percent: Retained<NSTextField>,
    track: Retained<NSBox>,
    fill: Retained<NSBox>,
    tick: Retained<NSBox>,
    pace: Retained<NSTextField>,
    reset: Retained<NSTextField>,
}

impl UsageRow {
    fn new(view: &NSView, name: WindowName, mtm: MainThreadMarker) -> Self {
        let view = canvas(view, rect(INSET, 0.0, CONTENT, ROW_HEIGHT), mtm);
        let heading = label(
            &view,
            rect(0.0, 0.0, CONTENT / 2.0, 17.0),
            &NSFont::systemFontOfSize(12.5),
            mtm,
        );
        set_text(&heading, name.label());
        let percent = label(
            &view,
            rect(CONTENT / 2.0, 0.0, CONTENT / 2.0, 17.0),
            &digits(12.5),
            mtm,
        );
        percent.setAlignment(NSTextAlignment::Right);
        let bar_frame = rect(0.0, 19.0, CONTENT, 5.0);
        let track = rounded(&view, bar_frame, 2.5, &track_color(), mtm);
        let fill = rounded(&view, bar_frame, 2.5, &NSColor::systemGreenColor(), mtm);
        let tick = rounded(
            &view,
            rect(0.0, 17.0, 2.0, 9.0),
            1.0,
            &NSColor::tertiaryLabelColor(),
            mtm,
        );
        let pace = secondary_label(&view, rect(0.0, 27.0, 174.0, 16.0), 11.0, mtm);
        let reset = secondary_label(&view, rect(174.0, 27.0, CONTENT - 174.0, 16.0), 11.0, mtm);
        reset.setAlignment(NSTextAlignment::Right);
        Self {
            name,
            view,
            percent,
            track,
            fill,
            tick,
            pace,
            reset,
        }
    }

    fn render(&self, meter: &Meter, now: i64, top: f64) -> bool {
        let reading = meter.reading(self.name);
        self.view.setHidden(reading.pct.is_none());
        let Some(percent) = reading.pct else {
            return false;
        };
        self.view.setFrameOrigin(NSPoint::new(INSET, top));
        let expected = expected_percent(self.name, now, reading.resets_at);
        let delta = pace_delta(percent, expected);
        let display = if percent.fract() == 0.0 {
            format!("{percent:.0}%")
        } else {
            format!("{percent:.1}%")
        };
        set_text(&self.percent, &display);
        let color = if percent >= CRITICAL_PCT {
            NSColor::systemRedColor()
        } else {
            NSColor::labelColor()
        };
        self.percent.setTextColor(Some(&color));
        self.fill.setFrame(fill_frame(self.track.frame(), percent));
        self.fill.setFillColor(&fill_color(percent, delta));
        self.tick.setHidden(expected.is_none());
        if let Some(expected) = expected {
            self.tick
                .setFrameOrigin(NSPoint::new((CONTENT - 2.0) * expected / 100.0, 17.0));
        }
        let (pace, pace_color) = match projection(self.name, now, reading.resets_at, percent) {
            Some(Projection::LimitReached) => ("Limit reached".into(), NSColor::systemRedColor()),
            Some(Projection::RunsOutIn { seconds, urgent }) => {
                let color = if urgent {
                    NSColor::systemRedColor()
                } else {
                    NSColor::systemOrangeColor()
                };
                (format!("Runs out in ~{}", countdown(0, seconds)), color)
            }
            None => (pace_text(delta), NSColor::secondaryLabelColor()),
        };
        set_text(&self.pace, &pace);
        self.pace.setTextColor(Some(&pace_color));
        let reset = reading.resets_at.map_or_else(String::new, |reset| {
            format!("Resets in {}", countdown(now, reset))
        });
        set_text(&self.reset, &reset);
        true
    }
}

struct History {
    view: Retained<Canvas>,
    days: [(Retained<NSBox>, Retained<NSTextField>); 7],
}

impl History {
    fn new(view: &NSView, mtm: MainThreadMarker) -> Self {
        let view = canvas(view, rect(INSET, 0.0, CONTENT, HISTORY_HEIGHT), mtm);
        let heading = secondary_label(&view, rect(0.0, 0.0, CONTENT, 16.0), 11.0, mtm);
        set_text(&heading, "Weekly use by day");
        let gap = 6.0;
        let width = (CONTENT - 6.0 * gap) / 7.0;
        rounded(
            &view,
            rect(0.0, HISTORY_TOP + HISTORY_BAR, CONTENT, 1.0),
            0.0,
            &NSColor::separatorColor(),
            mtm,
        );
        let days = std::array::from_fn(|index| {
            let frame = rect(
                index as f64 * (width + gap),
                HISTORY_TOP,
                width,
                HISTORY_BAR,
            );
            let fill = rounded(&view, frame, 2.0, &NSColor::systemGreenColor(), mtm);
            let name = secondary_label(
                &view,
                rect(frame.origin.x, HISTORY_TOP + HISTORY_BAR + 3.0, width, 13.0),
                9.5,
                mtm,
            );
            name.setAlignment(NSTextAlignment::Center);
            (fill, name)
        });
        Self { view, days }
    }

    fn render(&self, used: [f64; 7], today: i64, top: f64) -> bool {
        let peak = used.iter().copied().fold(0.0, f64::max);
        self.view.setHidden(peak <= 0.0);
        if peak <= 0.0 {
            return false;
        }
        self.view.setFrameOrigin(NSPoint::new(INSET, top));
        let scale = peak.max(2.0 * EVEN_DAY);
        let mut summary = String::from("Weekly use by day");
        for (index, ((fill, name), used)) in self.days.iter().zip(used).enumerate() {
            let day = today - 6 + index as i64;
            // Day zero, the first of January 1970, was a Thursday.
            let weekday =
                ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][(day + 4).rem_euclid(7) as usize];
            set_text(name, &weekday[..1]);
            let _ = write!(summary, ", {weekday} {used:.0}%");
            fill.setHidden(used <= 0.0);
            let height = (HISTORY_BAR * used / scale).max(2.0);
            let mut frame = fill.frame();
            frame.origin.y = HISTORY_TOP + HISTORY_BAR - height;
            frame.size.height = height;
            fill.setFrame(frame);
            let color = if used > EVEN_DAY {
                NSColor::systemOrangeColor()
            } else {
                NSColor::systemGreenColor()
            };
            fill.setFillColor(&color);
            fill.setToolTip(Some(&NSString::from_str(&format!("{weekday}: {used:.0}%"))));
        }
        self.view
            .setAccessibilityLabel(Some(&NSString::from_str(&summary)));
        true
    }
}

fn fill_color(percent: f64, delta: Option<f64>) -> Retained<NSColor> {
    match bar_color(percent, delta) {
        BarColor::Green => NSColor::systemGreenColor(),
        BarColor::Orange => NSColor::systemOrangeColor(),
        BarColor::Red => NSColor::systemRedColor(),
    }
}

fn fill_frame(mut track: NSRect, percent: f64) -> NSRect {
    track.size.width =
        (track.size.width * percent.clamp(0.0, 100.0) / 100.0).max(track.size.height);
    track
}

fn rect(x: f64, y: f64, width: f64, height: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
}

fn semibold() -> f64 {
    // SAFETY: AppKit exports this constant as an immutable CGFloat.
    unsafe { NSFontWeightSemibold }
}

fn digits(size: f64) -> Retained<NSFont> {
    NSFont::monospacedDigitSystemFontOfSize_weight(size, semibold())
}

fn track_color() -> Retained<NSColor> {
    NSColor::quaternaryLabelColor()
}

fn canvas(view: &NSView, frame: NSRect, mtm: MainThreadMarker) -> Retained<Canvas> {
    // SAFETY: Canvas inherits NSView's frame initializer.
    let child: Retained<Canvas> = unsafe { msg_send![Canvas::alloc(mtm), initWithFrame: frame] };
    view.addSubview(&child);
    child
}

fn rounded(
    view: &NSView,
    frame: NSRect,
    radius: f64,
    color: &NSColor,
    mtm: MainThreadMarker,
) -> Retained<NSBox> {
    let shape = NSBox::initWithFrame(NSBox::alloc(mtm), frame);
    shape.setBoxType(NSBoxType::Custom);
    shape.setTitlePosition(NSTitlePosition::NoTitle);
    shape.setBorderWidth(0.0);
    shape.setCornerRadius(radius);
    shape.setFillColor(color);
    view.addSubview(&shape);
    shape
}

fn image(
    view: &NSView,
    frame: NSRect,
    logo: Option<&NSImage>,
    tint: Option<&NSColor>,
    mtm: MainThreadMarker,
) -> Retained<NSImageView> {
    let image = NSImageView::initWithFrame(NSImageView::alloc(mtm), frame);
    image.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
    image.setImage(logo);
    image.setContentTintColor(tint);
    view.addSubview(&image);
    image
}

fn label(
    view: &NSView,
    frame: NSRect,
    font: &NSFont,
    mtm: MainThreadMarker,
) -> Retained<NSTextField> {
    let field = NSTextField::labelWithString(ns_string!(""), mtm);
    field.setFrame(frame);
    field.setFont(Some(font));
    field.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    field.setMaximumNumberOfLines(1);
    view.addSubview(&field);
    field
}

fn secondary_label(
    view: &NSView,
    frame: NSRect,
    size: f64,
    mtm: MainThreadMarker,
) -> Retained<NSTextField> {
    let field = label(view, frame, &NSFont::systemFontOfSize(size), mtm);
    field.setTextColor(Some(&NSColor::secondaryLabelColor()));
    field
}

fn set_text(field: &NSTextField, text: &str) {
    field.setStringValue(&NSString::from_str(text));
}

fn connect(button: &NSButton, controls: &Controls, selector: Sel) {
    // SAFETY: The retained target implements each selector as a one-argument button action.
    unsafe {
        button.setTarget(Some(controls));
        button.setAction(Some(selector));
    }
}

fn footer_button(
    view: &NSView,
    frame: NSRect,
    title: &str,
    shortcut: &str,
    key: &NSString,
    controls: &Controls,
    selector: Sel,
) -> (Retained<HoverButton>, Retained<NSTextField>) {
    let mtm = controls.mtm();
    let (button, decoration) = HoverButton::new(view, frame, ButtonStyle::Footer);
    let name = label(
        &decoration,
        rect(2.0, 5.0, frame.size.width - 4.0, 16.0),
        &NSFont::systemFontOfSize(12.0),
        mtm,
    );
    name.setAlignment(NSTextAlignment::Center);
    set_text(&name, format!("{title} {shortcut}").trim());
    button.setAccessibilityLabel(Some(&NSString::from_str(title)));
    button.setKeyEquivalent(key);
    button.setKeyEquivalentModifierMask(objc2_app_kit::NSEventModifierFlags::Command);
    connect(&button, controls, selector);
    (button, name)
}
