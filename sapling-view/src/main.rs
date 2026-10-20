use std::collections::HashMap;
use std::path::PathBuf;

use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{CursorIcon, Window, WindowAttributes, WindowId};

use acord_viewport::panes::{centred_on, window};
use acord_viewport::{
    Axis, Control, Layout, Message, Notice, PaneEvent, PanesHandle, RenderMode, Share,
};
use iced_wgpu::core::mouse;

use acord_viewport::interp::Tree;
use sapling_cli::hook::{sequence, SaplingHook, CENTRE, SINGLE};
use sapling_cli::seeding::{self, PLANT};
use sapling_cli::stage::Stage;
use sapling_cli::session::Walked;

const TREE: usize = 0;
const DOCS: [usize; 3] = [1, 2, 3];
const WIDTH: usize = 3;
const LINK: &str = "link";
const LINK_LABEL: &str = "Link scrolling";
const MODE: &str = "mode";
const MODE_LABELS: [&str; 2] = ["Three at a time", "One at a time"];
const THREE_UP: usize = 0;
const ONE_UP: usize = 1;
const STACKED: &str = "stacked";
const BESIDE: &str = "beside";
const STRIP: f32 = 26.0;
const TITLE: f32 = 24.0;
const PLOT_PAGE: &str = "/=\\ structure\n";
const FUNCTIONS_PAGE: &str = "/=\\ functions\n";
const SCOPE: &str = "scope";
const SCOPE_LABELS: [&str; 2] = ["Tests", "Functions"];
const TESTS_SCOPE: usize = 0;
const FUNCTIONS_SCOPE: usize = 1;

enum Shortcut {
    Next,
    Back,
    Save,
    Rerun,
    Quit,
}

struct Bench {
    window: Option<Window>,
    handle: Option<PanesHandle>,
    scale: f32,
    cursor: PhysicalPosition<f64>,
    modifiers: ModifiersState,
    plot: Vec<Walked>,
    sequence: Vec<Walked>,
    start: usize,
    single: Option<usize>,
    linked: bool,
    stacked: f32,
    beside: f32,
    interaction: mouse::Interaction,
    shown: [Option<usize>; 3],
    scope: usize,
    map: Tree,
    tree_page: Option<&'static str>,
    edited: HashMap<PathBuf, String>,
    session: PathBuf,
    project: PathBuf,
    said: Option<String>,
}

impl Bench {
    fn new(session: PathBuf) -> Result<Bench, String> {
        let walked = sapling_cli::session::Session::read(&session)?;
        let plot: Vec<Walked> = walked.into_iter().filter(|w| !w.seed.is_empty()).collect();
        let sequence = sequence(&plot);
        if sequence.is_empty() {
            return Err(format!("{} holds no tests to walk", session.display()));
        }
        let project = session
            .parent()
            .and_then(|p| p.parent())
            .map(PathBuf::from)
            .ok_or_else(|| "the session sits outside a project".to_string())?;
        let unsettled = sequence.iter().position(|w| w.verdict != "passed").unwrap_or(0);
        let map = seeding::function_map(&seeding::scan(&Stage::open(&project)?)?, &plot);
        Ok(Bench {
            window: None,
            handle: None,
            scale: 1.0,
            cursor: PhysicalPosition::new(0.0, 0.0),
            modifiers: ModifiersState::empty(),
            start: centred_on(sequence.len(), unsettled, WIDTH),
            plot,
            sequence,
            single: None,
            linked: false,
            stacked: 0.34,
            beside: 0.4,
            interaction: mouse::Interaction::None,
            shown: [None; 3],
            scope: TESTS_SCOPE,
            map,
            tree_page: None,
            edited: HashMap::new(),
            session,
            project,
            said: None,
        })
    }

    fn covered(&self) -> Vec<usize> {
        match self.single {
            Some(i) => vec![i],
            None => window(self.sequence.len(), self.start, WIDTH).collect(),
        }
    }

    fn layout(&self) -> Layout {
        let row = self
            .covered()
            .iter()
            .enumerate()
            .map(|(k, i)| {
                let titled = Layout::Column(vec![
                    (Layout::Label(self.sequence[*i].claim.clone()), Share::Fixed(TITLE)),
                    (Layout::Pane(DOCS[k]), Share::Ratio(1.0)),
                ]);
                (titled, Share::Ratio(1.0))
            })
            .collect();
        let mode = Control::Choice {
            options: MODE_LABELS.iter().map(|l| l.to_string()).collect(),
            chosen: if self.single.is_some() { ONE_UP } else { THREE_UP },
            act: MODE.to_string(),
        };
        let scope = Control::Choice {
            options: SCOPE_LABELS.iter().map(|l| l.to_string()).collect(),
            chosen: self.scope,
            act: SCOPE.to_string(),
        };
        let controls = match self.single {
            Some(_) => vec![scope, mode],
            None => vec![
                scope,
                mode,
                Control::Checkbox { label: LINK_LABEL.to_string(), value: self.linked, act: LINK.to_string() },
            ],
        };
        let documents = Layout::Column(vec![
            (Layout::Controls(controls), Share::Fixed(STRIP)),
            (Layout::Row { children: row, window: true }, Share::Ratio(1.0)),
        ]);
        let (axis, fraction, act) = match self.single {
            Some(_) => (Axis::Columns, self.beside, BESIDE),
            None => (Axis::Rows, self.stacked, STACKED),
        };
        Layout::Split { axis, fraction, act: act.to_string(), parts: Box::new((Layout::Pane(TREE), documents)) }
    }

    fn notices_for(entry: &Walked, note: &str) -> Vec<Notice> {
        let Some(code) = sapling_cli::codes::explaining(&entry.verdict) else {
            return Vec::new();
        };
        let Some(line) = sapling_cli::session::evaluates_at(note) else {
            return Vec::new();
        };
        vec![Notice { line, detail: code.explain().trim_end().to_string() }]
    }

    fn keep_edits(&mut self) {
        let shown: Vec<(usize, PathBuf)> = self
            .shown
            .iter()
            .enumerate()
            .filter_map(|(k, s)| s.map(|i| (k, self.sequence[i].note.clone())))
            .collect();
        let Some(handle) = &mut self.handle else { return };
        for (k, note) in shown {
            let now = handle.panes.editors[DOCS[k]].save_doc();
            let on_disk = std::fs::read_to_string(&note).unwrap_or_default();
            if now != on_disk {
                self.edited.insert(note, now);
            }
        }
    }

    fn show(&mut self) {
        self.keep_edits();
        let covered = self.covered();
        let layout = self.layout();
        let open: Vec<String> = covered.iter().map(|i| self.sequence[*i].claim.clone()).collect();
        let plot = self.plot.clone();
        let Some(handle) = &mut self.handle else { return };

        for (k, i) in covered.iter().enumerate() {
            if self.shown[k] == Some(*i) {
                continue;
            }
            let entry = self.sequence[*i].clone();
            let text = self
                .edited
                .get(&entry.note)
                .cloned()
                .unwrap_or_else(|| std::fs::read_to_string(&entry.note).unwrap_or_default());
            let notices = Self::notices_for(&entry, &text);
            let walking = vec![entry];
            let plot = plot.clone();
            let ed = &mut handle.panes.editors[DOCS[k]];
            ed.set_interpreter_setup(move |interp| {
                SaplingHook::over(interp, walking.clone(), plot.clone(), Vec::new(), Tree::default())
                    .expect("a fresh interpreter has no sapling hook yet");
            });
            ed.load_doc(&text);
            ed.set_lang_from_ext("rs");
            ed.set_notices(notices);
            self.shown[k] = Some(*i);
        }
        for slot in self.shown.iter_mut().take(DOCS.len()).skip(covered.len()) {
            *slot = None;
        }

        let map = self.map.clone();
        let tree = &mut handle.panes.editors[TREE];
        tree.set_interpreter_setup(move |interp| {
            SaplingHook::over(interp, Vec::new(), plot.clone(), open.clone(), map.clone())
                .expect("a fresh interpreter has no sapling hook yet");
        });
        let page = match self.scope {
            FUNCTIONS_SCOPE => FUNCTIONS_PAGE,
            _ => PLOT_PAGE,
        };
        match self.tree_page == Some(page) {
            true => tree.update(Message::EvalAll),
            false => {
                tree.load_doc(page);
                self.tree_page = Some(page);
            }
        }

        handle.relayout(layout);
        handle.panes.set_link(match self.linked {
            true => DOCS[..covered.len()].to_vec(),
            false => Vec::new(),
        });
        self.retitle();
    }

    fn retitle(&self) {
        let Some(window) = &self.window else { return };
        let covered = self.covered();
        let first = covered.first().map(|i| i + 1).unwrap_or(0);
        let last = covered.last().map(|i| i + 1).unwrap_or(0);
        let said = self.said.clone().map(|s| format!(" — {s}")).unwrap_or_default();
        window.set_title(&format!("sapling · {first}–{last} of {}{said}", self.sequence.len()));
    }

    fn index_of(&self, claim: &str) -> Option<usize> {
        self.sequence.iter().position(|w| w.claim == claim)
    }

    fn step(&mut self, by: i32) {
        let len = self.sequence.len() as i32;
        match self.single {
            Some(i) => self.single = Some((i as i32 + by).clamp(0, len - 1) as usize),
            None => {
                let start = (self.start as i32 + by).clamp(0, (len - WIDTH as i32).max(0));
                self.start = start as usize;
            }
        }
        self.said = None;
    }

    fn apply(&mut self, event: PaneEvent) -> bool {
        match event {
            PaneEvent::Act { act, .. } if act.name == PLANT => match act.args.as_slice() {
                [module, key] => {
                    self.plant(module, key);
                    true
                }
                _ => false,
            },
            PaneEvent::Act { act, .. } => {
                let Some(i) = act.args.first().and_then(|claim| self.index_of(claim)) else {
                    return false;
                };
                match act.name.as_str() {
                    CENTRE => match self.single {
                        Some(_) => self.single = Some(i),
                        None => self.start = centred_on(self.sequence.len(), i, WIDTH),
                    },
                    SINGLE => match self.single.take() {
                        Some(was) => self.start = centred_on(self.sequence.len(), was, WIDTH),
                        None => self.single = Some(i),
                    },
                    _ => return false,
                }
                true
            }
            PaneEvent::Control { act, value } if act == LINK => {
                self.linked = value;
                if let Some(handle) = &mut self.handle {
                    handle.panes.set_control(LINK, value);
                }
                true
            }
            PaneEvent::Control { .. } => false,
            PaneEvent::Choice { act, chosen } if act == MODE => {
                match (chosen, self.single) {
                    (THREE_UP, Some(was)) => {
                        self.single = None;
                        self.start = centred_on(self.sequence.len(), was, WIDTH);
                    }
                    (ONE_UP, None) => {
                        let covered = self.covered();
                        self.single = self.focused_doc().or_else(|| covered.get(covered.len() / 2).copied());
                    }
                    _ => return false,
                }
                true
            }
            PaneEvent::Choice { act, chosen } if act == SCOPE => {
                self.scope = chosen;
                true
            }
            PaneEvent::Choice { .. } => false,
            PaneEvent::Split { act, fraction } => {
                match act.as_str() {
                    STACKED => self.stacked = fraction,
                    BESIDE => self.beside = fraction,
                    _ => {}
                }
                false
            }
            PaneEvent::Window { steps, .. } => {
                self.step(steps);
                true
            }
        }
    }

    fn settle(&mut self) {
        let events = match &mut self.handle {
            Some(handle) => handle.panes.take_events(),
            None => return,
        };
        let mut moved = false;
        for event in events {
            moved |= self.apply(event);
        }
        if moved {
            self.show();
        }
    }

    fn focused_doc(&self) -> Option<usize> {
        let handle = self.handle.as_ref()?;
        let k = DOCS.iter().position(|p| *p == handle.panes.focus)?;
        self.shown[k]
    }

    fn save(&mut self) {
        let Some(i) = self.focused_doc() else {
            self.said = Some("click into a test before writing it back".to_string());
            self.retitle();
            return;
        };
        let Some(handle) = &mut self.handle else { return };
        let focus = handle.panes.focus;
        let edited = handle.panes.editors[focus].save_doc();
        let entry = self.sequence[i].clone();
        let pristine = self.session.join("as-found").join(entry.note.file_name().map(|n| n.to_os_string()).unwrap_or_default());

        let outcome = (|| -> Result<(), String> {
            let was = std::fs::read_to_string(&pristine).map_err(|e| format!("{e}"))?;
            let was = sapling_cli::session::block(&was).ok_or_else(|| "the pristine note holds no block".to_string())?;
            let now = sapling_cli::session::block(&edited).ok_or_else(|| "this note holds no test to write back".to_string())?;
            let text = std::fs::read_to_string(&entry.source).map_err(|e| format!("{e}"))?;
            let next = sapling_cli::session::splice(&text, &was, &now)?;
            std::fs::write(&entry.source, next).map_err(|e| format!("{e}"))?;
            std::fs::write(&entry.note, &edited).map_err(|e| format!("{e}"))?;
            Ok(())
        })();

        self.said = Some(match outcome {
            Ok(()) => {
                self.edited.remove(&entry.note);
                "written back".to_string()
            }
            Err(why) => why,
        });
        self.retitle();
    }

    fn rerun(&mut self) {
        self.keep_edits();
        let beside = std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(|d| d.join("sapling")))
            .filter(|c| c.is_file())
            .unwrap_or_else(|| PathBuf::from("sapling"));
        let ran = std::process::Command::new(beside)
            .current_dir(&self.project)
            .args(["test"])
            .env("SAPLING_HEADLESS", "1")
            .output();
        self.said = Some(match ran {
            Ok(_) => "re-run".to_string(),
            Err(why) => format!("could not re-run: {why}"),
        });
        self.reload();
        self.shown = [None; 3];
        self.show();
    }

    fn reload(&mut self) {
        let outcome = (|| -> Result<(), String> {
            let again = sapling_cli::session::Session::read(&self.session)?;
            self.plot = again.into_iter().filter(|w| !w.seed.is_empty()).collect();
            self.sequence = sequence(&self.plot);
            self.map = seeding::function_map(&seeding::scan(&Stage::open(&self.project)?)?, &self.plot);
            Ok(())
        })();
        if let Err(why) = outcome {
            self.said = Some(why);
        }
        let last = self.sequence.len().saturating_sub(1);
        self.single = self.single.map(|i| i.min(last));
        self.start = self.start.min(self.sequence.len().saturating_sub(WIDTH));
    }

    fn plant(&mut self, module: &str, key: &str) {
        self.keep_edits();
        match seeding::seed_from_map(&self.project, &self.session, module, key) {
            Ok(seeded) => {
                self.reload();
                self.single = self.index_of(&seeded.claim);
                self.said = Some(match seeded.planted_now {
                    true => format!("planted `{}`; finish its test", seeded.label),
                    false => format!("a new test for `{}`; finish it", seeded.label),
                });
            }
            Err(why) => self.said = Some(why),
        }
        self.shown = [None; 3];
    }

    fn shortcut(&mut self, which: Shortcut, event_loop: &ActiveEventLoop) {
        match which {
            Shortcut::Next => {
                self.step(1);
                self.show();
            }
            Shortcut::Back => {
                self.step(-1);
                self.show();
            }
            Shortcut::Save => self.save(),
            Shortcut::Rerun => self.rerun(),
            Shortcut::Quit => event_loop.exit(),
        }
        self.redraw();
    }

    fn follow_cursor(&mut self) {
        let (Some(window), Some(handle)) = (&self.window, &self.handle) else { return };
        if handle.interaction != self.interaction {
            self.interaction = handle.interaction;
            window.set_cursor_visible(self.interaction != mouse::Interaction::Hidden);
            window.set_cursor(cursor_icon(self.interaction));
        }
    }

    fn redraw(&self) {
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }
}

fn shortcut(mods: ModifiersState, key: &Key) -> Option<Shortcut> {
    if !(mods.control_key() || mods.super_key()) {
        return None;
    }
    match key.as_ref() {
        Key::Named(NamedKey::ArrowRight) => Some(Shortcut::Next),
        Key::Named(NamedKey::ArrowLeft) => Some(Shortcut::Back),
        Key::Character("s") => Some(Shortcut::Save),
        Key::Character("r") => Some(Shortcut::Rerun),
        Key::Character("q") => Some(Shortcut::Quit),
        _ => None,
    }
}

fn key_code(key: &Key) -> u32 {
    match key {
        Key::Named(n) => match n {
            NamedKey::Enter => 36,
            NamedKey::Tab => 48,
            NamedKey::Backspace => 51,
            NamedKey::Escape => 53,
            NamedKey::Delete => 117,
            NamedKey::ArrowLeft => 123,
            NamedKey::ArrowRight => 124,
            NamedKey::ArrowDown => 125,
            NamedKey::ArrowUp => 126,
            NamedKey::Home => 115,
            NamedKey::End => 119,
            NamedKey::PageUp => 116,
            NamedKey::PageDown => 121,
            _ => 0,
        },
        _ => 0,
    }
}

fn mod_flags(state: ModifiersState) -> u32 {
    let mut flags = 0u32;
    if state.shift_key() {
        flags |= 1 << 17;
    }
    if state.control_key() {
        flags |= 1 << 18;
    }
    if state.alt_key() {
        flags |= 1 << 19;
    }
    if state.super_key() || state.control_key() {
        flags |= 1 << 20;
    }
    flags
}

fn iced_modifiers(state: ModifiersState) -> iced_wgpu::core::keyboard::Modifiers {
    use iced_wgpu::core::keyboard::Modifiers;
    let mut m = Modifiers::empty();
    if state.shift_key() {
        m |= Modifiers::SHIFT;
    }
    if state.control_key() {
        m |= Modifiers::CTRL;
    }
    if state.alt_key() {
        m |= Modifiers::ALT;
    }
    if state.control_key() || state.super_key() {
        m |= Modifiers::LOGO;
    }
    m
}

fn cursor_icon(interaction: mouse::Interaction) -> CursorIcon {
    use mouse::Interaction as I;
    match interaction {
        I::None | I::Idle | I::Hidden => CursorIcon::Default,
        I::Pointer => CursorIcon::Pointer,
        I::Grab => CursorIcon::Grab,
        I::Grabbing => CursorIcon::Grabbing,
        I::Text => CursorIcon::Text,
        I::Crosshair => CursorIcon::Crosshair,
        I::Cell => CursorIcon::Cell,
        I::Move => CursorIcon::Move,
        I::Copy => CursorIcon::Copy,
        I::Help => CursorIcon::Help,
        I::Wait => CursorIcon::Wait,
        I::Progress => CursorIcon::Progress,
        I::ContextMenu => CursorIcon::ContextMenu,
        I::NotAllowed => CursorIcon::NotAllowed,
        I::NoDrop => CursorIcon::NoDrop,
        I::ZoomIn => CursorIcon::ZoomIn,
        I::ZoomOut => CursorIcon::ZoomOut,
        I::Alias => CursorIcon::Alias,
        I::AllScroll => CursorIcon::AllScroll,
        I::ResizingHorizontally => CursorIcon::EwResize,
        I::ResizingVertically => CursorIcon::NsResize,
        I::ResizingDiagonallyUp => CursorIcon::NeswResize,
        I::ResizingDiagonallyDown => CursorIcon::NwseResize,
        I::ResizingColumn => CursorIcon::ColResize,
        I::ResizingRow => CursorIcon::RowResize,
    }
}

fn button(b: MouseButton) -> mouse::Button {
    match b {
        MouseButton::Left => mouse::Button::Left,
        MouseButton::Right => mouse::Button::Right,
        MouseButton::Middle => mouse::Button::Middle,
        MouseButton::Back => mouse::Button::Back,
        MouseButton::Forward => mouse::Button::Forward,
        MouseButton::Other(n) => mouse::Button::Other(n),
    }
}

impl ApplicationHandler for Bench {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = WindowAttributes::default()
            .with_title("sapling")
            .with_inner_size(LogicalSize::new(1400.0, 900.0));
        let window = event_loop.create_window(attrs).expect("create window");
        self.scale = window.scale_factor() as f32;
        let size = window.inner_size();
        let w = size.width as f32 / self.scale;
        let h = size.height as f32 / self.scale;

        use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
        let display = window.display_handle().expect("display handle").as_raw();
        let win = window.window_handle().expect("window handle").as_raw();

        acord_viewport::set_palette_theme("kicad");
        match unsafe { PanesHandle::create_native(display, win, w, h, self.scale, 1 + DOCS.len(), self.layout()) } {
            Some(mut handle) => {
                for ed in &mut handle.panes.editors {
                    ed.update(Message::SetRenderMode(RenderMode::Live));
                }
                handle.panes.focus = DOCS[1];
                self.handle = Some(handle);
            }
            None => eprintln!("sapling: the window would not take a viewport"),
        }
        self.window = Some(window);
        self.show();
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        if self.handle.is_none() {
            return;
        }
        let scale = self.scale;
        match event {
            WindowEvent::CloseRequested => {
                self.handle = None;
                event_loop.exit();
            }
            WindowEvent::Resized(size) => {
                if let Some(h) = &mut self.handle {
                    h.resize(size.width as f32 / scale, size.height as f32 / scale, scale);
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.scale = scale_factor as f32;
                if let (Some(win), Some(h)) = (&self.window, &mut self.handle) {
                    let size = win.inner_size();
                    h.resize(size.width as f32 / self.scale, size.height as f32 / self.scale, self.scale);
                }
            }
            WindowEvent::RedrawRequested => {
                if let Some(h) = &mut self.handle {
                    h.render();
                }
                self.follow_cursor();
                self.settle();
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = position;
                if let Some(h) = &mut self.handle {
                    h.pointer(position.x as f32 / scale, position.y as f32 / scale);
                }
            }
            WindowEvent::MouseInput { state, button: b, .. } => {
                if let Some(h) = &mut self.handle {
                    h.button(button(b), state == ElementState::Pressed);
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let (dx, dy) = match delta {
                    MouseScrollDelta::LineDelta(dx, dy) => (dx * 20.0, dy * 20.0),
                    MouseScrollDelta::PixelDelta(d) => (d.x as f32, d.y as f32),
                };
                if let Some(h) = &mut self.handle {
                    h.wheel(dx, dy);
                }
                self.settle();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let pressed = event.state == ElementState::Pressed;
                if pressed && let Some(which) = shortcut(self.modifiers, &event.logical_key) {
                    self.shortcut(which, event_loop);
                    return;
                }
                let text = event.text.as_ref().map(|s| s.to_string());
                if let Some(h) = &mut self.handle {
                    h.key(key_code(&event.logical_key), mod_flags(self.modifiers), pressed, text.as_deref());
                }
            }
            WindowEvent::ModifiersChanged(mods) => {
                self.modifiers = mods.state();
                if let Some(h) = &mut self.handle {
                    h.modifiers(iced_modifiers(mods.state()));
                }
            }
            _ => {}
        }
        self.redraw();
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let (Some(w), Some(h)) = (&self.window, &self.handle)
            && h.wants_frame()
        {
            w.request_redraw();
        }
    }
}

fn main() {
    let Some(session) = std::env::args().nth(1) else {
        eprintln!("usage: sapling-view <session-dir>");
        std::process::exit(2);
    };
    let bench = match Bench::new(PathBuf::from(session)) {
        Ok(b) => b,
        Err(why) => {
            eprintln!("{why}");
            std::process::exit(1);
        }
    };
    println!("click a test to centre it · double-click for one at a time · ctrl-→ / ctrl-← or swipe sideways to move · ctrl-s write back · ctrl-r re-run · ctrl-q close");
    let event_loop = winit::event_loop::EventLoop::new().expect("event loop");
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut bench = bench;
    event_loop.run_app(&mut bench).expect("run");
}
