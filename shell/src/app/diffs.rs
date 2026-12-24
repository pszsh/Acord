use std::path::{Path, PathBuf};
use std::sync::Arc;

use acord_viewport::panes::{Layout, Share};
use acord_viewport::workspace::{changed_lines, Original};
use acord_viewport::PanesHandle;
use iced_wgpu::core::mouse;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::ModifiersState;
use winit::window::{Window, WindowAttributes, WindowId};

use super::App;
use crate::prompt::Ask;

const ORIGINAL: usize = 0;
const CURRENT: usize = 1;

pub struct Diff {
    window: Arc<Window>,
    handle: PanesHandle,
    path: PathBuf,
    original: String,
    handed: String,
    compared: String,
    scale: f32,
    modifiers: ModifiersState,
}

impl Diff {
    fn current(&mut self) -> String {
        self.handle.panes.editors[CURRENT].save_doc()
    }

    fn compare(&mut self) {
        let current = self.current();
        if current == self.compared {
            return;
        }
        let (gone, came) = changed_lines(&self.original, &current);
        self.handle.panes.editors[ORIGINAL].changed_lines = gone;
        self.handle.panes.editors[CURRENT].changed_lines = came;
        self.handle.needs_redraw = true;
        self.compared = current;
    }
}

fn layout(name: &str) -> Layout {
    let labels = Layout::Row { children: vec![(Layout::Label("Original".to_string()), Share::Ratio(0.5)), (Layout::Label(name.to_string()), Share::Ratio(0.5))], window: false };
    let panes = Layout::Row { children: vec![(Layout::Pane(ORIGINAL), Share::Ratio(0.5)), (Layout::Pane(CURRENT), Share::Ratio(0.5))], window: false };
    Layout::Column(vec![(labels, Share::Fixed(28.0)), (panes, Share::Ratio(1.0))])
}

fn mouse_button(button: MouseButton) -> mouse::Button {
    match button {
        MouseButton::Left => mouse::Button::Left,
        MouseButton::Right => mouse::Button::Right,
        MouseButton::Middle => mouse::Button::Middle,
        MouseButton::Back => mouse::Button::Back,
        MouseButton::Forward => mouse::Button::Forward,
        MouseButton::Other(n) => mouse::Button::Other(n),
    }
}

impl App {
    pub(super) fn show_changes(&mut self, event_loop: &ActiveEventLoop, id: WindowId, path: &Path) {
        let name = crate::files::display_name(path);
        let original = match self.original_of(path) {
            Some(Original::Absent) => String::new(),
            Some(Original::Kept(bytes)) => match String::from_utf8(bytes) {
                Ok(text) => text,
                Err(_) => return self.notice(id, Ask::notice(&format!("The original of {name} is not UTF-8 text."), None)),
            },
            None => return self.notice(id, Ask::notice(&format!("Acord kept no original of {name}."), Some("Acord keeps a file's original from the first time it opens the file in this workspace."))),
        };
        let open = self.editors.iter_mut().find(|e| e.file.as_deref() == Some(path));
        let current = match open {
            Some(editor) => editor.text(),
            None => std::fs::read_to_string(path).unwrap_or_default(),
        };
        let attributes = WindowAttributes::default().with_title(format!("{name} — Changes")).with_inner_size(LogicalSize::new(1300.0, 800.0));
        let window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(why) => return self.notice(id, Ask::notice("The changes could not be shown", Some(&why.to_string()))),
        };
        let scale = window.scale_factor() as f32;
        let size = window.inner_size().to_logical::<f32>(scale as f64);
        let Some(mut handle) = PanesHandle::new(window.clone(), size.width, size.height, scale, 2, layout(&name)) else {
            return self.notice(id, Ask::notice("The changes could not be shown", Some("The window has no drawing surface.")));
        };
        let ext = path.extension().map(|ext| ext.to_string_lossy().into_owned()).unwrap_or_default();
        for (pane, text) in [(ORIGINAL, &original), (CURRENT, &current)] {
            let editor = &mut handle.panes.editors[pane];
            editor.set_lang_from_ext(&ext);
            editor.load_doc(text, None);
        }
        handle.panes.set_link(vec![ORIGINAL, CURRENT]);
        let mut diff = Diff { window, handle, path: path.to_path_buf(), original, handed: current, compared: String::new(), scale, modifiers: ModifiersState::empty() };
        diff.compare();
        self.diffs.push(diff);
    }

    pub(super) fn is_diff(&self, id: WindowId) -> bool {
        self.diffs.iter().any(|diff| diff.window.id() == id)
    }

    pub(super) fn diff_focused(&self) -> Option<WindowId> {
        self.focused.filter(|id| self.is_diff(*id))
    }

    pub(super) fn hand_over(&mut self, event_loop: &ActiveEventLoop, id: WindowId, save: bool) {
        let notes = self.notes_dir();
        let Some(index) = self.diffs.iter().position(|diff| diff.window.id() == id) else { return };
        let current = self.diffs[index].current();
        if current == self.diffs[index].handed && !save {
            return;
        }
        self.diffs[index].handed = current.clone();
        let path = self.diffs[index].path.clone();
        let open = self.editors.iter().find(|e| e.file.as_deref() == Some(path.as_path())).map(|e| e.window.id());
        let window = match open {
            Some(window) => window,
            None => {
                self.spawn(event_loop, Some(&path), false);
                let Some(window) = self.front else { return };
                window
            }
        };
        let Some(editor) = self.editor(window) else { return };
        editor.viewport.edit().set_text(&current);
        if save {
            let saved = editor.save(&notes);
            self.settle(window, saved);
        }
    }

    pub(super) fn diff_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if let WindowEvent::CloseRequested = event {
            self.hand_over(event_loop, id, false);
            self.diffs.retain(|diff| diff.window.id() != id);
            return;
        }
        if let WindowEvent::Focused(true) = event {
            self.focused = Some(id);
        }
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        if let WindowEvent::KeyboardInput { event: key, .. } = &event
            && key.state == ElementState::Pressed
            && let Some(diff) = self.diffs.iter().find(|diff| diff.window.id() == id)
            && let Some(crate::Action::Save) = crate::keys::shortcut(diff.modifiers, &key.logical_key)
        {
            return self.hand_over(event_loop, id, true);
        }
        let Some(diff) = self.diffs.iter_mut().find(|diff| diff.window.id() == id) else { return };
        let scale = diff.scale;
        match &event {
            WindowEvent::RedrawRequested => {
                diff.handle.render();
                diff.compare();
                return;
            }
            WindowEvent::Resized(size) => {
                let logical = size.to_logical::<f32>(scale as f64);
                diff.handle.resize(logical.width, logical.height, scale);
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                diff.scale = *scale_factor as f32;
                let logical = diff.window.inner_size().to_logical::<f32>(*scale_factor);
                diff.handle.resize(logical.width, logical.height, diff.scale);
            }
            WindowEvent::CursorMoved { position, .. } => diff.handle.pointer(position.x as f32 / scale, position.y as f32 / scale),
            WindowEvent::MouseInput { state, button, .. } => diff.handle.button(mouse_button(*button), *state == ElementState::Pressed),
            WindowEvent::MouseWheel { delta, .. } => {
                let (dx, dy) = match delta {
                    MouseScrollDelta::LineDelta(dx, dy) => (dx * 20.0, dy * 20.0),
                    MouseScrollDelta::PixelDelta(d) => (d.x as f32, d.y as f32),
                };
                diff.handle.wheel(dx, dy);
            }
            WindowEvent::KeyboardInput { .. } | WindowEvent::ModifiersChanged(_) | WindowEvent::Ime(_) => {
                if let WindowEvent::ModifiersChanged(modifiers) = &event {
                    diff.modifiers = modifiers.state();
                }
                for converted in acord_viewport::input::events(&event, scale, diff.modifiers) {
                    diff.handle.key(converted);
                }
            }
            _ => {}
        }
        diff.window.request_redraw();
    }

    pub(super) fn redraw_diffs(&self) {
        for diff in self.diffs.iter().filter(|diff| diff.handle.wants_frame()) {
            diff.window.request_redraw();
        }
    }
}
