use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBezelStyle, NSButton, NSColor, NSControl, NSEvent, NSFont, NSFontDescriptor, NSFontFamilyAttribute,
    NSFontVariationAttribute, NSLayoutAttribute, NSLayoutConstraint, NSLineBreakMode, NSPopUpButton, NSTextAlignment,
    NSTextField, NSTitlebarAccessoryViewController, NSView,
};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSPoint, NSRect, NSSize, NSString, NSUserDefaults};
use winit::window::Window;

use super::{main_thread, send};
use crate::Wake;

const HEIGHT: f64 = 28.0;
const HELD_INSET: f64 = 10.0;
const WEIGHT_AXIS: u32 = 0x7767_6874;

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "AcordTitleBarView"]
    pub struct TitleView;

    impl TitleView {
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            if event.clickCount() != 2 {
                let _: () = unsafe { msg_send![super(self), mouseDown: event] };
                return;
            }
            let Some(window) = self.window() else { return };
            let action = NSUserDefaults::standardUserDefaults().stringForKey(&NSString::from_str("AppleActionOnDoubleClick"));
            match action.map(|a| a.to_string()).as_deref() {
                Some("None") => {}
                Some("Minimize") => window.performMiniaturize(None),
                _ => window.performZoom(None),
            }
        }

        #[unsafe(method(reopenOnlyHeld:))]
        fn reopen_only_held(&self, _sender: &NSButton) {
            send(Wake::Reopen(0));
        }

        #[unsafe(method(reopenChosenHeld:))]
        fn reopen_chosen_held(&self, sender: &NSPopUpButton) {
            let index = sender.indexOfSelectedItem() - 1;
            if index >= 0 {
                send(Wake::Reopen(index as usize));
            }
        }
    }
);

pub struct TitleBar {
    label: Retained<NSTextField>,
    held_button: Retained<NSButton>,
    held_menu: Retained<NSPopUpButton>,
}

fn font(family: &str, size: f64, weight: Option<u32>) -> Retained<NSFont> {
    let family = NSString::from_str(family);
    let axis = NSNumber::new_u32(WEIGHT_AXIS);
    let variation = weight.map(|weight| NSDictionary::from_slices(&[&*axis], &[&*NSNumber::new_u32(weight)]));
    let mut keys: Vec<&NSString> = vec![unsafe { NSFontFamilyAttribute }];
    let mut values: Vec<&AnyObject> = vec![&family];
    if let Some(variation) = &variation {
        keys.push(unsafe { NSFontVariationAttribute });
        values.push(variation);
    }
    let attributes = NSDictionary::from_slices(&keys, &values);
    let descriptor = unsafe { NSFontDescriptor::fontDescriptorWithFontAttributes(Some(&attributes)) };
    NSFont::fontWithDescriptor_size(&descriptor, size).unwrap_or_else(|| panic!("{family} is registered with Core Text"))
}

impl TitleBar {
    pub fn attach(window: &Window) -> TitleBar {
        let mtm = main_thread();
        let ns = super::window::ns_window(window);
        let view = TitleView::new(mtm);
        let label = NSTextField::labelWithString(&NSString::from_str("Untitled"), mtm);
        label.setFont(Some(&font("Readex Pro", 13.0, Some(600))));
        label.setAlignment(NSTextAlignment::Center);
        label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        label.setDrawsBackground(false);
        label.setBezeled(false);
        label.setEditable(false);
        label.setSelectable(false);

        let target: &AnyObject = &view;
        let held_button =
            unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(""), Some(target), Some(sel!(reopenOnlyHeld:)), mtm) };
        let held_menu = NSPopUpButton::initWithFrame_pullsDown(NSPopUpButton::alloc(mtm), NSRect::ZERO, true);
        unsafe {
            held_menu.setTarget(Some(target));
            held_menu.setAction(Some(sel!(reopenChosenHeld:)));
        }
        let text_font = font("Atkinson Hyperlegible Next", 12.0, None);
        for control in [&**held_button as &NSControl, &**held_menu as &NSControl] {
            control.setFont(Some(&text_font));
            control.setHidden(true);
            control.setTranslatesAutoresizingMaskIntoConstraints(false);
        }
        held_button.setBezelStyle(NSBezelStyle::Badge);
        held_menu.setBezelStyle(NSBezelStyle::Badge);

        label.setTranslatesAutoresizingMaskIntoConstraints(false);
        view.setTranslatesAutoresizingMaskIntoConstraints(false);
        view.addSubview(&label);
        view.addSubview(&held_button);
        view.addSubview(&held_menu);

        let container = NSView::initWithFrame(NSView::alloc(mtm), NSRect::new(NSPoint::ZERO, NSSize::new(400.0, HEIGHT)));
        container.addSubview(&view);
        let constraints = [
            view.leadingAnchor().constraintEqualToAnchor(&container.leadingAnchor()),
            view.trailingAnchor().constraintEqualToAnchor(&container.trailingAnchor()),
            view.topAnchor().constraintEqualToAnchor(&container.topAnchor()),
            view.bottomAnchor().constraintEqualToAnchor(&container.bottomAnchor()),
            label.centerXAnchor().constraintEqualToAnchor(&view.centerXAnchor()),
            label.centerYAnchor().constraintEqualToAnchor(&view.centerYAnchor()),
            label.widthAnchor().constraintLessThanOrEqualToAnchor_multiplier(&view.widthAnchor(), 0.5),
            held_button.trailingAnchor().constraintEqualToAnchor_constant(&view.trailingAnchor(), -HELD_INSET),
            held_button.centerYAnchor().constraintEqualToAnchor(&view.centerYAnchor()),
            held_menu.trailingAnchor().constraintEqualToAnchor_constant(&view.trailingAnchor(), -HELD_INSET),
            held_menu.centerYAnchor().constraintEqualToAnchor(&view.centerYAnchor()),
        ];
        NSLayoutConstraint::activateConstraints(&NSArray::from_retained_slice(&constraints));

        let accessory = NSTitlebarAccessoryViewController::new(mtm);
        accessory.setView(&container);
        accessory.setLayoutAttribute(NSLayoutAttribute::Top);
        accessory.setFullScreenMinHeight(HEIGHT);
        ns.addTitlebarAccessoryViewController(&accessory);

        TitleBar { label, held_button, held_menu }
    }

    pub fn show(&self, first_line: &str) {
        let trimmed = first_line.trim();
        let shown = trimmed.strip_prefix("# ").unwrap_or(trimmed);
        let p = acord_viewport::current_palette();
        let (text, color) = match shown.is_empty() {
            true => ("Untitled", p.overlay0),
            false => (shown, p.text),
        };
        self.label.setStringValue(&NSString::from_str(text));
        self.label.setTextColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(color.r as f64, color.g as f64, color.b as f64, 1.0)));
    }

    pub fn set_held(&self, names: &[String]) {
        self.held_button.setHidden(names.len() != 1);
        self.held_menu.setHidden(names.len() < 2);
        if let [only] = names {
            self.held_button.setTitle(&NSString::from_str(only));
        }
        if names.len() > 1 {
            self.held_menu.removeAllItems();
            self.held_menu.addItemWithTitle(&NSString::from_str(&format!("{} unsaved", names.len())));
            for name in names {
                self.held_menu.addItemWithTitle(&NSString::from_str(name));
            }
        }
    }
}

impl TitleView {
    fn new(mtm: MainThreadMarker) -> Retained<TitleView> {
        let this = Self::alloc(mtm).set_ivars(());
        unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] }
    }
}
