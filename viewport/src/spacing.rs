use iced_wgpu::core::text::LineHeight;
use iced_wgpu::core::Padding;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spacing {
    size: f32,
}

const LINE: f32 = 1.3;
const HEADING_LINE: f32 = 1.4;
const HEADING_PAD: f32 = 8.0;

const LABEL: f32 = 0.92;
const ITEM: f32 = 0.85;
const HINT: f32 = 0.78;
const TITLE: f32 = 1.05;

const STRIP_PAD: (f32, f32) = (0.18, 0.85);
const ITEM_PAD: (f32, f32) = (0.32, 0.95);
const BUTTON_PAD: (f32, f32) = (0.18, 0.55);
const ACTION_PAD: (f32, f32) = (0.19, 0.95);
const FIELD_PAD: (f32, f32) = (3.0 / 14.0, 6.0 / 14.0);
const COMPACT_PAD: (f32, f32) = (2.0 / 14.0, 6.0 / 14.0);
const BAR_PAD: (f32, f32) = (4.0 / 14.0, 8.0 / 14.0);
const PANEL_PAD: f32 = 1.0;

const PANEL_RADIUS: f32 = 0.30;
const CONTROL_RADIUS: f32 = 0.18;
const RULE: f32 = 0.08;

const GAP: f32 = 1.0;
const BUTTON_GAP: f32 = 0.25;
const ROW_GAP: f32 = 0.55;
const INLINE_GAP: f32 = 0.5;
const STACK_GAP: f32 = 0.2;
const PANEL_WIDTH: f32 = 28.0;

const TABLE_CHROME: f32 = 0.77;
const TABLE_CORNER: f32 = 0.69;
const TABLE_PLUS: f32 = 0.85;
const CHECKBOX: f32 = 0.82;
const CHECKBOX_LEAST: f32 = 8.0;
const BLANK_LINE: f32 = 0.6;
const ACCENT_GAP: f32 = 0.2;

fn padding((y, x): (f32, f32), size: f32) -> Padding {
    Padding { top: y * size, right: x * size, bottom: y * size, left: x * size }
}

impl Spacing {
    pub const DEFAULT_SIZE: f32 = 14.0;
    pub const LINE_HEIGHT: LineHeight = LineHeight::Relative(LINE);
    pub const HEADING_LINE_HEIGHT: LineHeight = LineHeight::Relative(HEADING_LINE);

    pub fn of(size: f32) -> Self {
        Self { size }
    }

    pub fn size(self) -> f32 {
        self.size
    }

    pub fn line(self) -> f32 {
        self.size * LINE
    }

    pub fn heading_height(heading_size: f32) -> f32 {
        heading_size * HEADING_LINE + HEADING_PAD
    }

    pub fn label(self) -> f32 {
        self.size * LABEL
    }

    pub fn item(self) -> f32 {
        self.size * ITEM
    }

    pub fn hint(self) -> f32 {
        self.size * HINT
    }

    pub fn title(self) -> f32 {
        self.size * TITLE
    }

    pub fn strip_padding(self) -> Padding {
        padding(STRIP_PAD, self.size)
    }

    pub fn item_padding(self) -> Padding {
        padding(ITEM_PAD, self.size)
    }

    pub fn button_padding(self) -> Padding {
        padding(BUTTON_PAD, self.size)
    }

    pub fn action_padding(self) -> Padding {
        padding(ACTION_PAD, self.size)
    }

    pub fn field_padding(self) -> Padding {
        padding(FIELD_PAD, self.size)
    }

    pub fn compact_padding(self) -> Padding {
        padding(COMPACT_PAD, self.size)
    }

    pub fn bar_padding(self) -> Padding {
        padding(BAR_PAD, self.size)
    }

    pub fn panel_padding(self) -> Padding {
        Padding::new(self.size * PANEL_PAD)
    }

    pub fn panel_radius(self) -> f32 {
        self.size * PANEL_RADIUS
    }

    pub fn control_radius(self) -> f32 {
        self.size * CONTROL_RADIUS
    }

    pub fn rule(self) -> f32 {
        (self.size * RULE).max(1.0)
    }

    pub fn gap(self) -> f32 {
        self.size * GAP
    }

    pub fn button_gap(self) -> f32 {
        self.size * BUTTON_GAP
    }

    pub fn row_gap(self) -> f32 {
        self.size * ROW_GAP
    }

    pub fn inline_gap(self) -> f32 {
        self.size * INLINE_GAP
    }

    pub fn stack_gap(self) -> f32 {
        self.size * STACK_GAP
    }

    pub fn panel_width(self) -> f32 {
        self.size * PANEL_WIDTH
    }

    pub fn table_chrome(self) -> f32 {
        self.size * TABLE_CHROME
    }

    pub fn table_corner(self) -> f32 {
        self.size * TABLE_CORNER
    }

    pub fn table_plus(self) -> f32 {
        self.size * TABLE_PLUS
    }

    pub fn checkbox(self) -> f32 {
        (self.size * CHECKBOX).floor().max(CHECKBOX_LEAST)
    }

    pub fn blank_line(self) -> f32 {
        self.size * BLANK_LINE
    }

    pub fn accent_gap(self) -> f32 {
        self.size * ACCENT_GAP
    }
}
