use std::path::PathBuf;

use iced_graphics::{Shell, Viewport};
use iced_runtime::user_interface::{self, UserInterface};
use iced_wgpu::core::renderer::Style;
use iced_wgpu::core::{
    clipboard, mouse, window, Color, Event, Pixels, Point, Size, Theme,
};
use iced_wgpu::Engine;
use raw_window_handle::{RawDisplayHandle, RawWindowHandle};
#[cfg(target_os = "macos")]
use raw_window_handle::{AppKitDisplayHandle, AppKitWindowHandle};
#[cfg(target_os = "windows")]
use raw_window_handle::{Win32WindowHandle, WindowsDisplayHandle};
#[cfg(any(target_os = "macos", target_os = "windows"))]
use std::ptr::NonNull;
#[cfg(any(target_os = "macos", target_os = "windows"))]
use std::os::raw::c_void;

use crate::palette;
use super::state::{BrowserMessage, BrowserState};
use super::ui;

/// wgpu surface, iced renderer, and state for one browser window.
pub struct BrowserHandle {
    pub surface: wgpu::Surface<'static>,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub format: wgpu::TextureFormat,
    pub width: u32,
    pub height: u32,
    pub scale: f32,

    pub renderer: iced_wgpu::Renderer,
    pub viewport: Viewport,
    pub cache: user_interface::Cache,
    pub state: BrowserState,
    pub events: Vec<Event>,
    pub cursor: mouse::Cursor,
    pub needs_redraw: bool,
}

/// clipboard stub, discards all reads and writes.
struct NoopClipboard;

impl clipboard::Clipboard for NoopClipboard {
    fn read(&self, _kind: clipboard::Kind) -> Option<String> { None }
    fn write(&mut self, _kind: clipboard::Kind, _contents: String) {}
}

/// spacing between staged clipboard writes so a history manager records each.
#[cfg(feature = "native-shell")]
const CLIP_STAGGER_MS: u64 = 150;

/// drains staged documents and writes each, then the joined whole, to the clipboard.
#[cfg(feature = "native-shell")]
pub fn flush_pending_copy(handle: &mut BrowserHandle) {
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

#[cfg(not(feature = "native-shell"))]
pub fn flush_pending_copy(_handle: &mut BrowserHandle) {}

/// matches a logo/control + c keystroke against the keyboard event.
fn is_copy_chord(ev: &Event) -> bool {
    use iced_wgpu::core::keyboard::{Event as Kbd, Key};
    if let Event::Keyboard(Kbd::KeyPressed { key: Key::Character(c), modifiers, .. }) = ev {
        return (modifiers.logo() || modifiers.control()) && c.as_str().eq_ignore_ascii_case("c");
    }
    false
}

fn profiling() -> bool {
    use std::sync::OnceLock;
    static P: OnceLock<bool> = OnceLock::new();
    *P.get_or_init(|| std::env::var("ACORD_BROWSER_PROFILE").is_ok())
}

pub fn create(
    raw_display: RawDisplayHandle,
    raw_window: RawWindowHandle,
    width: f32,
    height: f32,
    scale: f32,
    notes_dir: PathBuf,
) -> Option<BrowserHandle> {
    #[cfg(target_os = "macos")]
    let backends = wgpu::Backends::METAL;
    #[cfg(target_os = "windows")]
    let backends = wgpu::Backends::DX12;
    // Vulkan + GL fallback
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let backends = wgpu::Backends::VULKAN | wgpu::Backends::GL;

    let prof_t = std::time::Instant::now();
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
        backends,
        ..Default::default()
    });

    let target = wgpu::SurfaceTargetUnsafe::RawHandle {
        raw_display_handle: raw_display,
        raw_window_handle: raw_window,
    };

    let surface = match unsafe { instance.create_surface_unsafe(target) } {
        Ok(s) => s,
        Err(e) => {
            eprintln!("acord: browser surface creation failed: {e}");
            return None;
        }
    };

    let adapter = match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: Some(&surface),
        force_fallback_adapter: false,
    })) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("acord: browser adapter request failed: {e}");
            return None;
        }
    };

    let (device, queue) =
        match pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())) {
            Ok(dq) => dq,
            Err(e) => {
                eprintln!("acord: browser device request failed: {e}");
                return None;
            }
        };
    if profiling() {
        eprintln!("browser create: adapter+device {:?}", prof_t.elapsed());
    }

    let phys_w = (width * scale) as u32;
    let phys_h = (height * scale) as u32;

    let caps = surface.get_capabilities(&adapter);
    let format = match caps.formats.first().copied() {
        Some(f) => f,
        None => {
            eprintln!("acord: browser surface has no compatible formats");
            return None;
        }
    };

    surface.configure(
        &device,
        &wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: phys_w.max(1),
            height: phys_h.max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode: caps
                .alpha_modes
                .first()
                .copied()
                .unwrap_or(wgpu::CompositeAlphaMode::Auto),
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        },
    );

    let engine = Engine::new(&adapter, device.clone(), queue.clone(), format, None, Shell::headless());
    crate::fonts::install();
    let renderer = iced_wgpu::Renderer::new(engine, crate::fonts::TEXT_FONT, Pixels(13.0));
    let viewport = Viewport::with_physical_size(Size::new(phys_w.max(1), phys_h.max(1)), scale);
    if profiling() {
        eprintln!("browser create: +engine+renderer {:?}", prof_t.elapsed());
    }

    let state = BrowserState::new(notes_dir);
    if profiling() {
        eprintln!("browser create: total {:?}", prof_t.elapsed());
    }

    Some(BrowserHandle {
        surface,
        device,
        queue,
        format,
        width: phys_w,
        height: phys_h,
        scale,
        renderer,
        viewport,
        cache: user_interface::Cache::new(),
        state,
        events: Vec::new(),
        cursor: mouse::Cursor::Available(Point::new(0.0, 0.0)),
        needs_redraw: true,
    })
}

/// drains pending events into messages, applies state updates, and redraws.
pub fn render(handle: &mut BrowserHandle) {
    if handle.state.poll_scan() {
        handle.needs_redraw = true;
    }
    let pending = !handle.events.is_empty();
    if !handle.needs_redraw && !pending {
        return;
    }
    let prof_t = std::time::Instant::now();

    let frame = match handle.surface.get_current_texture() {
        Ok(f) => f,
        Err(_) => return,
    };
    let view = frame.texture.create_view(&Default::default());
    let logical_size = handle.viewport.logical_size();

    handle
        .events
        .push(Event::Window(window::Event::RedrawRequested(iced_wgpu::core::time::Instant::now())));

    // pre-scan: update modifier and cursor state before message dispatch
    let mut do_copy = false;
    for ev in &handle.events {
        match ev {
            Event::Keyboard(iced_wgpu::core::keyboard::Event::ModifiersChanged(m)) => {
                handle.state.current_modifiers = *m;
            }
            Event::Mouse(iced_wgpu::core::mouse::Event::CursorMoved { position }) => {
                handle.state.cursor_pos = *position;
            }
            _ => {}
        }
        if is_copy_chord(ev) {
            do_copy = true;
        }
    }
    if do_copy {
        handle.state.queue_copy();
    }

    let cache = std::mem::take(&mut handle.cache);
    let mut ui = UserInterface::build(
        ui::view(&handle.state),
        Size::new(logical_size.width, logical_size.height),
        cache,
        &mut handle.renderer,
    );

    let mut clipboard = NoopClipboard;
    let mut messages: Vec<BrowserMessage> = Vec::new();

    let _ = ui.update(
        &handle.events,
        handle.cursor,
        &mut handle.renderer,
        &mut clipboard,
        &mut messages,
    );
    handle.events.clear();

    let theme = Theme::Dark;
    let style = Style { text_color: Color::WHITE };

    if messages.is_empty() {
        ui.draw(&mut handle.renderer, &theme, &style, handle.cursor);
        handle.cache = ui.into_cache();
    } else {
        let cache = ui.into_cache();
        for msg in messages.drain(..) {
            handle.state.update(msg);
        }
        let mut ui = UserInterface::build(
            ui::view(&handle.state),
            Size::new(logical_size.width, logical_size.height),
            cache,
            &mut handle.renderer,
        );
        ui.draw(&mut handle.renderer, &theme, &style, handle.cursor);
        handle.cache = ui.into_cache();
    }

    handle
        .renderer
        .present(Some(palette::current().base), handle.format, &view, &handle.viewport);

    frame.present();
    if profiling() {
        let e = prof_t.elapsed();
        if e.as_millis() >= 4 {
            eprintln!("browser frame: {:?}", e);
        }
    }
    handle.needs_redraw = false;
}

pub fn resize(handle: &mut BrowserHandle, width: f32, height: f32, scale: f32) {
    let phys_w = (width * scale) as u32;
    let phys_h = (height * scale) as u32;
    if phys_w == 0 || phys_h == 0 { return; }

    handle.width = phys_w;
    handle.height = phys_h;
    handle.scale = scale;
    handle.viewport = Viewport::with_physical_size(Size::new(phys_w, phys_h), scale);

    handle.surface.configure(
        &handle.device,
        &wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: handle.format,
            width: phys_w,
            height: phys_h,
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        },
    );
    handle.needs_redraw = true;
}

pub fn push_mouse_move(handle: &mut BrowserHandle, x: f32, y: f32) {
    let position = Point::new(x, y);
    handle.cursor = mouse::Cursor::Available(position);
    handle.state.cursor_pos = position;
    if handle.state.drag.is_some() || handle.state.context_menu.is_some() {
        handle.events.push(Event::Mouse(mouse::Event::CursorMoved { position }));
        handle.needs_redraw = true;
    }
}

pub fn push_mouse_button(handle: &mut BrowserHandle, button: u8, pressed: bool) {
    let btn = match button {
        0 => mouse::Button::Left,
        1 => mouse::Button::Right,
        2 => mouse::Button::Middle,
        n => mouse::Button::Other(n as u16),
    };
    let ev = if pressed {
        mouse::Event::ButtonPressed(btn)
    } else {
        mouse::Event::ButtonReleased(btn)
    };
    handle.events.push(Event::Mouse(ev));
    handle.needs_redraw = true;
}

pub fn push_scroll(handle: &mut BrowserHandle, delta_x: f32, delta_y: f32) {
    handle.events.push(Event::Mouse(mouse::Event::WheelScrolled {
        delta: mouse::ScrollDelta::Pixels { x: delta_x, y: delta_y },
    }));
    handle.needs_redraw = true;
}

pub fn push_event(handle: &mut BrowserHandle, event: Event) {
    handle.events.push(event);
    handle.needs_redraw = true;
}

pub fn take_pending_open(handle: &mut BrowserHandle) -> Option<PathBuf> {
    handle.state.take_pending_open()
}

pub fn refresh(handle: &mut BrowserHandle) {
    handle.state.reload_async();
    handle.needs_redraw = true;
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
pub fn create_from_native(
    native_handle: *mut c_void,
    width: f32,
    height: f32,
    scale: f32,
    notes_dir: PathBuf,
) -> Option<BrowserHandle> {
    let ptr = NonNull::new(native_handle)?;

    #[cfg(target_os = "macos")]
    let (raw_window, raw_display) = (
        RawWindowHandle::AppKit(AppKitWindowHandle::new(ptr)),
        RawDisplayHandle::AppKit(AppKitDisplayHandle::new()),
    );
    #[cfg(target_os = "windows")]
    let (raw_window, raw_display) = {
        let wh = Win32WindowHandle::new(std::num::NonZero::new(ptr.as_ptr() as isize).unwrap());
        (
            RawWindowHandle::Win32(wh),
            RawDisplayHandle::Windows(WindowsDisplayHandle::new()),
        )
    };

    create(raw_display, raw_window, width, height, scale, notes_dir)
}

pub fn push_key_native(
    handle: &mut BrowserHandle,
    keycode: u32,
    modifier_flags: u32,
    pressed: bool,
    text: Option<&str>,
) {
    for ev in crate::bridge::build_key_events(keycode, modifier_flags, pressed, text) {
        handle.events.push(ev);
    }
    handle.needs_redraw = true;
}
