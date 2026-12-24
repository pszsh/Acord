
#[macro_export]
macro_rules! ios_dlog {
    ($($arg:tt)*) => {{
        #[cfg(all(debug_assertions, target_os = "ios"))]
        {
            eprintln!("[viewport {}:{}] {}", file!(), line!(), format!($($arg)*));
        }
    }};
}

pub mod block;
pub mod blocks;
pub mod browser;
pub mod color_picker;
pub mod editor;
pub(crate) mod gpu;
pub mod handle;
pub mod heading_block;
pub mod hr_block;
#[cfg(feature = "winit")]
pub mod input;
pub mod keymap;
pub mod looks;
pub mod math;
pub mod module;
pub mod oklab;
pub mod palette;
pub mod pane_handle;
pub mod panes;
pub mod print;
pub mod selection;
pub mod sidecar;
pub mod companion;
pub mod disk;
pub mod dock;
pub mod file_tree;
pub mod workspace;
pub mod macros;
#[cfg(not(target_os = "ios"))]
pub mod terminal;
pub mod syntax;
pub mod table_block;
pub mod text_block;
pub mod text_widget;
pub mod tree_block;
pub mod widgets;
pub mod embed;
pub mod fonts;
pub mod spacing;
pub mod scroll;
pub mod seeds;

pub use acord_core::*;

pub use crate::block::{Block, BlockCommand, LayeredView, ViewCtx};
pub use crate::browser::BrowserHandle;
pub use crate::editor::{EditorState, Message, Notice, RenderMode, ShellAction};
pub use crate::handle::ViewportHandle;
pub use crate::palette::{Palette, current as current_palette, set_theme as set_palette_theme};
pub use crate::pane_handle::PanesHandle;
pub use crate::panes::{Axis, Control, Layout, PaneEvent, Panes, Share};
pub use crate::selection::{BlockId, InnerPath, NodePath, Selection, TextPos};
pub use crate::syntax::{SyntaxHighlight, SyntaxHighlighter, SyntaxRules, SyntaxSettings};
pub use crate::text_widget::{Content, TextEditor};
