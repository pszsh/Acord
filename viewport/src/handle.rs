use iced_runtime::user_interface::{self, UserInterface};
use iced_wgpu::core::renderer::Style;
use iced_wgpu::core::time::Instant;
use iced_wgpu::core::{clipboard, keyboard, mouse, window, Color, Element, Event, Pixels, Point, Size, Theme};

use acord_core::encoding::Layout;

use crate::dock::{panel_header, Dock, Pane, Place, Side};
use crate::file_tree::{FileTree, FileTreeMessage};
use crate::editor::{EditorState, Message, RenderMode, ShellAction};
use crate::gpu::Gpu;
use crate::macros::{Fed, Macro, Macros};
use crate::palette;
use crate::table_block::TableMessage;
#[cfg(not(target_os = "ios"))]
use crate::terminal::{keys::Typed, Terminal, TerminalMessage, TerminalView};

pub type Waker = std::sync::Arc<dyn Fn() + Send + Sync>;

const BOTTOM_SHARE: f32 = 0.35;
const SIDE_SHARE: f32 = 0.3;

#[derive(Debug, Clone)]
pub enum WindowMessage {
    Document(Message),
    #[cfg(not(target_os = "ios"))]
    Terminal(TerminalMessage),
    Files(FileTreeMessage),
    Share(Place, f32),
    Press(Pane),
    Close(Place),
    ToggleTerminal,
    ToggleFiles,
    Docked(Message),
}

pub struct DockedDocument {
    pub path: std::path::PathBuf,
    pub state: EditorState,
}

enum Panel {
    #[cfg(not(target_os = "ios"))]
    Terminal(Terminal),
    Files(FileTree),
    Document(Box<DockedDocument>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Held {
    Nothing,
    Document,
    Tool,
}

pub fn room(side: Held, bottom: Held) -> Option<Place> {
    match (side, bottom) {
        (Held::Document, _) => Some(Place::Side),
        (_, Held::Document) => Some(Place::Bottom),
        (Held::Nothing, _) => Some(Place::Side),
        (_, Held::Nothing) => Some(Place::Bottom),
        (Held::Tool, Held::Tool) => None,
    }
}

struct Panels {
    macros: Macros,
    side: Side,
    side_panel: Option<Panel>,
    bottom_panel: Option<Panel>,
    side_share: f32,
    bottom_share: f32,
    keyboard: Pane,
    waker: Waker,
}

impl Panels {
    fn new() -> Panels {
        Panels {
            macros: Macros::default(),
            side: Side::default(),
            side_panel: None,
            bottom_panel: None,
            side_share: SIDE_SHARE,
            bottom_share: BOTTOM_SHARE,
            keyboard: Pane::Document,
            waker: std::sync::Arc::new(|| {}),
        }
    }

    fn slot(&mut self, place: Place) -> &mut Option<Panel> {
        match place {
            Place::Side => &mut self.side_panel,
            Place::Bottom => &mut self.bottom_panel,
        }
    }

    fn holding(&self, place: Place) -> Option<&Panel> {
        match place {
            Place::Side => self.side_panel.as_ref(),
            Place::Bottom => self.bottom_panel.as_ref(),
        }
    }

    fn held(&self, place: Place) -> Held {
        match self.holding(place) {
            None => Held::Nothing,
            Some(Panel::Document(_)) => Held::Document,
            Some(_) => Held::Tool,
        }
    }

    fn occupied(&mut self) -> String {
        let name = self.document().and_then(|docked| docked.path.file_name()).map(|name| name.to_string_lossy().into_owned());
        format!("{} is open in that pane. Close it first.", name.unwrap_or_default())
    }

    #[cfg(not(target_os = "ios"))]
    fn terminal(&self) -> Option<(Place, &Terminal)> {
        [Place::Side, Place::Bottom].into_iter().find_map(|place| match self.holding(place) {
            Some(Panel::Terminal(terminal)) => Some((place, terminal)),
            _ => None,
        })
    }

    #[cfg(not(target_os = "ios"))]
    fn terminal_mut(&mut self) -> Option<&mut Terminal> {
        [&mut self.side_panel, &mut self.bottom_panel].into_iter().find_map(|slot| match slot {
            Some(Panel::Terminal(terminal)) => Some(terminal),
            _ => None,
        })
    }

    fn document(&mut self) -> Option<&mut DockedDocument> {
        [&mut self.side_panel, &mut self.bottom_panel].into_iter().find_map(|slot| match slot {
            Some(Panel::Document(docked)) => Some(&mut **docked),
            _ => None,
        })
    }

    fn document_evaluating(&self) -> bool {
        [&self.side_panel, &self.bottom_panel].into_iter().any(|slot| matches!(slot, Some(Panel::Document(docked)) if docked.state.has_pending_eval()))
    }

    fn typing_in_document(&self) -> Option<&EditorState> {
        let Pane::Docked(place) = self.keyboard else { return None };
        match self.holding(place) {
            Some(Panel::Document(docked)) => Some(&docked.state),
            _ => None,
        }
    }

    fn files(&mut self) -> Option<&mut FileTree> {
        match &mut self.side_panel {
            Some(Panel::Files(tree)) => Some(tree),
            _ => None,
        }
    }

    #[cfg(not(target_os = "ios"))]
    fn typing(&self) -> bool {
        self.terminal().is_some_and(|(place, _)| self.keyboard == Pane::Docked(place))
    }

    #[cfg(target_os = "ios")]
    fn typing(&self) -> bool {
        false
    }

    fn close(&mut self, place: Place) {
        *self.slot(place) = None;
        if self.keyboard == Pane::Docked(place) {
            self.keyboard = Pane::Document;
        }
    }

    fn run(&mut self, ran: Macro, folder: Option<&std::path::Path>) {
        match ran {
            Macro::Terminal(place) => self.open_terminal(place, folder),
            Macro::Files => self.open_files(folder),
            _ => unreachable!("the document runs every macro but the panels'"),
        }
    }

    fn start_in(&mut self, folder: Option<&std::path::Path>, what: &str) -> Option<std::path::PathBuf> {
        let found = folder.map(std::path::Path::to_path_buf).or_else(dirs::home_dir);
        if found.is_none() {
            self.macros.say(format!("The {what} needs a folder to start in, and this note has none."));
        }
        found
    }

    #[cfg(not(target_os = "ios"))]
    fn open_terminal(&mut self, place: Place, folder: Option<&std::path::Path>) {
        if self.held(place) == Held::Document {
            let said = self.occupied();
            self.macros.say(said);
            return;
        }
        let held = match self.terminal() {
            Some((at, _)) => self.slot(at).take(),
            None => {
                let Some(folder) = self.start_in(folder, "terminal") else { return };
                match Terminal::spawn(&folder, self.waker.clone()) {
                    Ok(terminal) => Some(Panel::Terminal(terminal)),
                    Err(why) => {
                        self.macros.say(format!("The terminal did not start: {why}"));
                        return;
                    }
                }
            }
        };
        *self.slot(place) = held;
        self.keyboard = Pane::Docked(place);
    }

    #[cfg(target_os = "ios")]
    fn open_terminal(&mut self, _place: Place, _folder: Option<&std::path::Path>) {
        self.macros.say(String::from("There is no terminal on iOS."));
    }

    fn open_files(&mut self, folder: Option<&std::path::Path>) {
        if self.files().is_some() {
            return;
        }
        let Some(root) = self.start_in(folder, "file tree") else { return };
        if let Err(why) = self.place_tree(root) {
            self.macros.say(format!("The file tree did not open: {why}"));
        }
    }

    fn place_tree(&mut self, root: std::path::PathBuf) -> std::io::Result<()> {
        if self.files().is_some_and(|tree| tree.root() == root) {
            return Ok(());
        }
        if self.held(Place::Bottom) == Held::Document && self.side_panel.is_some() && self.files().is_none() {
            return Err(std::io::Error::other(self.occupied()));
        }
        let tree = FileTree::new(root)?;
        if self.files().is_some() {
            self.side_panel = Some(Panel::Files(tree));
            return Ok(());
        }
        let side = self.side_panel.replace(Panel::Files(tree));
        if side.is_some() {
            self.bottom_panel = side;
            if self.keyboard == Pane::Docked(Place::Side) {
                self.keyboard = Pane::Docked(Place::Bottom);
            }
        }
        Ok(())
    }

    fn files_message(&mut self, message: FileTreeMessage) -> Option<ShellAction> {
        match message {
            FileTreeMessage::Open(path) => Some(ShellAction::OpenPath(path)),
            FileTreeMessage::Menu(path) => {
                if let Some(tree) = self.files() {
                    tree.menu_for(path);
                }
                None
            }
            FileTreeMessage::Revert(path) => {
                self.files().map(FileTree::close_menu);
                Some(ShellAction::Revert(path))
            }
            FileTreeMessage::ShowChanges(path) => {
                self.files().map(FileTree::close_menu);
                Some(ShellAction::ShowChanges(path))
            }
            FileTreeMessage::Toggle(folder) => {
                let toggled = self.files().map(|tree| tree.toggle(&folder));
                if let Some(Err(why)) = toggled {
                    self.macros.say(format!("{} could not be read: {why}", folder.display()));
                }
                None
            }
        }
    }

    fn panel_view<'a>(&'a self, place: Place, #[cfg_attr(target_os = "ios", allow(unused_variables))] state: &'a EditorState) -> Option<(f32, Element<'a, WindowMessage, Theme, iced_wgpu::Renderer>)> {
        let panel = self.holding(place)?;
        let (title, content): (String, Element<'a, WindowMessage, Theme, iced_wgpu::Renderer>) = match panel {
            #[cfg(not(target_os = "ios"))]
            Panel::Terminal(terminal) => {
                let view = TerminalView::new(terminal, state.font_size, self.keyboard == Pane::Docked(place), 0.0);
                (String::from("Terminal"), Element::from(view).map(WindowMessage::Terminal))
            }
            Panel::Files(tree) => {
                let name = tree.root().file_name().map(|name| name.to_string_lossy().into_owned());
                (name.unwrap_or_else(|| tree.root().display().to_string()), tree.view().map(WindowMessage::Files))
            }
            Panel::Document(docked) => {
                let name = docked.path.file_name().map(|name| name.to_string_lossy().into_owned());
                (name.unwrap_or_else(|| docked.path.display().to_string()), docked.state.document_view().map(WindowMessage::Docked))
            }
        };
        let (share, top) = match place {
            Place::Side => (self.side_share, crate::editor::TITLE_BAR_H),
            Place::Bottom => (self.bottom_share, 0.0),
        };
        let header = panel_header(title, top, WindowMessage::Close(place));
        Some((share, iced_widget::column![header, content].into()))
    }

    fn view<'a>(&'a self, state: &'a EditorState) -> Element<'a, WindowMessage, Theme, iced_wgpu::Renderer> {
        let document = state.document_view().map(WindowMessage::Document);
        let side = self.panel_view(Place::Side, state);
        let bottom = self.panel_view(Place::Bottom, state);
        let docked: Element<'a, WindowMessage, Theme, iced_wgpu::Renderer> = Dock::new(document, self.side, side, bottom, WindowMessage::Share, WindowMessage::Press).into();
        let middle = iced_widget::column![iced_widget::container(docked).height(iced_wgpu::core::Length::Fill), self.macro_list()].into();
        state.framed(middle, self.macros.status(), self.status_controls(), WindowMessage::Document)
    }

    fn macro_list<'a>(&self) -> Element<'a, WindowMessage, Theme, iced_wgpu::Renderer> {
        let p = palette::current();
        let size = crate::editor::STATUS_TEXT;
        let entries = self.macros.listing().into_iter().map(|entry| {
            iced_widget::row![
                iced_widget::text(entry.shown).font(crate::fonts::CODE_FONT).size(size).color(p.text),
                iced_widget::text(entry.name).font(crate::fonts::TEXT_FONT).size(size).color(p.subtext0),
            ]
            .spacing(6.0)
            .into()
        });
        let list: Element<'a, WindowMessage, Theme, iced_wgpu::Renderer> = iced_widget::row(entries).spacing(18.0).wrap().into();
        let shown = self.macros.on();
        iced_widget::container(list)
            .width(iced_wgpu::core::Length::Fill)
            .padding(match shown {
                true => iced_wgpu::core::Padding { top: 6.0, right: 10.0, bottom: 6.0, left: 10.0 },
                false => iced_wgpu::core::Padding::ZERO,
            })
            .style(move |_theme: &Theme| iced_widget::container::Style {
                background: shown.then_some(iced_wgpu::core::Background::Color(p.mantle)),
                ..iced_widget::container::Style::default()
            })
            .into()
    }

    #[cfg(not(target_os = "ios"))]
    fn status_controls<'a>(&self) -> Vec<Element<'a, WindowMessage, Theme, iced_wgpu::Renderer>> {
        vec![
            crate::dock::status_toggle(crate::dock::FILES_GLYPH, self.showing_files(), WindowMessage::ToggleFiles),
            crate::dock::status_toggle(crate::dock::TERMINAL_GLYPH, self.terminal().is_some(), WindowMessage::ToggleTerminal),
        ]
    }

    #[cfg(target_os = "ios")]
    fn status_controls<'a>(&self) -> Vec<Element<'a, WindowMessage, Theme, iced_wgpu::Renderer>> {
        vec![crate::dock::status_toggle(crate::dock::FILES_GLYPH, self.showing_files(), WindowMessage::ToggleFiles)]
    }

    fn showing_files(&self) -> bool {
        matches!(self.side_panel, Some(Panel::Files(_)))
    }

    fn toggle_files(&mut self, folder: Option<&std::path::Path>) {
        match self.showing_files() {
            true => self.close(Place::Side),
            false => self.open_files(folder),
        }
    }

    #[cfg(not(target_os = "ios"))]
    fn toggle_terminal(&mut self, folder: Option<&std::path::Path>) {
        match self.terminal() {
            Some((place, _)) => self.close(place),
            None => self.open_terminal(Place::Bottom, folder),
        }
    }

    #[cfg(target_os = "ios")]
    fn toggle_terminal(&mut self, _folder: Option<&std::path::Path>) {}

    fn share(&mut self, place: Place, share: f32) {
        match place {
            Place::Side => self.side_share = share,
            Place::Bottom => self.bottom_share = share,
        }
    }

    #[cfg(not(target_os = "ios"))]
    fn terminal_message(&mut self, message: TerminalMessage) {
        let Some(terminal) = self.terminal_mut() else { return };
        match message {
            TerminalMessage::Resize(cells, cell) => terminal.resize(cells, cell),
            TerminalMessage::Scroll(lines) => terminal.scroll(lines),
            TerminalMessage::Input(bytes) => terminal.write(bytes),
            TerminalMessage::SelectFrom { row, column, side } => terminal.select_from(row, column, side),
            TerminalMessage::SelectTo { row, column, side } => terminal.select_to(row, column, side),
        }
    }

    #[cfg(not(target_os = "ios"))]
    fn type_into(&self, events: &mut Vec<Event>, clipboard: &mut dyn clipboard::Clipboard) {
        let Some((_, terminal)) = self.terminal() else { return };
        let mode = terminal.mode();
        for event in events.iter() {
            let Event::Keyboard(keyboard::Event::KeyPressed { key, modified_key, text, modifiers, .. }) = event else { continue };
            match crate::terminal::keys::typed(key, modified_key, text.as_deref(), *modifiers, mode) {
                Typed::Bytes(bytes) => terminal.write(bytes),
                Typed::Copy => {
                    if let Some(selected) = terminal.selected() {
                        clipboard.write(clipboard::Kind::Standard, selected);
                    }
                }
                Typed::Paste => {
                    if let Some(pasted) = clipboard.read(clipboard::Kind::Standard) {
                        terminal.paste(&pasted);
                    }
                }
                Typed::Nothing => {}
            }
        }
        events.retain(|event| !matches!(event, Event::Keyboard(keyboard::Event::KeyPressed { .. } | keyboard::Event::KeyReleased { .. })));
    }

    #[cfg(target_os = "ios")]
    fn type_into(&self, _events: &mut Vec<Event>, _clipboard: &mut dyn clipboard::Clipboard) {}

    #[cfg(not(target_os = "ios"))]
    fn settle(&mut self) -> bool {
        let Some((place, terminal)) = self.terminal() else { return false };
        if terminal.exited() {
            self.close(place);
            return true;
        }
        terminal.answer_queries();
        terminal.take_fresh()
    }

    #[cfg(target_os = "ios")]
    fn settle(&mut self) -> bool {
        false
    }

    #[cfg(not(target_os = "ios"))]
    fn is_fresh(&self) -> bool {
        self.terminal().is_some_and(|(_, terminal)| terminal.is_fresh() || terminal.exited())
    }

    #[cfg(target_os = "ios")]
    fn is_fresh(&self) -> bool {
        false
    }
}

pub struct ViewportHandle {
    gpu: Gpu,
    cache: user_interface::Cache,
    state: EditorState,
    events: Vec<Event>,
    cursor: mouse::Cursor,
    needs_redraw: bool,
    panels: Panels,
    after_g: bool,
}

impl ViewportHandle {
    pub fn new(window: impl Into<wgpu::SurfaceTarget<'static>>, width: f32, height: f32, scale: f32) -> Option<ViewportHandle> {
        install_panic_hook();
        let gpu = Gpu::new(window, width, height, scale, Pixels(16.0))?;
        let focus_point = Point::new(width / 2.0, height / 2.0);
        let mut state = EditorState::new();
        state.viewport_size = (width, height);
        Some(ViewportHandle {
            gpu,
            cache: user_interface::Cache::new(),
            state,
            events: focusing_press(focus_point),
            cursor: mouse::Cursor::Available(focus_point),
            needs_redraw: true,
            panels: Panels::new(),
            after_g: false,
        })
    }

    pub fn set_waker(&mut self, waker: Waker) {
        self.panels.waker = waker;
    }

    pub fn open_files_at(&mut self, root: std::path::PathBuf) -> std::io::Result<()> {
        self.panels.place_tree(root)?;
        self.needs_redraw = true;
        Ok(())
    }

    pub fn set_file_marks(&mut self, marks: crate::workspace::Marks) -> std::io::Result<()> {
        if let Some(tree) = self.panels.files() {
            tree.set_marks(marks)?;
            self.needs_redraw = true;
        }
        Ok(())
    }

    pub fn set_side(&mut self, side: Side) {
        self.panels.side = side;
        self.needs_redraw = true;
    }

    pub fn typing_to_panel(&self) -> bool {
        self.panels.typing()
    }

    fn apply(&mut self, message: WindowMessage) {
        match message {
            WindowMessage::Document(message) => self.state.update(message),
            #[cfg(not(target_os = "ios"))]
            WindowMessage::Terminal(message) => self.panels.terminal_message(message),
            WindowMessage::Files(message) => {
                if let Some(action) = self.panels.files_message(message) {
                    self.state.pending_shell_action = Some(action);
                }
            }
            WindowMessage::Share(place, share) => self.panels.share(place, share),
            WindowMessage::Press(pane) => self.panels.keyboard = pane,
            WindowMessage::Close(place) => match self.panels.held(place) {
                Held::Document => self.state.pending_shell_action = Some(ShellAction::CloseDocked),
                Held::Nothing | Held::Tool => self.panels.close(place),
            },
            WindowMessage::ToggleTerminal => self.panels.toggle_terminal(self.state.doc_dir()),
            WindowMessage::ToggleFiles => self.panels.toggle_files(self.state.doc_dir()),
            WindowMessage::Docked(message) => {
                let Some(docked) = self.panels.document() else { return };
                docked.state.update(message);
                if let Some(ShellAction::Save) = docked.state.pending_shell_action.take() {
                    self.state.pending_shell_action = Some(ShellAction::SaveDocked);
                }
            }
        }
    }

    /// returns false when both panes hold a terminal or the file tree
    pub fn open_docked(&mut self, path: &std::path::Path, text: &str, layout: Layout, archive: Option<&[u8]>) -> bool {
        let Some(place) = room(self.panels.held(Place::Side), self.panels.held(Place::Bottom)) else { return false };
        let mut state = EditorState::new().with_ids("docked/");
        let ext = path.extension().map(|ext| ext.to_string_lossy().into_owned()).unwrap_or_default();
        state.file_layout = layout;
        state.set_lang_from_ext(&ext);
        state.set_doc_dir(path.parent().map(std::path::Path::to_path_buf));
        state.load_doc(text, archive);
        state.forget_history();
        let docked = Panel::Document(Box::new(DockedDocument { path: path.to_path_buf(), state }));
        *self.panels.slot(place) = Some(docked);
        self.panels.keyboard = Pane::Docked(place);
        self.needs_redraw = true;
        true
    }

    pub fn close_docked(&mut self) {
        let held = [Place::Side, Place::Bottom].into_iter().find(|&place| self.panels.held(place) == Held::Document);
        if let Some(place) = held {
            self.panels.close(place);
            self.needs_redraw = true;
        }
    }

    pub fn typing_in_docked(&self) -> bool {
        self.panels.typing_in_document().is_some()
    }

    pub fn docked(&mut self) -> Option<&mut DockedDocument> {
        self.panels.document()
    }

    pub fn state(&self) -> &EditorState {
        &self.state
    }

    pub fn edit(&mut self) -> &mut EditorState {
        self.needs_redraw = true;
        &mut self.state
    }

    pub fn update(&mut self, message: Message) {
        self.edit().update(message);
    }

    pub fn redraw(&mut self) {
        self.needs_redraw = true;
    }

    pub fn push(&mut self, event: Event) {
        if let Event::Mouse(mouse::Event::CursorMoved { position }) = event {
            self.cursor = mouse::Cursor::Available(position);
        }
        self.needs_redraw = true;
        self.panels.macros.wait_for_enter(self.state.settings_view.macros_wait_for_enter);
        match self.panels.macros.feed(&event, std::time::Instant::now()) {
            Fed::Passed if self.state.reads_only() && !self.state.typing_in_a_field => self.view_key(event),
            Fed::Passed => self.events.push(event),
            Fed::Taken => {}
            Fed::Ran(ran) => self.ran(ran),
        }
    }

    fn ran(&mut self, ran: Macro) {
        match ran {
            Macro::Terminal(_) | Macro::Files => self.panels.run(ran, self.state.doc_dir()),
            other => {
                if let Err(why) = self.state.run_macro(other) {
                    self.panels.macros.say(why);
                }
            }
        }
    }

    fn view_key(&mut self, event: Event) {
        let typed = match &event {
            Event::Keyboard(keyboard::Event::KeyPressed { key: keyboard::Key::Character(typed), modifiers, .. })
                if !modifiers.logo() && !modifiers.control() && !modifiers.alt() =>
            {
                typed.to_string()
            }
            _ => return self.events.push(event),
        };
        let after_g = std::mem::take(&mut self.after_g);
        let moved = |named: keyboard::key::Named, modifiers: keyboard::Modifiers| Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(named),
            modified_key: keyboard::Key::Named(named),
            physical_key: keyboard::key::Physical::Unidentified(keyboard::key::NativeCode::Unidentified),
            location: keyboard::Location::Standard,
            modifiers,
            text: None,
            repeat: false,
        });
        use keyboard::key::Named;
        let none = keyboard::Modifiers::empty();
        match typed.as_str() {
            "h" => self.events.push(moved(Named::ArrowLeft, none)),
            "j" => self.events.push(moved(Named::ArrowDown, none)),
            "k" => self.events.push(moved(Named::ArrowUp, none)),
            "l" => self.events.push(moved(Named::ArrowRight, none)),
            "w" => self.events.push(moved(Named::ArrowRight, keyboard::Modifiers::ALT)),
            "b" => self.events.push(moved(Named::ArrowLeft, keyboard::Modifiers::ALT)),
            "0" => self.events.push(moved(Named::Home, none)),
            "$" => self.events.push(moved(Named::End, none)),
            "g" if after_g => self.ran(Macro::Top),
            "g" => self.after_g = true,
            "G" => self.ran(Macro::Bottom),
            "n" => self.ran(Macro::Match { back: false }),
            "N" => self.ran(Macro::Match { back: true }),
            "i" => self.update(Message::SetRenderMode(RenderMode::Editor)),
            "/" | "?" => self.panels.macros.begin_with(&typed),
            _ => self.events.push(event),
        }
    }

    pub fn resize(&mut self, width: f32, height: f32, scale: f32) {
        self.gpu.resize(width, height, scale);
        self.state.viewport_size = (width, height);
        self.needs_redraw = true;
    }

    pub fn text(&mut self) -> String {
        self.state.save_doc()
    }

    pub fn archive(&mut self) -> Option<Vec<u8>> {
        self.state.save_sidecar_bytes()
    }

    pub fn wants_frame(&self) -> bool {
        self.needs_redraw || !self.events.is_empty() || self.state.has_pending_eval() || self.panels.document_evaluating() || self.panels.is_fresh()
    }

    pub fn pdf(&self, title: &str) -> Vec<u8> {
        crate::print::render_pdf(&self.state, title)
    }

    pub fn render(&mut self) {
        render(self);
    }
}

fn install_panic_hook() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let prior = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            use std::io::Write;
            let bt = std::backtrace::Backtrace::force_capture();
            let header = "===== ACORD RUST PANIC =====";
            let footer = "============================";
            {
                let mut err = std::io::stderr().lock();
                let _ = writeln!(err, "{}", header);
                let _ = writeln!(err, "{}", info);
                let _ = writeln!(err, "{}", bt);
                let _ = writeln!(err, "{}", footer);
                let _ = err.flush();
            }
            if let Some(home) = dirs::home_dir() {
                let dir = home.join(".acord");
                let _ = std::fs::create_dir_all(&dir);
                let path = dir.join("crash.log");
                if let Ok(mut f) = std::fs::OpenOptions::new()
                    .create(true).append(true).open(&path)
                {
                    let _ = writeln!(f, "{} {}", header, chrono_now());
                    let _ = writeln!(f, "{}", info);
                    let _ = writeln!(f, "{}", bt);
                    let _ = writeln!(f, "{}", footer);
                }
            }
            prior(info);
        }));
    });
}

fn chrono_now() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| format!("(epoch {}s)", d.as_secs()))
        .unwrap_or_else(|_| String::from("(time unavailable)"))
}

#[cfg(all(not(target_os = "ios"), feature = "native-shell"))]
struct AcordClipboard {
    board: Option<std::cell::RefCell<arboard::Clipboard>>,
}

#[cfg(all(not(target_os = "ios"), feature = "native-shell"))]
impl AcordClipboard {
    fn made(board: Result<arboard::Clipboard, arboard::Error>) -> AcordClipboard {
        AcordClipboard { board: board.ok().map(std::cell::RefCell::new) }
    }
}

#[cfg(all(not(target_os = "ios"), feature = "native-shell"))]
impl clipboard::Clipboard for AcordClipboard {
    fn read(&self, _kind: clipboard::Kind) -> Option<String> {
        let mut board = self.board.as_ref()?.borrow_mut();
        // encode pasteboard bitmap to PNG and yield a markdown image reference
        if let Ok(img) = board.get_image()
            && let Some(path) = crate::editor::write_clipboard_image_to_cache(&img)
        {
            return Some(format!("\n![]({})\n", path));
        }
        // normalize \r\n to \n
        board.get_text()
            .ok()
            .map(|s| s.replace("\r\n", "\n").replace('\r', "\n"))
    }

    fn write(&mut self, _kind: clipboard::Kind, contents: String) {
        if let Some(board) = &self.board {
            let _ = board.borrow_mut().set_text(contents);
        }
    }
}

/// stub clipboard for iOS and embedded consumers without native-shell.
#[cfg(any(target_os = "ios", not(feature = "native-shell")))]
struct AcordClipboard;

#[cfg(any(target_os = "ios", not(feature = "native-shell")))]
impl clipboard::Clipboard for AcordClipboard {
    fn read(&self, _kind: clipboard::Kind) -> Option<String> { None }
    fn write(&mut self, _kind: clipboard::Kind, _contents: String) {}
}

pub(crate) fn focusing_press(at: Point) -> Vec<Event> {
    vec![
        Event::Mouse(mouse::Event::CursorMoved { position: at }),
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
    ]
}

pub(crate) struct Routed {
    pub(crate) messages: Vec<Message>,
    pub(crate) consumed: Vec<usize>,
    pub(crate) latest_mods: Option<keyboard::Modifiers>,
    pub(crate) cmd_a: Option<bool>,
}

pub(crate) fn route_keys(state: &EditorState, events: &[Event]) -> Routed {
    let mut messages: Vec<Message> = Vec::new();
    let mut consumed: Vec<usize> = Vec::new();
    let mut latest_mods: Option<keyboard::Modifiers> = None;
    let mut new_cmd_a_armed: Option<bool> = None;

    for (ev_idx, event) in events.iter().enumerate() {
        let is_user_input = matches!(
            event,
            Event::Keyboard(keyboard::Event::KeyPressed { .. })
                | Event::Mouse(mouse::Event::ButtonPressed(_))
        );
        if is_user_input {
            new_cmd_a_armed = Some(false);
        }

        if let (Some(count), Event::Keyboard(keys)) = (state.asked_buttons(), event) {
            if let keyboard::Event::KeyPressed { key: keyboard::Key::Named(named), .. } = keys {
                let answer = match named {
                    keyboard::key::Named::Enter => Some(0),
                    keyboard::key::Named::Escape => Some(count - 1),
                    _ => None,
                };
                if let Some(answer) = answer {
                    messages.push(Message::Shell(crate::editor::ShellAction::Answered(answer)));
                }
            }
            consumed.push(ev_idx);
            continue;
        }

        if state.reads_only() && !state.typing_in_a_field {
            let is_typing_char = matches!(
                event,
                Event::Keyboard(keyboard::Event::KeyPressed { key: keyboard::Key::Character(_), modifiers, .. })
                    if !modifiers.logo() && !modifiers.control() && !modifiers.alt()
            );
            let is_destructive_named = matches!(
                event,
                Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(
                        keyboard::key::Named::Backspace
                        | keyboard::key::Named::Delete
                        | keyboard::key::Named::Enter
                        | keyboard::key::Named::Tab
                    ),
                    ..
                })
            );
            if is_typing_char || is_destructive_named {
                consumed.push(ev_idx);
                continue;
            }
        }

        match event {
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Character(c),
                modifiers,
                ..
            }) if modifiers.logo() => {
                match c.as_str() {
                    "p" => {
                        messages.push(Message::TogglePreview);
                        consumed.push(ev_idx);
                    }
                    "t" => {
                        messages.push(Message::InsertTable);
                        consumed.push(ev_idx);
                    }
                    "a" => {
                        if state.cmd_a_armed {
                            messages.push(Message::SelectAllBlocks);
                            new_cmd_a_armed = Some(false);
                            consumed.push(ev_idx);
                        } else {
                            if state.table_is_focused_block()
                                && !state.focused_table_is_select_all()
                                && state.editing.is_none()
                            {
                                messages.push(Message::FocusedTableOp(
                                    TableMessage::SelectAll,
                                ));
                                consumed.push(ev_idx);
                            }
                            new_cmd_a_armed = Some(true);
                        }
                    }
                    "b" => {
                        messages.push(Message::ToggleBold);
                        consumed.push(ev_idx);
                    }
                    "i" => {
                        messages.push(Message::ToggleItalic);
                        consumed.push(ev_idx);
                    }
                    "u" => {
                        messages.push(Message::ToggleUnderline);
                        consumed.push(ev_idx);
                    }
                    "x" if modifiers.shift() => {
                        messages.push(Message::ToggleStrike);
                        consumed.push(ev_idx);
                    }
                    "." if modifiers.shift() => {
                        messages.push(Message::ToggleBlockquote);
                        consumed.push(ev_idx);
                    }
                    "\"" | "'" => {
                        let q: &'static str = if c.as_str() == "\"" { "\"" } else { "'" };
                        messages.push(Message::WrapWith(q, q));
                        consumed.push(ev_idx);
                    }
                    "9" | "(" => {
                        messages.push(Message::WrapWith("(", ")"));
                        consumed.push(ev_idx);
                    }
                    "0" if modifiers.shift() => {
                        messages.push(Message::ZoomReset);
                        consumed.push(ev_idx);
                    }
                    "0" => {
                        messages.push(Message::FixUp);
                        consumed.push(ev_idx);
                    }
                    "c" => {
                        if state.should_intercept_table_copy() {
                            messages.push(Message::CopyFocusedTableSelection);
                            consumed.push(ev_idx);
                        }
                    }
                    "x" => {
                        if state.has_selected_cell_not_editing() {
                            messages.push(Message::CutFocusedTableSelection);
                            consumed.push(ev_idx);
                        }
                    }
                    "v" => {
                        if state.has_selected_cell_not_editing() {
                            messages.push(Message::PasteIntoFocusedTable);
                            consumed.push(ev_idx);
                        }
                    }
                    "e" => {
                        messages.push(Message::ClearStyle);
                        consumed.push(ev_idx);
                    }
                    "r" => {
                        messages.push(Message::EvalAll);
                        consumed.push(ev_idx);
                    }
                    "z" if modifiers.shift() => {
                        messages.push(Message::Redo);
                        consumed.push(ev_idx);
                    }
                    "z" => {
                        messages.push(Message::Undo);
                        consumed.push(ev_idx);
                    }
                    "f" => {
                        messages.push(Message::ToggleFind);
                        consumed.push(ev_idx);
                    }
                    "g" if modifiers.shift() => {
                        messages.push(Message::FindPrev);
                        consumed.push(ev_idx);
                    }
                    "g" => {
                        messages.push(Message::FindNext);
                        consumed.push(ev_idx);
                    }
                    _ => {}
                }
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Character(c),
                modifiers,
                ..
            }) if modifiers.control() && !modifiers.logo() => {
                match c.as_str() {
                    "i" => {
                        messages.push(Message::SetRenderMode(RenderMode::Editor));
                        consumed.push(ev_idx);
                    }
                    "/" => {
                        messages.push(Message::SetRenderMode(RenderMode::Live));
                        consumed.push(ev_idx);
                    }
                    _ => {}
                }
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Escape),
                modifiers,
                ..
            }) if modifiers.control() => {
                messages.push(Message::SetRenderMode(RenderMode::View));
                consumed.push(ev_idx);
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(named),
                modifiers,
                ..
            }) if modifiers.logo() && modifiers.alt() => {
                use keyboard::key::Named;
                let op = match named {
                    Named::ArrowUp => Some(TableMessage::InsertRowAbove),
                    Named::ArrowDown => Some(TableMessage::InsertRowBelow),
                    Named::ArrowLeft => Some(TableMessage::InsertColLeft),
                    Named::ArrowRight => Some(TableMessage::InsertColRight),
                    Named::Backspace if modifiers.shift() => Some(TableMessage::DeleteCol),
                    Named::Backspace => Some(TableMessage::DeleteRow),
                    _ => None,
                };
                if let Some(tmsg) = op {
                    messages.push(Message::FocusedTableOp(tmsg));
                    consumed.push(ev_idx);
                }
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(named),
                modifiers,
                ..
            }) if !modifiers.logo() && !modifiers.alt() && !modifiers.control()
                && state.table_is_focused_block() =>
            {
                use keyboard::key::Named;
                match named {
                    Named::Tab if modifiers.shift() => {
                        messages.push(Message::TableShiftTab);
                        consumed.push(ev_idx);
                    }
                    Named::Tab => {
                        messages.push(Message::TableTab);
                        consumed.push(ev_idx);
                    }
                    Named::Enter => {
                        messages.push(Message::TableEnter);
                        consumed.push(ev_idx);
                    }
                    Named::ArrowUp => {
                        if let Some((block_idx, row, _)) =
                            state.active_table_focused_row()
                        {
                            if row == 0 {
                                messages.push(Message::EscapeTableUp(block_idx));
                            } else {
                                messages.push(Message::TableMoveUp);
                            }
                            consumed.push(ev_idx);
                        }
                    }
                    Named::ArrowDown => {
                        if let Some((block_idx, row, total)) =
                            state.active_table_focused_row()
                        {
                            if row + 1 >= total {
                                messages.push(Message::EscapeTableDown(block_idx));
                            } else {
                                messages.push(Message::TableMoveDown);
                            }
                            consumed.push(ev_idx);
                        }
                    }
                    Named::ArrowLeft => {
                        messages.push(Message::TableMoveLeft);
                        consumed.push(ev_idx);
                    }
                    Named::ArrowRight => {
                        messages.push(Message::TableMoveRight);
                        consumed.push(ev_idx);
                    }
                    Named::Backspace | Named::Delete
                        if state.focused_table_is_select_all() =>
                    {
                        messages.push(Message::FocusedTableOp(TableMessage::ClearAll));
                        consumed.push(ev_idx);
                    }
                    Named::Backspace | Named::Delete
                        if state.has_selected_cell_not_editing() =>
                    {
                        messages.push(Message::ClearSelectedCell);
                        consumed.push(ev_idx);
                    }
                    _ => {}
                }
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Backspace),
                modifiers,
                ..
            }) if modifiers.logo() && !modifiers.alt() && !modifiers.control()
                && state.all_blocks_selected =>
            {
                messages.push(Message::DeleteAllBlocks);
                consumed.push(ev_idx);
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Backspace),
                modifiers,
                ..
            }) if modifiers.logo() && !modifiers.alt() && !modifiers.control()
                && state.focused_table_is_select_all() =>
            {
                messages.push(Message::DeleteCurrentTable);
                consumed.push(ev_idx);
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(named),
                modifiers,
                ..
            }) if (matches!(named, keyboard::key::Named::Backspace | keyboard::key::Named::Delete))
                && !modifiers.logo() && !modifiers.alt() && !modifiers.control()
                && state.all_blocks_selected =>
            {
                messages.push(Message::ClearAllBlocks);
                consumed.push(ev_idx);
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Escape),
                modifiers,
                ..
            }) if !modifiers.control() => {
                if !state.previews.is_empty() {
                    messages.push(Message::ClosePreviews);
                    consumed.push(ev_idx);
                } else if state.context_menu.is_some() {
                    messages.push(Message::HideContextMenu);
                    consumed.push(ev_idx);
                } else if state.find.visible {
                    messages.push(Message::HideFind);
                    consumed.push(ev_idx);
                } else if state.active_free.is_some() || state.all_blocks_selected {
                    // Esc drops a selection before falling through to the window-mode switch
                    messages.push(Message::DeselectFree);
                    consumed.push(ev_idx);
                } else if state.editing.is_some() {
                    messages.push(Message::ExitCellEdit);
                    consumed.push(ev_idx);
                } else {
                    messages.push(state.after_escape());
                    consumed.push(ev_idx);
                }
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Character(c),
                modifiers,
                ..
            }) if !modifiers.logo() && !modifiers.alt() && !modifiers.control()
                && state.has_selected_cell_not_editing() =>
            {
                if let Some(first) = c.chars().next() && !first.is_control() {
                    messages.push(Message::EnterCellEditWithChar(first));
                    consumed.push(ev_idx);
                }
            }
            Event::Keyboard(keyboard::Event::ModifiersChanged(mods)) => {
                latest_mods = Some(*mods);
            }
            // clears the active free selection on any left press
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
                if state.active_free.is_some() =>
            {
                messages.push(Message::DeselectFree);
            }
            // ends any drag on release, even with the cursor off the resize band
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                messages.push(Message::ResizeRelease);
                messages.push(Message::PromoteRelease);
            }
            _ => {}
        }
    }

    Routed { messages, consumed, latest_mods, cmd_a: new_cmd_a_armed }
}

#[cfg(all(not(target_os = "ios"), feature = "native-shell"))]
pub(crate) fn clipboard() -> impl clipboard::Clipboard {
    AcordClipboard::made(arboard::Clipboard::new())
}

#[cfg(any(target_os = "ios", not(feature = "native-shell")))]
pub(crate) fn clipboard() -> impl clipboard::Clipboard {
    AcordClipboard
}

#[cfg(all(not(target_os = "ios"), feature = "native-shell"))]
pub(crate) fn clipboard_text() -> Option<String> {
    arboard::Clipboard::new().ok()?.get_text().ok()
}

#[cfg(any(target_os = "ios", not(feature = "native-shell")))]
pub(crate) fn clipboard_text() -> Option<String> {
    None
}

pub(crate) fn focused_widget<M>(
    ui: &mut UserInterface<'_, M, Theme, iced_wgpu::Renderer>,
    renderer: &iced_wgpu::Renderer,
) -> Option<iced_wgpu::core::widget::Id> {
    use iced_wgpu::core::widget::operation::{Focusable, Operation};
    use iced_wgpu::core::widget::Id as CoreId;
    use iced_wgpu::core::Rectangle;

    struct FindFocusedId {
        focused: Option<CoreId>,
    }

    impl Operation<()> for FindFocusedId {
        fn focusable(&mut self, id: Option<&CoreId>, _bounds: Rectangle, state: &mut dyn Focusable) {
            if state.is_focused() && id.is_some() && self.focused.is_none() {
                self.focused = id.cloned();
            }
        }

        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<()>)) {
            operate(self);
        }

        fn container(&mut self, _id: Option<&CoreId>, _bounds: Rectangle) {}
    }

    let mut op = FindFocusedId { focused: None };
    ui.operate(renderer, &mut op);
    op.focused
}

pub(crate) fn flush_clipboard(state: &mut EditorState) {
    #[cfg(all(not(target_os = "ios"), feature = "native-shell"))]
    if let Some(text) = state.pending_clipboard.take()
        && let Ok(mut board) = arboard::Clipboard::new()
    {
        let _ = board.set_text(text);
    }
    #[cfg(any(target_os = "ios", not(feature = "native-shell")))]
    let _ = state.pending_clipboard.take();
}

fn render(handle: &mut ViewportHandle) {
    let panel_moved = handle.panels.settle();
    let pending_events = !handle.events.is_empty();
    if !handle.needs_redraw && !handle.state.has_pending_eval() && !handle.panels.document_evaluating() && !pending_events && !panel_moved {
        return;
    }
    let mut clipboard = clipboard();
    if handle.panels.typing() {
        handle.panels.type_into(&mut handle.events, &mut clipboard);
    }
    let (Routed { messages, consumed, latest_mods, cmd_a: new_cmd_a_armed }, docked) = match handle.panels.typing_in_document() {
        Some(state) => (route_keys(state, &handle.events), true),
        None => (route_keys(&handle.state, &handle.events), false),
    };
    let mut messages: Vec<WindowMessage> = messages.into_iter().map(|m| if docked { WindowMessage::Docked(m) } else { WindowMessage::Document(m) }).collect();

    let frame = match handle.gpu.surface.get_current_texture() {
        Ok(f) => f,
        Err(_) => return,
    };
    let view = frame.texture.create_view(&Default::default());

    let logical_size = handle.gpu.viewport.logical_size();
    let size = Size::new(logical_size.width, logical_size.height);

    handle
        .events
        .push(Event::Window(window::Event::RedrawRequested(Instant::now())));

    if !consumed.is_empty() {
        let consumed_set: std::collections::HashSet<usize> = consumed.into_iter().collect();
        let mut filtered: Vec<Event> = Vec::with_capacity(handle.events.len());
        for (i, e) in handle.events.drain(..).enumerate() {
            if !consumed_set.contains(&i) {
                filtered.push(e);
            }
        }
        handle.events = filtered;
    }

    let events = std::mem::take(&mut handle.events);
    let cache = std::mem::take(&mut handle.cache);
    let mut ui = UserInterface::build(handle.panels.view(&handle.state), size, cache, &mut handle.gpu.renderer);
    let _ = ui.update(&events, handle.cursor, &mut handle.gpu.renderer, &mut clipboard, &mut messages);
    let focused_id = focused_widget(&mut ui, &handle.gpu.renderer);
    let cache = ui.into_cache();

    let state = &mut handle.state;
    if let Some(mods) = latest_mods {
        state.mods = mods;
    }
    if let Some(armed) = new_cmd_a_armed {
        state.cmd_a_armed = armed;
    }
    if let Some(pt) = handle.cursor.position() {
        state.cursor_pos = pt;
        if state.tick_promote_drag() {
            handle.needs_redraw = true;
        }
        if state.tick_resize_drag() {
            handle.needs_redraw = true;
        }
    }
    state.sync_focused_cell(focused_id.as_ref());
    state.sync_focused_field(focused_id.as_ref());

    for message in messages {
        handle.apply(message);
    }

    let mut settling = Vec::new();
    let mut pending_focus = None;
    let mut frames = Vec::new();
    if let Some(docked) = handle.panels.document() {
        flush_clipboard(&mut docked.state);
        docked.state.tick();
        pending_focus = docked.state.take_pending_focus();
        frames.extend(docked.state.take_pending_frames());
        settling.push((docked.state.outline(), docked.state.take_viewing()));
    }
    let state = &mut handle.state;
    flush_clipboard(state);

    state.tick();
    pending_focus = state.take_pending_focus().or(pending_focus);
    frames.extend(state.take_pending_frames());
    settling.push((state.outline(), state.take_viewing()));

    let theme = Theme::Dark;
    let style = Style {
        text_color: Color::WHITE,
    };

    {
        use std::sync::atomic::{AtomicU64, Ordering};
        static FRAME: AtomicU64 = AtomicU64::new(0);
        let n = FRAME.fetch_add(1, Ordering::Relaxed);
        if n == 0 || n == 60 || n.is_multiple_of(600) {
            let p = palette::current();
            let _ = (n, &p, &theme, &style);
            crate::ios_dlog!(
                "render frame={n} theme=Dark style.text={:?} palette.base={:?} palette.text={:?} palette.surface0={:?}",
                style.text_color,
                p.base,
                p.text,
                p.surface0,
            );
        }
    }

    let mut ui = UserInterface::build(handle.panels.view(&handle.state), size, cache, &mut handle.gpu.renderer);

    if let Some(focus_id) = pending_focus {
        use iced_wgpu::core::widget::operation::focusable;
        let mut op = focusable::focus(focus_id);
        ui.operate(&handle.gpu.renderer, &mut op);
    }

    let mut moved = false;
    for (outline, viewing) in &mut settling {
        moved |= viewing.settle(outline, &mut ui, &handle.gpu.renderer);
    }
    if moved {
        ui = ui.relayout(size, &mut handle.gpu.renderer);
    }

    for id in &frames {
        ui.operate(&handle.gpu.renderer, &mut crate::tree_block::frame_operation(id));
    }

    ui.draw(&mut handle.gpu.renderer, &theme, &style, handle.cursor);
    handle.cache = ui.into_cache();
    let (_, viewing) = settling.pop().expect("the document's viewing is always settled");
    handle.state.put_viewing(viewing);
    if let (Some((_, viewing)), Some(docked)) = (settling.pop(), handle.panels.document()) {
        docked.state.put_viewing(viewing);
    }

    let gpu = &mut handle.gpu;
    gpu.renderer.present(Some(palette::current().base), gpu.format, &view, &gpu.viewport);

    frame.present();

    handle.needs_redraw = !frames.is_empty() || panel_moved;
}

#[cfg(test)]
mod command_keys {
    use super::{route_keys, EditorState};
    use iced_wgpu::core::keyboard::{self, key, Key, Modifiers};
    use iced_wgpu::core::{Event, SmolStr};

    fn routed(typed: &str, modifiers: Modifiers) -> String {
        let press = Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Character(SmolStr::new(typed)),
            modified_key: Key::Character(SmolStr::new(typed)),
            physical_key: key::Physical::Unidentified(key::NativeCode::Unidentified),
            location: keyboard::Location::Standard,
            modifiers,
            text: None,
            repeat: false,
        });
        format!("{:?}", route_keys(&EditorState::new(), &[press]).messages)
    }

    #[test]
    fn command_e_clears_the_style_and_e_alone_is_typed() {
        assert_eq!(routed("e", Modifiers::LOGO), "[ClearStyle]", "Cmd+E, and Ctrl+E off macOS, where the shell sets logo with Ctrl");
        assert_eq!(routed("e", Modifiers::empty()), "[]", "a plain e goes to the text, not to a command");
    }
}

#[cfg(all(test, not(target_os = "ios"), feature = "native-shell"))]
mod no_clipboard {
    use super::{clipboard, AcordClipboard};
    use clipboard::Clipboard;

    #[test]
    fn a_system_with_no_clipboard_copies_nowhere_and_pastes_nothing() {
        let mut board = AcordClipboard::made(Err(arboard::Error::ClipboardNotSupported));
        board.write(clipboard::Kind::Standard, "copied".to_string());
        assert_eq!(board.read(clipboard::Kind::Standard), None);
    }
}
