use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{define_class, msg_send, sel, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBezelStyle, NSButton, NSColor, NSControl, NSEvent, NSFont, NSFontDescriptor, NSLayoutAttribute, NSLayoutConstraint, NSLayoutConstraintOrientation, NSLayoutPriorityDefaultLow, NSLineBreakMode, NSPopUpButton, NSTextAlignment,
    NSTextField, NSTitlebarAccessoryViewController, NSView,
};
use objc2_core_foundation::CFRetained;
use objc2_foundation::{NSArray, NSPoint, NSRect, NSSize, NSString, NSUserDefaults};
use winit::window::Window;

use super::{main_thread, send};
use crate::Wake;
use acord_viewport::editor::Docket;

fn chosen(tag: isize) -> Wake {
    match tag >= 0 {
        true => Wake::Reopen(tag as usize),
        false => Wake::OpenSaved((-tag - 1) as usize),
    }
}

const HEIGHT: f64 = 28.0;
const HELD_INSET: f64 = 10.0;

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
        fn reopen_only_held(&self, sender: &NSButton) {
            send(chosen(sender.tag()));
        }

        #[unsafe(method(reopenChosenHeld:))]
        fn reopen_chosen_held(&self, sender: &NSPopUpButton) {
            if sender.indexOfSelectedItem() > 0 {
                send(chosen(sender.selectedTag()));
            }
        }
    }
);

pub struct TitleBar {
    label: Retained<NSTextField>,
    held_button: Retained<NSButton>,
    held_menu: Retained<NSPopUpButton>,
}

fn font(family: &str, size: f64, weight: u16) -> Retained<NSFont> {
    let bundled = super::fonts::face(family, weight);
    let descriptor: &NSFontDescriptor = unsafe { &*CFRetained::as_ptr(&bundled).as_ptr().cast::<NSFontDescriptor>() };
    NSFont::fontWithDescriptor_size(descriptor, size).unwrap_or_else(|| panic!("{family} at weight {weight} makes a font"))
}

impl TitleBar {
    pub fn attach(window: &Window) -> TitleBar {
        let mtm = main_thread();
        let ns = super::window::ns_window(window);
        let view = TitleView::new(mtm);
        let label = NSTextField::labelWithString(&NSString::from_str("Untitled"), mtm);
        label.setFont(Some(&font(acord_viewport::fonts::HEADING, 13.0, 600)));
        label.setAlignment(NSTextAlignment::Center);
        label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        label.setContentCompressionResistancePriority_forOrientation(NSLayoutPriorityDefaultLow, NSLayoutConstraintOrientation::Horizontal);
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
        let text_font = font(acord_viewport::fonts::TEXT, 12.0, 400);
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

    pub fn set_held(&self, docket: &Docket) {
        let entries: Vec<(String, isize)> = docket
            .unsaved
            .iter()
            .enumerate()
            .map(|(index, name)| (name.clone(), index as isize))
            .chain(docket.saved.iter().enumerate().map(|(index, name)| (format!("{name} (saved)"), -(index as isize) - 1)))
            .collect();
        self.held_button.setHidden(entries.len() != 1);
        self.held_menu.setHidden(entries.len() < 2);
        if let [(only, tag)] = entries.as_slice() {
            self.held_button.setTitle(&NSString::from_str(only));
            self.held_button.setTag(*tag);
        }
        if entries.len() > 1 {
            self.held_menu.removeAllItems();
            self.held_menu.addItemWithTitle(&NSString::from_str(&docket.label().unwrap_or_default()));
            for (name, tag) in entries {
                self.held_menu.addItemWithTitle(&NSString::from_str(&name));
                if let Some(item) = self.held_menu.lastItem() {
                    item.setTag(tag);
                }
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

#[cfg(test)]
mod tests {
    use super::font;

    #[test]
    fn a_bundled_family_makes_its_font_at_the_weight_asked() {
        use acord_viewport::fonts::{HEADING, TEXT};
        let made = [font(HEADING, 13.0, 600), font(HEADING, 13.0, 400), font(TEXT, 12.0, 400)];
        let names = made.map(|font| font.fontName().to_string());
        assert_eq!(names, ["Signed-Semibold", "Signed", "Unsigned"]);
    }
}
