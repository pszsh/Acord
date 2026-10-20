use iced_runtime::user_interface::{self, UserInterface};
use iced_wgpu::core::renderer::Style;
use iced_wgpu::core::time::Instant;
use iced_wgpu::core::{keyboard, mouse, window, Color, Event, Point, Size, Theme};
use raw_window_handle::{RawDisplayHandle, RawWindowHandle};

use crate::gpu::Gpu;
use crate::handle::{clipboard, flush_clipboard, focused_widget, route_keys, Routed};
use crate::palette;
use crate::panes::{Axis, Layout, PaneMessage, Panes};
use crate::text_widget::wheel_lines;

pub struct PanesHandle {
    gpu: Gpu,
    cache: user_interface::Cache,
    pub panes: Panes,
    events: Vec<Event>,
    cursor: mouse::Cursor,
    pub interaction: mouse::Interaction,
    pub needs_redraw: bool,
}

impl PanesHandle {
    pub unsafe fn create_native(
        raw_display: RawDisplayHandle,
        raw_window: RawWindowHandle,
        width: f32,
        height: f32,
        scale: f32,
        count: usize,
        layout: Layout,
    ) -> Option<PanesHandle> {
        let gpu = unsafe { Gpu::create_native(raw_display, raw_window, width, height, scale)? };
        let mut panes = Panes::new(count, layout);
        panes.resize(Size::new(width, height));
        Some(PanesHandle {
            gpu,
            cache: user_interface::Cache::new(),
            panes,
            events: Vec::new(),
            cursor: mouse::Cursor::Available(Point::ORIGIN),
            interaction: mouse::Interaction::None,
            needs_redraw: true,
        })
    }

    pub fn resize(&mut self, width: f32, height: f32, scale: f32) {
        self.gpu.resize(width, height, scale);
        self.panes.resize(Size::new(width, height));
        self.needs_redraw = true;
    }

    pub fn relayout(&mut self, layout: Layout) {
        self.panes.set_layout(layout);
        let size = self.gpu.viewport.logical_size();
        self.panes.resize(Size::new(size.width, size.height));
        self.needs_redraw = true;
    }

    pub fn pointer(&mut self, x: f32, y: f32) {
        let position = Point::new(x, y);
        self.cursor = mouse::Cursor::Available(position);
        self.panes.drag_to(position);
        self.events.push(Event::Mouse(mouse::Event::CursorMoved { position }));
        self.needs_redraw = true;
    }

    pub fn button(&mut self, button: mouse::Button, pressed: bool) {
        match (button, pressed, self.cursor.position().and_then(|p| self.panes.handle_at(p))) {
            (mouse::Button::Left, true, Some(split)) => self.panes.start_drag(split),
            (mouse::Button::Left, false, _) => self.panes.end_drag(),
            _ => {}
        }
        if pressed
            && button == mouse::Button::Left
            && let Some(p) = self.cursor.position()
            && let Some(pane) = self.panes.pane_at(p)
        {
            self.panes.focus = pane;
        }
        self.events.push(Event::Mouse(match pressed {
            true => mouse::Event::ButtonPressed(button),
            false => mouse::Event::ButtonReleased(button),
        }));
        self.needs_redraw = true;
    }

    pub fn wheel(&mut self, dx: f32, dy: f32) {
        let at = self.cursor.position();
        let row = at.and_then(|p| self.panes.window_at(p));
        let linked = at.and_then(|p| self.panes.pane_at(p)).is_some_and(|p| self.panes.is_linked(p));
        let delta = mouse::ScrollDelta::Pixels { x: dx, y: dy };
        match row {
            Some(row) if dx.abs() > dy.abs() => self.panes.move_window(row, dx),
            _ if linked => self.panes.scroll_link(wheel_lines(delta)),
            _ => self.events.push(Event::Mouse(mouse::Event::WheelScrolled { delta })),
        }
        self.needs_redraw = true;
    }

    pub fn key(&mut self, keycode: u32, modifiers: u32, pressed: bool, text: Option<&str>) {
        self.events.extend(crate::bridge::build_key_events(keycode, modifiers, pressed, text));
        self.needs_redraw = true;
    }

    pub fn modifiers(&mut self, modifiers: keyboard::Modifiers) {
        self.events.push(Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)));
        self.needs_redraw = true;
    }

    pub fn wants_frame(&self) -> bool {
        self.needs_redraw
            || !self.events.is_empty()
            || self.panes.editors.iter().any(|e| e.has_pending_eval())
    }

    pub fn render(&mut self) {
        if !self.wants_frame() {
            return;
        }
        let focus = self.panes.focus;
        let Routed { messages, consumed, latest_mods, cmd_a } =
            route_keys(&self.panes.editors[focus], &self.events);
        let mut messages: Vec<PaneMessage> =
            messages.into_iter().map(|m| PaneMessage::Editor(focus, m)).collect();

        let frame = match self.gpu.surface.get_current_texture() {
            Ok(f) => f,
            Err(_) => return,
        };
        let view = frame.texture.create_view(&Default::default());
        let logical_size = self.gpu.viewport.logical_size();
        let size = Size::new(logical_size.width, logical_size.height);

        self.events.push(Event::Window(window::Event::RedrawRequested(Instant::now())));

        let cache = std::mem::take(&mut self.cache);
        let mut ui = UserInterface::build(self.panes.view(), size, cache, &mut self.gpu.renderer);
        let mut clipboard = clipboard();

        let mut kept = Vec::with_capacity(self.events.len());
        for (i, e) in self.events.drain(..).enumerate() {
            if !consumed.contains(&i) {
                kept.push(e);
            }
        }
        let (updated, _) = ui.update(&kept, self.cursor, &mut self.gpu.renderer, &mut clipboard, &mut messages);
        self.interaction = match (self.panes.dragging(), updated) {
            (Some(Axis::Rows), _) => mouse::Interaction::ResizingVertically,
            (Some(Axis::Columns), _) => mouse::Interaction::ResizingHorizontally,
            (None, user_interface::State::Updated { mouse_interaction, .. }) => mouse_interaction,
            (None, user_interface::State::Outdated) => self.interaction,
        };
        let focused_id = focused_widget(&mut ui, &self.gpu.renderer);
        let cache = ui.into_cache();

        let origin = self.panes.origin_of(focus);
        let ed = &mut self.panes.editors[focus];
        if let Some(mods) = latest_mods {
            ed.mods = mods;
        }
        if let Some(armed) = cmd_a {
            ed.cmd_a_armed = armed;
        }
        if let Some(pt) = self.cursor.position() {
            ed.cursor_pos = Point::new(pt.x - origin.x, pt.y - origin.y);
            let promoted = ed.tick_promote_drag();
            let resized = ed.tick_resize_drag();
            if promoted || resized {
                self.needs_redraw = true;
            }
        }
        ed.sync_focused_cell(focused_id.as_ref());

        for message in messages {
            self.panes.update(message);
        }
        for ed in &mut self.panes.editors {
            flush_clipboard(ed);
        }
        self.panes.settle();

        let frames: Vec<String> = self.panes.editors.iter_mut().flat_map(|ed| ed.take_pending_frames()).collect();
        let ed = &mut self.panes.editors[focus];
        let pending_focus = ed.take_pending_focus();
        let pending_scroll = ed.take_pending_scroll().map(|dy| (dy, ed.ids.scroll.clone()));

        let mut ui = UserInterface::build(self.panes.view(), size, cache, &mut self.gpu.renderer);
        if let Some(focus_id) = pending_focus {
            use iced_wgpu::core::widget::operation::focusable;
            ui.operate(&self.gpu.renderer, &mut focusable::focus(focus_id));
        }
        if let Some((delta_y, id)) = pending_scroll {
            use iced_wgpu::core::widget::operation::scrollable::{scroll_by, AbsoluteOffset};
            let mut op = scroll_by::<()>(
                iced_wgpu::core::widget::Id::from(id),
                AbsoluteOffset { x: 0.0, y: delta_y },
            );
            ui.operate(&self.gpu.renderer, &mut op);
        }

        for id in &frames {
            ui.operate(&self.gpu.renderer, &mut crate::tree_block::frame_operation(id));
        }

        let style = Style { text_color: Color::WHITE };
        ui.draw(&mut self.gpu.renderer, &Theme::Dark, &style, self.cursor);
        self.cache = ui.into_cache();

        let gpu = &mut self.gpu;
        gpu.renderer.present(Some(palette::current().base), gpu.format, &view, &gpu.viewport);
        frame.present();
        self.needs_redraw = !frames.is_empty();
    }
}
