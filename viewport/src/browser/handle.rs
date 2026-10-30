use std::path::PathBuf;

use iced_runtime::user_interface::{self, UserInterface};
use iced_wgpu::core::renderer::Style;
use iced_wgpu::core::{
    mouse, window, Color, Event, Pixels, Point, Size, Theme,
};

use crate::gpu::Gpu;
use crate::palette;
use super::state::{BrowserMessage, BrowserState};
use super::ui;

pub struct BrowserHandle {
    gpu: Gpu,
    cache: user_interface::Cache,
    state: BrowserState,
    events: Vec<Event>,
    cursor: mouse::Cursor,
    needs_redraw: bool,
}

impl BrowserHandle {
    pub fn new(
        window: impl Into<wgpu::SurfaceTarget<'static>>,
        width: f32,
        height: f32,
        scale: f32,
        notes_dir: PathBuf,
    ) -> Option<BrowserHandle> {
        let gpu = Gpu::new(window, width, height, scale, Pixels(13.0))?;
        Some(BrowserHandle {
            gpu,
            cache: user_interface::Cache::new(),
            state: BrowserState::new(notes_dir),
            events: Vec::new(),
            cursor: mouse::Cursor::Available(Point::new(0.0, 0.0)),
            needs_redraw: true,
        })
    }

    pub fn push(&mut self, event: Event) {
        match event {
            Event::Mouse(mouse::Event::CursorMoved { position }) => self.point(position),
            other => {
                self.events.push(other);
                self.needs_redraw = true;
            }
        }
    }

    fn point(&mut self, position: Point) {
        self.cursor = mouse::Cursor::Available(position);
        self.state.cursor_pos = position;
        let state = &self.state;
        if state.drag.is_some() || state.context_menu.is_some() || state.renaming.is_some() {
            self.events.push(Event::Mouse(mouse::Event::CursorMoved { position }));
            self.needs_redraw = true;
        }
    }

    pub fn update(&mut self, message: BrowserMessage) {
        self.state.update(message);
        self.needs_redraw = true;
    }

    pub fn resize(&mut self, width: f32, height: f32, scale: f32) {
        self.gpu.resize(width, height, scale);
        self.needs_redraw = true;
    }

    pub fn redraw(&mut self) {
        self.needs_redraw = true;
    }

    pub fn wants_frame(&self) -> bool {
        self.needs_redraw || !self.events.is_empty()
    }

    pub fn render(&mut self) {
        render(self);
        flush_pending_copy(self);
    }

    pub fn take_pending_open(&mut self) -> Option<PathBuf> {
        self.state.take_pending_open()
    }

    pub fn take_moved(&mut self) -> Vec<(PathBuf, PathBuf)> {
        std::mem::take(&mut self.state.moved)
    }

    pub fn refresh(&mut self) {
        self.state.reload_async();
        self.needs_redraw = true;
    }
}

/// spacing between staged clipboard writes so a history manager records each.
#[cfg(all(not(target_os = "ios"), feature = "native-shell"))]
const CLIP_STAGGER_MS: u64 = 150;

/// drains staged documents and writes each, then the joined whole, to the clipboard.
#[cfg(all(not(target_os = "ios"), feature = "native-shell"))]
fn flush_pending_copy(handle: &mut BrowserHandle) {
    let items = std::mem::take(&mut handle.state.pending_copy);
    if items.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        let Ok(mut board) = arboard::Clipboard::new() else { return };
        let last = items.len() - 1;
        for (i, item) in items.into_iter().enumerate() {
            if i == last {
                // final entry has to outlive the writer thread on x11/wayland
                #[cfg(target_os = "linux")]
                {
                    use arboard::SetExtLinux;
                    let _ = board.set().wait().text(item);
                }
                #[cfg(not(target_os = "linux"))]
                {
                    let _ = board.set_text(item);
                }
            } else {
                let _ = board.set_text(item);
                std::thread::sleep(std::time::Duration::from_millis(CLIP_STAGGER_MS));
            }
        }
    });
}

#[cfg(any(target_os = "ios", not(feature = "native-shell")))]
fn flush_pending_copy(_handle: &mut BrowserHandle) {}

/// matches a logo/control + c keystroke against the keyboard event.
fn is_copy_chord(ev: &Event) -> bool {
    use iced_wgpu::core::keyboard::{Event as Kbd, Key};
    if let Event::Keyboard(Kbd::KeyPressed { key: Key::Character(c), modifiers, .. }) = ev {
        return (modifiers.logo() || modifiers.control()) && c.as_str().eq_ignore_ascii_case("c");
    }
    false
}

fn is_escape(ev: &Event) -> bool {
    use iced_wgpu::core::keyboard::{key::Named, Event as Kbd, Key};
    matches!(ev, Event::Keyboard(Kbd::KeyPressed { key: Key::Named(Named::Escape), .. }))
}

fn profiling() -> bool {
    use std::sync::OnceLock;
    static P: OnceLock<bool> = OnceLock::new();
    *P.get_or_init(|| std::env::var("ACORD_BROWSER_PROFILE").is_ok())
}

/// drains pending events into messages, applies state updates, and redraws.
fn render(handle: &mut BrowserHandle) {
    if handle.state.poll_scan() {
        handle.needs_redraw = true;
    }
    let pending = !handle.events.is_empty();
    if !handle.needs_redraw && !pending {
        return;
    }
    let prof_t = std::time::Instant::now();

    let frame = match handle.gpu.surface.get_current_texture() {
        Ok(f) => f,
        Err(_) => return,
    };
    let view = frame.texture.create_view(&Default::default());
    let logical_size = handle.gpu.viewport.logical_size();
    let size = Size::new(logical_size.width, logical_size.height);

    handle
        .events
        .push(Event::Window(window::Event::RedrawRequested(iced_wgpu::core::time::Instant::now())));
    let events = std::mem::take(&mut handle.events);
    let gpu = &mut handle.gpu;
    interact(&mut handle.state, &mut gpu.renderer, &mut handle.cache, &events, handle.cursor, size);

    let cache = std::mem::take(&mut handle.cache);
    let mut ui = UserInterface::build(ui::view(&handle.state), size, cache, &mut gpu.renderer);
    ui.draw(&mut gpu.renderer, &Theme::Dark, &Style { text_color: Color::WHITE }, handle.cursor);
    handle.cache = ui.into_cache();

    gpu.renderer.present(Some(palette::current().base), gpu.format, &view, &gpu.viewport);

    frame.present();
    if profiling() {
        let e = prof_t.elapsed();
        if e.as_millis() >= 4 {
            eprintln!("browser frame: {:?}", e);
        }
    }
    handle.needs_redraw = false;
}

pub fn interact(
    state: &mut BrowserState,
    renderer: &mut iced_wgpu::Renderer,
    cache: &mut user_interface::Cache,
    events: &[Event],
    cursor: mouse::Cursor,
    size: Size,
) {
    use iced_wgpu::core::widget::operation::{focusable, text_input};

    let mut copies = false;
    let mut escapes = false;
    for ev in events {
        match ev {
            Event::Keyboard(iced_wgpu::core::keyboard::Event::ModifiersChanged(m)) => {
                state.current_modifiers = *m;
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                state.cursor_pos = *position;
            }
            _ => {}
        }
        copies |= is_copy_chord(ev);
        escapes |= is_escape(ev);
    }
    let renaming = state.renaming.is_some();
    if copies && !renaming {
        state.queue_copy();
    }

    let mut ui = UserInterface::build(ui::view(state), size, std::mem::take(cache), renderer);
    let mut messages: Vec<BrowserMessage> = Vec::new();
    let _ = ui.update(events, cursor, renderer, &mut crate::handle::clipboard(), &mut messages);
    let mut built = ui.into_cache();

    if escapes && renaming {
        messages.push(BrowserMessage::CancelRename);
    }
    for msg in messages {
        state.update(msg);
    }
    if std::mem::take(&mut state.focus_rename) {
        let mut ui = UserInterface::build(ui::view(state), size, built, renderer);
        ui.operate(renderer, &mut focusable::focus(ui::RENAME_FIELD.into()));
        ui.operate(renderer, &mut text_input::select_all(ui::RENAME_FIELD.into()));
        built = ui.into_cache();
    }
    *cache = built;
}
