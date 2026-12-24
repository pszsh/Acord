use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use acord_viewport::browser::BrowserMessage;
use acord_viewport::editor::{Docket, LayoutMode, Opened, Review, ReviewStep};
use acord_viewport::{BrowserHandle, Message, RenderMode, ShellAction};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::ModifiersState;
use winit::window::{Theme, Window, WindowAttributes, WindowId};

use crate::config::Config;
use crate::docked::Over;
use crate::editor::{Editor, Saved};
use crate::prompt::{self, Ask, Prompt};
use crate::{Action, Wake};

#[cfg(not(target_os = "ios"))]
use crate::dialog::{Asked, Dialogs};

mod diffs;
mod opening;
mod seeds;
mod workspaces;

const TICK: Duration = Duration::from_millis(100);

pub fn event_loop() -> EventLoop<Wake> {
    let mut builder = EventLoop::<Wake>::with_user_event();
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::EventLoopBuilderExtMacOS;
        builder.with_default_menu(false);
    }
    let event_loop = builder.build().expect("the system gives Acord an event loop");
    #[cfg(target_os = "macos")]
    crate::macos::install(event_loop.create_proxy());
    event_loop
}

struct Browser {
    window: Arc<Window>,
    handle: BrowserHandle,
    scale: f32,
    modifiers: ModifiersState,
    visible: bool,
}

#[derive(Default)]
struct Reviewing {
    windows: Vec<WindowId>,
    index: usize,
    saved: HashSet<WindowId>,
    frame: Option<(PhysicalPosition<i32>, PhysicalSize<u32>)>,
}

pub struct App {
    proxy: EventLoopProxy<Wake>,
    compiler: acord_compiler::Compiler,
    config: Config,
    editors: Vec<Editor>,
    front: Option<WindowId>,
    focused: Option<WindowId>,
    browser: Option<Browser>,
    held: Vec<WindowId>,
    review: Reviewing,
    prompts: HashMap<WindowId, Prompt>,
    workspaces: Vec<workspaces::Opened>,
    diffs: Vec<diffs::Diff>,
    discarding: bool,
    started: bool,
    next_tick: Instant,
    #[cfg(not(target_os = "ios"))]
    dialogs: Dialogs,
}

impl App {
    pub fn new(proxy: EventLoopProxy<Wake>) -> App {
        App {
            #[cfg(not(target_os = "ios"))]
            dialogs: Dialogs::new(proxy.clone()),
            proxy,
            compiler: acord_compiler::Compiler::started(),
            config: Config::load(),
            editors: Vec::new(),
            front: None,
            focused: None,
            browser: None,
            held: Vec::new(),
            review: Reviewing::default(),
            prompts: HashMap::new(),
            workspaces: Vec::new(),
            diffs: Vec::new(),
            discarding: false,
            started: false,
            next_tick: Instant::now(),
        }
    }

    fn notes_dir(&self) -> PathBuf {
        self.config.notes_dir()
    }

    fn editor(&mut self, id: WindowId) -> Option<&mut Editor> {
        self.editors.iter_mut().find(|e| e.window.id() == id)
    }

    fn ids(&self) -> Vec<WindowId> {
        self.editors.iter().map(|e| e.window.id()).collect()
    }

    fn front_editor(&mut self) -> Option<&mut Editor> {
        let front = self.front;
        let index = self
            .editors
            .iter()
            .position(|e| Some(e.window.id()) == front && !e.held)
            .or_else(|| self.editors.iter().position(|e| !e.held))?;
        self.editors.get_mut(index)
    }

    fn browser_focused(&self) -> bool {
        self.browser.as_ref().is_some_and(|b| b.visible && Some(b.window.id()) == self.focused)
    }

    fn spawn(&mut self, event_loop: &ActiveEventLoop, path: Option<&Path>, main: bool) {
        let window = match event_loop.create_window(editor_attributes()) {
            Ok(window) => Arc::new(window),
            Err(why) => {
                eprintln!("acord: no window: {why}");
                return;
            }
        };
        #[cfg(target_os = "macos")]
        crate::macos::window::configure(&window, main.then_some("AcordMainWindow"));
        #[cfg(not(target_os = "macos"))]
        let _ = main;
        let Some(editor) = Editor::new(window, &self.config) else {
            eprintln!("acord: the window has no drawing surface");
            return;
        };
        let id = editor.window.id();
        let proxy = self.proxy.clone();
        let mut editor = editor;
        editor.viewport.set_waker(Arc::new(move || {
            let _ = proxy.send_event(Wake::Output);
        }));
        let proxy = self.proxy.clone();
        editor.viewport.edit().start_compiler(self.compiler.clone(), move || {
            let _ = proxy.send_event(Wake::Compiled(id));
        });
        self.editors.push(editor);
        self.front = Some(id);
        if let Some(path) = path {
            self.load(id, path);
        }
        self.refresh_held();
    }

    fn load(&mut self, id: WindowId, path: &Path) {
        let notes = self.notes_dir();
        self.remember(path);
        let Some(editor) = self.editor(id) else { return };
        if let Err(unread) = editor.load(path, &notes) {
            let name = crate::files::display_name(path);
            return self.notice(id, Ask::notice(&format!("Acord could not read {name}: {unread}."), None));
        }
        self.note_recent(path);
        self.refresh_seeds(id);
    }

    fn note_recent(&mut self, opened: &Path) {
        let Ok(opened) = opened.canonicalize() else { return };
        let recent = crate::recent::noted(&self.config.recent(), &opened);
        self.show_recent(recent);
    }

    fn show_recent(&mut self, recent: Vec<PathBuf>) {
        self.config.set_recent(&recent);
        #[cfg(target_os = "macos")]
        crate::macos::menu::show_recent(&recent);
    }

    fn open_recent(&mut self, event_loop: &ActiveEventLoop, index: usize) {
        let recent = self.config.recent();
        let Some(path) = recent.get(index) else { return };
        if path.is_dir() {
            let front = self.front_editor().map(|editor| editor.window.id());
            return match self.reusable(front).filter(|id| !self.holds_workspace(*id)) {
                Some(id) => {
                    self.show(id);
                    self.open_workspace_in(id, path);
                }
                None => self.open_workspace(event_loop, path, false),
            };
        }
        if path.exists() {
            let front = self.front_id();
            return self.open_from(event_loop, Opened::Recent, front, path);
        }
        let name = crate::files::display_name(path);
        self.show_recent(crate::recent::without(&recent, path));
        if let Some(id) = self.front_editor().map(|editor| editor.window.id()) {
            self.notice(id, Ask::notice(&format!("{name} is no longer there."), Some(&path.display().to_string())));
        }
    }

    fn open_path(&mut self, event_loop: &ActiveEventLoop, path: &Path, main: bool) {
        match path.is_dir() {
            true => self.open_workspace(event_loop, path, main),
            false => self.spawn(event_loop, Some(path), main),
        }
    }

    fn open_in_front(&mut self, event_loop: &ActiveEventLoop, path: &Path) {
        let front = self.front_editor().map(|editor| editor.window.id());
        self.open_in(event_loop, front, path);
    }

    fn reusable(&mut self, id: Option<WindowId>) -> Option<WindowId> {
        id.filter(|id| self.editor(*id).is_some_and(|editor| editor.loses_nothing_when_replaced()))
    }

    fn open_in(&mut self, event_loop: &ActiveEventLoop, id: Option<WindowId>, path: &Path) {
        match self.reusable(id) {
            Some(id) => {
                self.show(id);
                self.load(id, path);
            }
            None => self.spawn(event_loop, Some(path), false),
        }
    }

    fn notice(&mut self, id: WindowId, ask: Ask) {
        if self.prompts.contains_key(&id) {
            return;
        }
        let Some(editor) = self.editor(id) else { return };
        prompt::show(editor, ask);
        self.prompts.insert(id, Prompt::Notice);
    }

    fn refuse(&mut self, id: WindowId, why: &str) {
        self.notice(id, Ask::notice("Save failed", Some(why)));
    }

    fn settle(&mut self, id: WindowId, saved: Saved) -> bool {
        match saved {
            Saved::Written => {
                self.workspaces_changed();
                self.refresh_seeds(id);
                true
            }
            Saved::Held => false,
            Saved::Refused(why) => {
                self.refuse(id, &why);
                false
            }
        }
    }

    fn save_all(&mut self, ids: &[WindowId]) -> bool {
        for &id in ids {
            if !self.save_unsaved(id) {
                self.show(id);
                return false;
            }
        }
        true
    }

    fn quit(&mut self, event_loop: &ActiveEventLoop) {
        let discarding = std::mem::take(&mut self.discarding);
        let notes = self.notes_dir();
        if let Some(id) = self.editors.iter().find(|e| e.has_conflict()).map(|e| e.window.id()) {
            self.show(id);
            return;
        }
        let unsaved: Vec<WindowId> = self.editors.iter_mut().filter_map(|e| e.has_unsaved(&notes).then(|| e.window.id())).collect();
        let policy = match discarding {
            true => "discard".to_string(),
            false => self.config.unsaved_on_quit().to_string(),
        };
        if !unsaved.is_empty() {
            match policy.as_str() {
                "save" if !self.save_all(&unsaved) => return,
                "save" | "discard" => {}
                _ => {
                    self.ask(unsaved);
                    return;
                }
            }
        }
        for id in self.ids() {
            if !self.save_what_saves_itself(id) {
                self.show(id);
                return;
            }
        }
        self.close_workspaces();
        event_loop.exit();
    }

    fn ask(&mut self, unsaved: Vec<WindowId>) {
        let focused = self.focused;
        let held = self.held.clone();
        let shown = unsaved
            .iter()
            .copied()
            .find(|id| Some(*id) == focused)
            .or_else(|| unsaved.iter().copied().find(|id| !held.contains(id)))
            .unwrap_or(unsaved[0]);
        self.show(shown);
        let others = unsaved.len() - 1;
        let notes = self.notes_dir();
        let Some(editor) = self.editor(shown) else { return };
        let message = format!("{} has unsaved changes.", editor.unsaved_name(&notes));
        let ask = match others {
            0 => Ask {
                message,
                detail: None,
                buttons: ["Save and quit", "Quit without saving", "Cancel"].map(String::from).to_vec(),
            },
            n => Ask {
                message,
                detail: Some(match n {
                    1 => "1 other file has unsaved changes.".to_string(),
                    n => format!("{n} other files have unsaved changes."),
                }),
                buttons: vec![
                    "Save all and quit".to_string(),
                    format!("Save ({n})"),
                    "Review mode".to_string(),
                    "Quit without saving".to_string(),
                    "Cancel".to_string(),
                ],
            },
        };
        prompt::show(editor, ask);
        self.prompts.insert(shown, Prompt::Unsaved { shown, unsaved });
    }

    fn answer(&mut self, event_loop: &ActiveEventLoop, id: WindowId, choice: usize) {
        let Some(asked) = self.prompts.remove(&id) else { return };
        match asked {
            Prompt::Notice => {}
            Prompt::Pane => self.answer_about_pane(event_loop, id, choice),
            Prompt::Discard(id) if choice == 0 => self.leave_review(event_loop, id),
            Prompt::Discard(_) => {}
            Prompt::Unsaved { shown, unsaved } => {
                let others: Vec<WindowId> = unsaved.iter().copied().filter(|w| *w != shown).collect();
                match (others.is_empty(), choice) {
                    (true, 0) if self.save_all(&[shown]) => self.quit(event_loop),
                    (true, 1) | (false, 3) => {
                        self.discarding = true;
                        self.quit(event_loop);
                    }
                    (false, 0) if self.save_all(&unsaved) => self.quit(event_loop),
                    (false, 1) if self.save_all(&[shown]) => {
                        let notes = self.notes_dir();
                        let remaining: Vec<WindowId> =
                            others.into_iter().filter(|w| self.editor(*w).is_some_and(|e| e.has_unsaved(&notes))).collect();
                        let Some(&next) = remaining.first() else {
                            self.quit(event_loop);
                            return;
                        };
                        if !self.save_what_saves_itself(shown) {
                            return;
                        }
                        self.show(next);
                        self.remove(shown);
                        self.ask(remaining);
                    }
                    (false, 2) => self.start_review(unsaved, shown),
                    _ => {}
                }
            }
        }
    }

    fn close_requested(&mut self, event_loop: &ActiveEventLoop, id: WindowId) {
        let notes = self.notes_dir();
        let Some(editor) = self.editor(id) else { return };
        if editor.has_conflict() {
            editor.close_after_resolving = true;
            editor.window.focus_window();
            return;
        }
        if editor.has_unsaved(&notes) {
            self.hold(event_loop, id);
            return;
        }
        match editor.save_on_close(&notes) {
            Saved::Written if !self.settle_pane(id) => {}
            Saved::Written => {
                self.remove(id);
                self.quit_when_nothing_shows(event_loop);
            }
            Saved::Held => {
                if let Some(editor) = self.editor(id) {
                    editor.close_after_resolving = editor.has_conflict();
                }
            }
            Saved::Refused(why) => self.refuse(id, &why),
        }
    }

    fn quit_when_nothing_shows(&mut self, event_loop: &ActiveEventLoop) {
        let browser = self.browser.as_ref().is_some_and(|b| b.visible);
        if !browser && self.editors.iter().all(|e| e.held) {
            self.quit(event_loop);
        }
    }

    fn remove(&mut self, id: WindowId) {
        self.close_workspace(id);
        self.editors.retain(|e| e.window.id() != id);
        self.held.retain(|w| *w != id);
        self.review.windows.retain(|w| *w != id);
        self.review.saved.remove(&id);
        self.prompts.remove(&id);
        if self.front == Some(id) {
            self.front = self.editors.iter().find(|e| !e.held).map(|e| e.window.id());
        }
        self.refresh_held();
    }

    fn hold(&mut self, event_loop: &ActiveEventLoop, id: WindowId) {
        let Some(editor) = self.editor(id) else { return };
        hide(editor);
        if !self.held.contains(&id) {
            self.held.push(id);
        }
        if self.review.windows.contains(&id) {
            self.review.windows.retain(|w| *w != id);
            self.review.index = self.review.index.min(self.review.windows.len().saturating_sub(1));
            self.show_review();
        }
        self.refresh_held();
        self.quit_when_nothing_shows(event_loop);
    }

    fn show(&mut self, id: WindowId) {
        self.held.retain(|w| *w != id);
        if let Some(editor) = self.editor(id) {
            show(editor);
        }
        self.front = Some(id);
        self.refresh_held();
    }

    fn reopen(&mut self, index: usize) {
        if let Some(&id) = self.held.get(index) {
            self.show(id);
        }
    }

    fn refresh_held(&mut self) {
        let held = self.held.clone();
        let docket = Docket {
            unsaved: held.iter().filter_map(|id| self.editors.iter().find(|e| e.window.id() == *id)).map(|e| e.name()).collect(),
            saved: self.saved_in_workspaces().iter().map(|path| crate::files::display_name(path)).collect(),
        };
        for editor in self.editors.iter_mut().filter(|e| !e.held) {
            #[cfg(target_os = "macos")]
            editor.title.set_held(&docket);
            #[cfg(not(target_os = "macos"))]
            editor.viewport.edit().set_held(docket.clone());
        }
    }

    fn open_saved(&mut self, event_loop: &ActiveEventLoop, index: usize) {
        if let Some(path) = self.saved_in_workspaces().get(index).cloned() {
            self.open_in_front(event_loop, &path);
        }
    }

    fn start_review(&mut self, unsaved: Vec<WindowId>, shown: WindowId) {
        let frame = self.editor(shown).map(|e| (e.window.outer_position().unwrap_or_default(), e.window.inner_size()));
        self.review = Reviewing {
            index: unsaved.iter().position(|w| *w == shown).unwrap_or(0),
            windows: unsaved,
            saved: HashSet::new(),
            frame,
        };
        let reviewed = self.review.windows.clone();
        self.held.retain(|w| !reviewed.contains(w));
        self.show_review();
        self.refresh_held();
    }

    fn show_review(&mut self) {
        let Some(&current) = self.review.windows.get(self.review.index) else { return };
        let count = self.review.windows.len();
        let frame = self.review.frame;
        for (position, id) in self.review.windows.clone().into_iter().enumerate() {
            let saved = self.review.saved.contains(&id);
            let Some(editor) = self.editor(id) else { continue };
            editor.viewport.edit().set_review(Some(Review { position, count, saved }));
            if id == current {
                if let Some((at, size)) = frame {
                    editor.window.set_outer_position(at);
                    let _ = editor.window.request_inner_size(size);
                }
                show(editor);
            } else {
                hide(editor);
            }
        }
        self.front = Some(current);
    }

    fn review_step(&mut self, event_loop: &ActiveEventLoop, id: WindowId, step: ReviewStep) {
        if !self.review.windows.contains(&id) {
            return;
        }
        let notes = self.notes_dir();
        match step {
            ReviewStep::Previous => {
                self.review.index = self.review.index.saturating_sub(1);
                self.show_review();
            }
            ReviewStep::Next => {
                self.review.index = (self.review.index + 1).min(self.review.windows.len() - 1);
                self.show_review();
            }
            ReviewStep::Save => {
                if self.save_unsaved(id) {
                    self.review.saved.insert(id);
                    self.show_review();
                }
            }
            ReviewStep::Close => {
                if self.editor(id).is_some_and(|e| e.has_unsaved(&notes)) {
                    self.review.saved.remove(&id);
                    self.show_review();
                    return;
                }
                self.leave_review(event_loop, id);
            }
            ReviewStep::Discard => {
                let Some(editor) = self.editor(id) else { return };
                let ask = Ask {
                    message: format!("Discard the changes to {}?", editor.unsaved_name(&notes)),
                    detail: None,
                    buttons: vec!["Okay".to_string(), "Cancel".to_string()],
                };
                prompt::show(editor, ask);
                self.prompts.insert(id, Prompt::Discard(id));
            }
        }
    }

    fn leave_review(&mut self, event_loop: &ActiveEventLoop, id: WindowId) {
        if !self.save_what_saves_itself(id) {
            return;
        }
        self.review.windows.retain(|w| *w != id);
        self.review.saved.remove(&id);
        if self.review.windows.is_empty() {
            self.remove(id);
            self.discarding = true;
            self.quit(event_loop);
            return;
        }
        self.review.index = self.review.index.min(self.review.windows.len() - 1);
        self.show_review();
        self.remove(id);
    }

    fn edited(&mut self) {
        let notes = self.notes_dir();
        for id in self.review.saved.clone() {
            if self.editor(id).is_some_and(|e| e.has_unsaved(&notes)) {
                self.review.saved.remove(&id);
                self.show_review();
            }
        }
        self.show_marks();
    }

    fn apply_theme(&mut self) {
        let mode = self.config.theme_mode().to_string();
        let dark = match mode.as_str() {
            "dark" => true,
            "light" => false,
            _ => self.editors.first().and_then(|e| e.window.theme()).is_none_or(|theme| theme == Theme::Dark),
        };
        acord_viewport::set_palette_theme(if dark { "kicad" } else { "latte" });
        #[cfg(target_os = "macos")]
        crate::macos::window::appearance(&mode);
        for editor in &mut self.editors {
            #[cfg(target_os = "macos")]
            crate::macos::window::background(&editor.window);
            editor.viewport.redraw();
        }
        if let Some(browser) = &mut self.browser {
            #[cfg(target_os = "macos")]
            crate::macos::window::background(&browser.window);
            browser.handle.redraw();
        }
    }

    fn apply_settings(&mut self) {
        let config = &self.config;
        for editor in &mut self.editors {
            editor.apply(config);
        }
    }

    fn toggle_browser(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(browser) = &mut self.browser {
            browser.visible = !browser.visible;
            browser.window.set_visible(browser.visible);
            if browser.visible {
                browser.handle.refresh();
                browser.window.focus_window();
            }
            return;
        }
        let window = match event_loop.create_window(browser_attributes()) {
            Ok(window) => Arc::new(window),
            Err(_) => return,
        };
        #[cfg(target_os = "macos")]
        crate::macos::window::configure_browser(&window);
        let scale = window.scale_factor() as f32;
        let size = window.inner_size().to_logical::<f32>(scale as f64);
        let notes = self.notes_dir();
        let _ = std::fs::create_dir_all(&notes);
        let Some(handle) = BrowserHandle::new(window.clone(), size.width, size.height, scale, notes) else { return };
        #[cfg(target_os = "macos")]
        crate::macos::keys::browser_window(&window);
        self.browser = Some(Browser { window, handle, scale, modifiers: ModifiersState::empty(), visible: true });
    }

    fn hide_browser(&mut self) {
        if let Some(browser) = &mut self.browser {
            browser.visible = false;
            browser.window.set_visible(false);
        }
    }

    fn act(&mut self, event_loop: &ActiveEventLoop, action: Action) {
        let notes = self.notes_dir();
        match action {
            Action::NewWindow if self.browser_focused() => self.browse(BrowserMessage::NewDocument),
            Action::NewWindow => self.spawn(event_loop, None, false),
            Action::ToggleBrowser => self.toggle_browser(event_loop),
            Action::Quit => self.quit(event_loop),
            Action::Save if let Some(id) = self.diff_focused() => self.hand_over(event_loop, id, true),
            Action::OpenStorage => opener::reveal(&notes),
            Action::OpenLib => self.open_lib(event_loop),
            Action::Open => self.ask_open(),
            Action::OpenFolder => self.ask_open_folder(),
            Action::OpenRecent(index) => self.open_recent(event_loop, index),
            Action::ClearRecent => self.show_recent(Vec::new()),
            Action::AutoPair(bit) => {
                let flags = self.config.auto_pair_flags() ^ bit;
                self.config.set("autoPairFlags", &flags.to_string());
                acord_viewport::editor::auto_pair::set_flags(flags);
                self.editors.iter_mut().for_each(|e| e.viewport.redraw());
            }
            Action::ZoomIn if self.browser_focused() => self.browse(BrowserMessage::ScaleUp),
            Action::ZoomOut if self.browser_focused() => self.browse(BrowserMessage::ScaleDown),
            Action::ZoomReset if self.browser_focused() => self.browse(BrowserMessage::ScaleReset),
            Action::Settings => {
                let config = &self.config;
                let Some(editor) = self.editors.iter_mut().find(|e| Some(e.window.id()) == self.front && !e.held) else { return };
                editor.apply(config);
                let state = editor.viewport.edit();
                state.settings_open = !state.settings_open;
            }
            _ => {
                let Some(editor) = self.front_editor() else { return };
                let id = editor.window.id();
                match action {
                    Action::NewNote => {
                        let saved = editor.new_note(&notes);
                        self.settle(id, saved);
                    }
                    Action::Save if editor.viewport.typing_in_docked() => {
                        self.save_pane(id, Over::OnlyWhatWasRead);
                    }
                    Action::Save => {
                        let saved = editor.save(&notes);
                        self.settle(id, saved);
                    }
                    Action::SaveAs => self.ask_save_as(id),
                    Action::Print => self.print(id),
                    other => {
                        if let Some(message) = message_for(other) {
                            editor.viewport.update(message);
                        }
                    }
                }
            }
        }
    }

    fn browse(&mut self, message: BrowserMessage) {
        if let Some(browser) = &mut self.browser {
            browser.handle.update(message);
        }
    }

    fn shell_action(&mut self, event_loop: &ActiveEventLoop, id: WindowId, action: ShellAction) {
        match action {
            ShellAction::NewNote => self.act(event_loop, Action::NewNote),
            ShellAction::NewWindow => self.act(event_loop, Action::NewWindow),
            ShellAction::Open => self.act(event_loop, Action::Open),
            ShellAction::OpenPath(path) => self.open_from(event_loop, Opened::Sidebar, Some(id), &path),
            ShellAction::OpenLib => self.act(event_loop, Action::OpenLib),
            ShellAction::SaveDocked => {
                self.save_pane(id, Over::OnlyWhatWasRead);
            }
            ShellAction::CloseDocked => self.close_pane(id),
            ShellAction::Save => self.act(event_loop, Action::Save),
            ShellAction::SaveAs => self.act(event_loop, Action::SaveAs),
            ShellAction::Print => self.act(event_loop, Action::Print),
            ShellAction::Quit => self.quit(event_loop),
            ShellAction::Settings => {}
            ShellAction::ToggleBrowser => self.toggle_browser(event_loop),
            ShellAction::SetThemeMode(mode) => {
                self.config.set("themeMode", &mode);
                self.apply_settings();
                self.apply_theme();
            }
            ShellAction::SetLineIndicator(mode) => {
                self.config.set("lineIndicatorMode", &mode);
                self.apply_settings();
            }
            ShellAction::SetGutterRainbow(on) => {
                self.config.set("gutterRainbow", if on { "true" } else { "false" });
                self.apply_settings();
            }
            ShellAction::SetUnsavedOnQuit(policy) => {
                self.config.set("unsavedOnQuit", &policy);
                self.apply_settings();
            }
            ShellAction::SetSidePane(side) => {
                self.config.set("sidePane", &side);
                self.apply_settings();
            }
            ShellAction::SetViewShows(shows) => {
                self.config.set("viewShows", &shows);
                self.apply_settings();
            }
            ShellAction::SetFindHighlight(tint) => {
                self.config.set("findHighlight", tint.name());
                self.apply_settings();
            }
            ShellAction::SetSearchHighlight(tint) => {
                self.config.set("searchHighlight", tint.name());
                self.apply_settings();
            }
            ShellAction::SetEscapeReachesLive(on) => {
                self.config.set("escapeReachesLive", if on { "true" } else { "false" });
                self.apply_settings();
            }
            ShellAction::SetOpenIn(opened, place) => {
                self.config.set(opened.key(), place.name());
                self.apply_settings();
            }
            ShellAction::SetTestsInline(on) => {
                self.config.set("saplingTestsInline", if on { "true" } else { "false" });
                self.apply_settings();
            }
            ShellAction::SetMacrosWaitForEnter(on) => {
                self.config.set("macrosWaitForEnter", if on { "true" } else { "false" });
                self.apply_settings();
            }
            ShellAction::PickAutoSaveDir => self.ask_auto_save_dir(id),
            ShellAction::EditAssociations => match acord_setup::associations::ensure() {
                Ok(note) => self.open_path(event_loop, &note, false),
                Err(why) => self.notice(id, Ask::notice("The associations note could not be opened", Some(&why))),
            },
            #[cfg(target_os = "macos")]
            ShellAction::ApplyAssociations => {
                if let Err(why) = acord_setup::associations::read().and_then(|extensions| crate::macos::associations::apply(id, extensions)) {
                    self.notice(id, Ask::notice("Associations were not applied", Some(&why)));
                }
            }
            ShellAction::Resolved { choice, conflicted } => {
                let notes = self.notes_dir();
                let Some(editor) = self.editor(id) else { return };
                if editor.resolve(choice, conflicted, &notes) {
                    self.close_requested(event_loop, id);
                }
            }
            ShellAction::Review(step) => self.review_step(event_loop, id, step),
            ShellAction::Answered(choice) => {
                if let Some(editor) = self.editor(id) {
                    editor.viewport.edit().set_ask(None);
                }
                self.answer(event_loop, id, choice);
            }
            ShellAction::Reopen(index) => self.reopen(index),
            ShellAction::OpenSaved(index) => self.open_saved(event_loop, index),
            ShellAction::Revert(path) => self.revert(id, &path),
            ShellAction::ShowChanges(path) => self.show_changes(event_loop, id, &path),
            ShellAction::OpenTest { path, line } => self.open_test(event_loop, id, &path, line),
            ShellAction::AddSeed { line } => self.add_seed(event_loop, id, line),
        }
    }

    fn tick(&mut self) {
        for editor in &mut self.editors {
            editor.autosave_docked();
            if let Some(check) = editor.tick() {
                crate::disk::spawn(check, self.proxy.clone());
            }
        }
        self.edited();
        if let Some(browser) = &self.browser
            && browser.visible
            && browser.handle.wants_frame()
        {
            browser.window.request_redraw();
        }
    }

    fn editor_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        match &event {
            WindowEvent::CloseRequested => return self.close_requested(event_loop, id),
            WindowEvent::Focused(true) => {
                self.front = Some(id);
                self.focused = Some(id);
                self.workspaces_changed();
            }
            WindowEvent::ThemeChanged(_) => self.apply_theme(),
            WindowEvent::RedrawRequested => {
                let Some(editor) = self.editor(id) else { return };
                editor.viewport.render();
                if let Some(action) = editor.viewport.edit().take_pending_shell_action() {
                    self.shell_action(event_loop, id, action);
                }
                return;
            }
            WindowEvent::KeyboardInput { event: key, .. } if key.state == ElementState::Pressed => {
                #[cfg(any(target_os = "windows", target_os = "linux"))]
                if let Some(action) = self.editor(id).filter(|e| !e.viewport.typing_to_panel()).and_then(|e| crate::keys::shortcut(e.modifiers, &key.logical_key)) {
                    return self.act(event_loop, action);
                }
            }
            _ => {}
        }
        let Some(editor) = self.editor(id) else { return };
        match &event {
            WindowEvent::Resized(size) => {
                let logical = size.to_logical::<f32>(editor.scale as f64);
                editor.viewport.resize(logical.width, logical.height, editor.scale);
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                editor.scale = *scale_factor as f32;
                let logical = editor.window.inner_size().to_logical::<f32>(*scale_factor);
                editor.viewport.resize(logical.width, logical.height, editor.scale);
            }
            WindowEvent::ModifiersChanged(modifiers) => editor.modifiers = modifiers.state(),
            #[cfg(target_os = "ios")]
            WindowEvent::Touch(touch) if touch.phase == winit::event::TouchPhase::Started => editor.window.set_ime_allowed(true),
            _ => {}
        }
        for converted in acord_viewport::input::events(&event, editor.scale, editor.modifiers) {
            editor.viewport.push(converted);
        }
    }

    fn browser_event(&mut self, event_loop: &ActiveEventLoop, event: WindowEvent) {
        if let WindowEvent::Focused(true) = event {
            self.focused = self.browser.as_ref().map(|b| b.window.id());
        }
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        if let WindowEvent::KeyboardInput { event: key, .. } = &event
            && key.state == ElementState::Pressed
            && let Some(action) = self.browser.as_ref().and_then(|b| crate::keys::shortcut(b.modifiers, &key.logical_key))
        {
            return self.act(event_loop, action);
        }
        let Some(browser) = &mut self.browser else { return };
        match &event {
            WindowEvent::CloseRequested => return self.hide_browser(),
            WindowEvent::Resized(size) => {
                let logical = size.to_logical::<f32>(browser.scale as f64);
                browser.handle.resize(logical.width, logical.height, browser.scale);
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                browser.scale = *scale_factor as f32;
                let logical = browser.window.inner_size().to_logical::<f32>(*scale_factor);
                browser.handle.resize(logical.width, logical.height, browser.scale);
            }
            WindowEvent::RedrawRequested => {
                browser.handle.render();
                let opened = browser.handle.take_pending_open();
                let moved = browser.handle.take_moved();
                let notes = self.notes_dir();
                for (from, to) in moved {
                    for editor in &mut self.editors {
                        editor.follow_move(&from, &to, &notes);
                        editor.docked_follows(&from, &to, &notes);
                    }
                }
                if let Some(path) = opened {
                    self.hide_browser();
                    let front = self.front_id();
                    self.open_from(event_loop, Opened::Browser, front, &path);
                }
                return;
            }
            WindowEvent::ModifiersChanged(modifiers) => browser.modifiers = modifiers.state(),
            _ => {}
        }
        for converted in acord_viewport::input::events(&event, browser.scale, browser.modifiers) {
            browser.handle.push(converted);
        }
        if browser.handle.wants_frame() {
            browser.window.request_redraw();
        }
    }
}

#[cfg(not(target_os = "ios"))]
impl App {
    fn parent(&self) -> Option<Arc<Window>> {
        self.editors.iter().find(|e| Some(e.window.id()) == self.front && !e.held).map(|e| e.window.clone())
    }

    fn ask_open(&mut self) {
        let mut dialog = rfd::AsyncFileDialog::new();
        if let Some(parent) = self.parent() {
            dialog = dialog.set_parent(&*parent);
        }
        self.dialogs.ask(Asked::Open, dialog.pick_file());
    }

    fn ask_open_folder(&mut self) {
        let mut dialog = rfd::AsyncFileDialog::new();
        if let Some(parent) = self.parent() {
            dialog = dialog.set_parent(&*parent);
        }
        self.dialogs.ask(Asked::OpenFolder, dialog.pick_folder());
    }

    fn ask_save_as(&mut self, id: WindowId) {
        let notes = self.notes_dir();
        let Some(editor) = self.editor(id) else { return };
        let directory = editor.file.as_deref().and_then(Path::parent).map(Path::to_path_buf).unwrap_or(notes);
        let dialog = rfd::AsyncFileDialog::new()
            .set_directory(directory)
            .set_file_name(editor.suggested_name())
            .set_parent(&*editor.window);
        self.dialogs.ask(Asked::SaveAs(id), dialog.save_file());
    }

    fn print(&mut self, id: WindowId) {
        let Some(editor) = self.editor(id) else { return };
        let (title, pdf) = editor.pdf();
        if pdf.is_empty() {
            return self.notice(id, Ask::notice("Print failed", Some("Could not render this document to PDF.")));
        }
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Print to PDF")
            .add_filter("PDF", &["pdf"])
            .set_file_name(format!("{title}.pdf"))
            .set_parent(&*editor.window);
        self.dialogs.ask(Asked::Print(id, Arc::new(pdf)), dialog.save_file());
    }

    fn ask_auto_save_dir(&mut self, id: WindowId) {
        let notes = self.notes_dir();
        let Some(editor) = self.editor(id) else { return };
        let dialog = rfd::AsyncFileDialog::new().set_directory(notes).set_parent(&*editor.window);
        self.dialogs.ask(Asked::AutoSaveDir, dialog.pick_folder());
    }

    fn picked(&mut self, event_loop: &ActiveEventLoop) {
        for (asked, path) in self.dialogs.answered() {
            let Some(path) = path else { continue };
            match asked {
                Asked::Open => {
                    let front = self.front_id();
                    self.open_from(event_loop, Opened::Menu, front, &path);
                }
                Asked::OpenFolder => self.open_workspace(event_loop, &path, false),
                Asked::SaveAs(id) => {
                    self.remember(&path);
                    let notes = self.notes_dir();
                    let Some(editor) = self.editor(id) else { continue };
                    let saved = editor.save_as(&path, &notes);
                    if self.settle(id, saved) {
                        self.note_recent(&path);
                    }
                }
                Asked::Print(id, pdf) => match std::fs::write(&path, pdf.as_slice()) {
                    Ok(()) => opener::open(&path),
                    Err(why) => self.notice(id, Ask::notice("Print failed", Some(&why.to_string()))),
                },
                Asked::AutoSaveDir => {
                    self.config.set(acord_setup::record::NOTES_SETTING, &path.to_string_lossy());
                    self.apply_settings();
                }
            }
        }
    }
}

#[cfg(target_os = "ios")]
impl App {
    fn ask_open(&mut self) {
        let proxy = self.proxy.clone();
        if let Some(editor) = self.front_editor() {
            crate::ios::pick(&editor.window, proxy);
        }
    }

    fn ask_save_as(&mut self, id: WindowId) {
        let Some(editor) = self.editor(id) else { return };
        let name = editor.suggested_name();
        let text = editor.text();
        crate::ios::export(&editor.window, &name, text.as_bytes());
    }

    fn print(&mut self, id: WindowId) {
        let Some(editor) = self.editor(id) else { return };
        let (title, pdf) = editor.pdf();
        if !pdf.is_empty() {
            crate::ios::export(&editor.window, &format!("{title}.pdf"), &pdf);
        }
    }

    fn ask_auto_save_dir(&mut self, _id: WindowId) {}

    fn ask_open_folder(&mut self) {}

    fn picked(&mut self, _event_loop: &ActiveEventLoop) {}
}

fn message_for(action: Action) -> Option<Message> {
    Some(match action {
        Action::Bold => Message::ToggleBold,
        Action::Italic => Message::ToggleItalic,
        Action::InsertTable => Message::InsertTable,
        Action::ClearStyle => Message::ClearStyle,
        Action::SmartEval => Message::SmartEval,
        Action::Live => Message::SetRenderMode(RenderMode::Live),
        Action::Editor => Message::SetRenderMode(RenderMode::Editor),
        Action::View => Message::SetRenderMode(RenderMode::View),
        Action::Free => Message::SetLayoutMode(LayoutMode::Free),
        Action::Relative => Message::SetLayoutMode(LayoutMode::Relative),
        Action::Anchored => Message::SetLayoutMode(LayoutMode::Anchored),
        Action::Snapping => Message::ToggleSnapping,
        Action::ZoomIn => Message::ZoomIn,
        Action::ZoomOut => Message::ZoomOut,
        Action::ZoomReset => Message::ZoomReset,
        _ => return None,
    })
}

fn hide(editor: &mut Editor) {
    editor.held = true;
    editor.window.set_visible(false);
    #[cfg(target_os = "macos")]
    crate::macos::window::listed(&editor.window, false);
}

fn show(editor: &mut Editor) {
    editor.held = false;
    editor.window.set_visible(true);
    editor.window.focus_window();
    #[cfg(target_os = "macos")]
    crate::macos::window::listed(&editor.window, true);
}

fn editor_attributes() -> WindowAttributes {
    let attributes = WindowAttributes::default().with_title("Acord").with_inner_size(LogicalSize::new(1200.0, 800.0));
    #[cfg(target_os = "macos")]
    let attributes = {
        use winit::platform::macos::WindowAttributesExtMacOS;
        attributes.with_titlebar_transparent(true).with_title_hidden(true).with_fullsize_content_view(true)
    };
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    let attributes = attributes.with_window_icon(icon::load());
    attributes
}

fn browser_attributes() -> WindowAttributes {
    let title = if cfg!(target_os = "macos") { "Documents" } else { "Documents - Acord" };
    let attributes = WindowAttributes::default().with_title(title).with_inner_size(LogicalSize::new(900.0, 650.0));
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    let attributes = attributes.with_window_icon(icon::load());
    attributes
}

fn launch_files() -> Vec<PathBuf> {
    let named = std::env::args_os().skip(1).map(PathBuf::from).filter(|path| path.is_file() || path.is_dir());
    #[cfg(target_os = "macos")]
    let named = named.chain(crate::macos::launch_files());
    let mut files: Vec<PathBuf> = Vec::new();
    for path in named.map(|path| std::fs::canonicalize(&path).unwrap_or(path)) {
        if !files.contains(&path) {
            files.push(path);
        }
    }
    files
}

impl ApplicationHandler<Wake> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.started {
            return;
        }
        self.started = true;
        #[cfg(target_os = "macos")]
        crate::macos::launched(&self.config);
        acord_viewport::editor::auto_pair::set_flags(self.config.auto_pair_flags());
        let separated = acord_viewport::companion::separate(&self.notes_dir());
        let opening = launch_files();
        match opening.first() {
            Some(first) => self.open_path(event_loop, first, true),
            None => self.spawn(event_loop, None, true),
        }
        for path in opening.iter().skip(1) {
            self.open_path(event_loop, path, false);
        }
        self.apply_theme();
        if let (Err(why), Some(&shown)) = (separated, self.ids().first()) {
            self.notice(shown, Ask::notice("Some notes could not be converted", Some(&why)));
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, wake: Wake) {
        match wake {
            Wake::Menu(action) => self.act(event_loop, action),
            Wake::Opened(paths) => {
                for path in paths {
                    let front = self.front_id();
                    self.open_from(event_loop, Opened::Apps, front, &path);
                }
            }
            Wake::Reopen(index) => self.reopen(index),
            Wake::OpenSaved(index) => self.open_saved(event_loop, index),
            Wake::Git(window, marks) => self.git_answered(window, marks),
            Wake::Answer(id, choice) => self.answer(event_loop, id, choice),
            Wake::Dialog => self.picked(event_loop),
            Wake::Disk(checked) => {
                if let Some(editor) = self.editor(checked.window) {
                    editor.checked(checked);
                }
            }
            Wake::Output => {}
            Wake::Compiled(id) => {
                if let Some(editor) = self.editor(id) {
                    editor.viewport.edit().compiled_arrived();
                    if let Some(docked) = editor.viewport.docked() {
                        docked.state.compiled_arrived();
                    }
                    editor.window.request_redraw();
                }
            }
            #[cfg(target_os = "macos")]
            Wake::Associated(id, applied) => {
                let ask = match applied {
                    Ok(count) => Ask::notice(&format!("Acord now opens {count} file extensions."), None),
                    Err(why) => Ask::notice("Some associations were not applied", Some(&why)),
                };
                self.notice(id, ask);
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if self.is_diff(id) {
            return self.diff_event(event_loop, id, event);
        }
        match self.browser.as_ref().is_some_and(|b| b.window.id() == id) {
            true => self.browser_event(event_loop, event),
            false => self.editor_event(event_loop, id, event),
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        if now >= self.next_tick {
            self.next_tick = now + TICK;
            self.tick();
        }
        for editor in self.editors.iter().filter(|e| !e.held && e.viewport.wants_frame()) {
            editor.window.request_redraw();
        }
        self.redraw_diffs();
        #[cfg(target_os = "macos")]
        if let Some(editor) = self.editors.iter().find(|e| Some(e.window.id()) == self.front) {
            crate::macos::menu::reflect(editor.viewport.state(), self.config.auto_pair_flags());
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(self.next_tick));
    }
}

#[cfg(not(target_os = "ios"))]
mod opener {
    use std::path::Path;

    #[cfg(target_os = "macos")]
    pub fn open(path: &Path) {
        crate::macos::window::open(path);
    }

    #[cfg(target_os = "macos")]
    pub fn reveal(path: &Path) {
        crate::macos::window::open(path);
    }

    #[cfg(not(target_os = "macos"))]
    pub fn open(_path: &Path) {}

    #[cfg(not(target_os = "macos"))]
    pub fn reveal(_path: &Path) {}
}

#[cfg(target_os = "ios")]
mod opener {
    pub fn reveal(_path: &std::path::Path) {}
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
mod icon {
    pub fn load() -> Option<winit::window::Icon> {
        let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
        let bytes = std::fs::read(exe_dir.join("icon.png")).ok()?;
        let image = image::load_from_memory(&bytes).ok()?.into_rgba8();
        let (width, height) = image.dimensions();
        winit::window::Icon::from_rgba(image.into_raw(), width, height).ok()
    }
}
