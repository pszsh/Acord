use std::path::PathBuf;

use acord_viewport::browser::handle::interact;
use acord_viewport::browser::{ui, BrowserMessage, BrowserState};
use iced_graphics::Shell;
use iced_runtime::user_interface::{Cache, UserInterface};
use iced_wgpu::core::keyboard::{self, key, Key, Modifiers};
use iced_wgpu::core::widget::operation::{Focusable, Operation};
use iced_wgpu::core::widget::Id;
use iced_wgpu::core::{mouse, Event, Pixels, Point, Rectangle, Size};
use iced_wgpu::Engine;

const SIZE: Size = Size::new(900.0, 650.0);

fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
    if got == wanted { Ok(()) } else { Err(format!("{what}: got {got:?}, wanted {wanted:?}")) }
}

fn headless_renderer() -> iced_wgpu::Renderer {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
        .expect("the machine has a graphics adapter");
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
        .expect("the adapter gives a device");
    let engine = Engine::new(&adapter, device, queue, wgpu::TextureFormat::Bgra8UnormSrgb, None, Shell::headless());
    acord_viewport::fonts::install();
    iced_wgpu::Renderer::new(engine, acord_viewport::fonts::TEXT_FONT, Pixels(13.0))
}

struct FieldBounds(Option<Rectangle>);

impl Operation for FieldBounds {
    fn focusable(&mut self, id: Option<&Id>, bounds: Rectangle, _state: &mut dyn Focusable) {
        if id == Some(&Id::new(ui::RENAME_FIELD)) {
            self.0 = Some(bounds);
        }
    }

    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }
}

struct Session {
    folder: PathBuf,
    state: BrowserState,
    renderer: iced_wgpu::Renderer,
    cache: Cache,
    cursor: mouse::Cursor,
}

impl Session {
    fn new(name: &str, documents: &[(&str, &str)]) -> Self {
        let folder = std::env::temp_dir().join("acord-browser-sessions").join(name);
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("the session folder is created");
        for (file, text) in documents {
            std::fs::write(folder.join(file), text).expect("a session document is written");
        }
        let mut state = BrowserState::with_cache(folder.clone(), folder.with_extension("json"));
        state.refresh();
        let renderer = headless_renderer();
        Self { folder, state, renderer, cache: Cache::new(), cursor: mouse::Cursor::Available(Point::ORIGIN) }
    }

    fn frame(&mut self, events: Vec<Event>) {
        interact(&mut self.state, &mut self.renderer, &mut self.cache, &events, self.cursor, SIZE);
    }

    fn send(&mut self, message: BrowserMessage) {
        self.state.update(message);
        self.frame(Vec::new());
    }

    fn field(&mut self) -> Rectangle {
        let cache = std::mem::take(&mut self.cache);
        let mut ui = UserInterface::build(ui::view(&self.state), SIZE, cache, &mut self.renderer);
        let mut found = FieldBounds(None);
        ui.operate(&self.renderer, &mut found);
        self.cache = ui.into_cache();
        found.0.expect("the name field is on screen")
    }

    fn clicks(&mut self, at: Point, count: usize) {
        self.cursor = mouse::Cursor::Available(at);
        self.frame(vec![Event::Mouse(mouse::Event::CursorMoved { position: at })]);
        for _ in 0..count {
            self.frame(vec![Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))]);
            self.frame(vec![Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))]);
        }
    }

    fn press(&mut self, key: Key, text: Option<&str>) {
        self.frame(vec![Event::Keyboard(keyboard::Event::KeyPressed {
            key: key.clone(),
            modified_key: key,
            physical_key: key::Physical::Unidentified(key::NativeCode::Unidentified),
            location: keyboard::Location::Standard,
            modifiers: Modifiers::empty(),
            text: text.map(Into::into),
            repeat: false,
        })]);
    }

    fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            let s = c.to_string();
            self.press(Key::Character(s.as_str().into()), Some(&s));
        }
    }

    fn rename(&mut self, file: &str) {
        let path = self.folder.join(file);
        self.send(BrowserMessage::StartRename(path));
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
        let _ = std::fs::remove_file(self.folder.with_extension("json"));
    }
}

#[test]
fn a_rename_starts_with_the_whole_name_selected_so_typing_replaces_it() {
    let mut session = Session::new("rename-selected", &[("Plans for the week.md", "# Plans for the week\n")]);
    session.rename("Plans for the week.md");
    session.type_text("x");
    is(session.state.rename_text.as_str(), "x", "typing into a rename that has just started")
        .expect("the whole name was selected, so the typing replaced it");

    let mut session = Session::new("rename-clicked", &[("Plans for the week.md", "# Plans for the week\n")]);
    session.rename("Plans for the week.md");
    let field = session.field();
    session.clicks(Point::new(field.x + 2.0, field.center_y()), 1);
    session.type_text("x");
    is(session.state.rename_text.as_str(), "x", "typing after one click at the start of the name")
        .expect_err("one click puts the caret at the start, so the typing goes in front of the name");
}

#[test]
fn a_double_click_in_the_name_selects_the_word_under_it() {
    let mut session = Session::new("double-click", &[("Plans for the week.md", "# Plans for the week\n")]);
    session.rename("Plans for the week.md");
    let field = session.field();
    session.clicks(Point::new(field.x + 2.0, field.center_y()), 2);
    session.type_text("x");
    is(session.state.rename_text.as_str(), "x for the week", "typing after a double-click on the first word")
        .expect("the double-click selected the first word, so the typing replaced it");

    let mut session = Session::new("single-click", &[("Plans for the week.md", "# Plans for the week\n")]);
    session.rename("Plans for the week.md");
    let field = session.field();
    session.clicks(Point::new(field.x + 2.0, field.center_y()), 1);
    session.type_text("x");
    is(session.state.rename_text.as_str(), "x for the week", "typing after a single click on the first word")
        .expect_err("a single click selects nothing, so the typing goes in front of the word");
}

#[test]
fn escape_leaves_a_document_as_it_was_and_enter_renames_and_retitles_it() {
    let mut session = Session::new("escape", &[("Old.md", "# Old\nbody\n")]);
    session.rename("Old.md");
    session.type_text("New");
    session.press(Key::Named(key::Named::Escape), None);
    let folder = session.folder.clone();
    let escaped = (session.state.renaming.clone(), std::fs::read_to_string(folder.join("Old.md")).ok(), session.state.moved.clone());
    is(escaped, (None, Some("# Old\nbody\n".to_string()), Vec::new()), "a rename typed and then escaped")
        .expect("the field closes, and the document keeps its name and title");

    let mut session = Session::new("enter", &[("Old.md", "# Old\nbody\n")]);
    session.rename("Old.md");
    session.type_text("New");
    session.press(Key::Named(key::Named::Enter), None);
    let folder = session.folder.clone();
    let entered = (session.state.renaming.clone(), std::fs::read_to_string(folder.join("New.md")).ok(), session.state.moved.clone());
    is(
        entered,
        (None, Some("# New\nbody\n".to_string()), vec![(folder.join("Old.md"), folder.join("New.md"))]),
        "a rename typed and then entered",
    )
    .expect("the document takes the new name and title, and the move is queued for open editors");
}

#[test]
fn a_new_document_is_named_as_it_is_made_and_opens_once_named() {
    let mut session = Session::new("new-document", &[]);
    session.send(BrowserMessage::NewDocument);
    session.type_text("Groceries");
    session.press(Key::Named(key::Named::Enter), None);
    let folder = session.folder.clone();
    let made = (session.state.take_pending_open(), std::fs::read_to_string(folder.join("Groceries.md")).ok());
    is(made, (Some(folder.join("Groceries.md")), Some("# Groceries\n".to_string())), "a new document named Groceries")
        .expect("the new document is titled with its name and opens once it has one");

    let mut session = Session::new("renamed-existing", &[("Old.md", "# Old\n")]);
    session.rename("Old.md");
    session.type_text("Groceries");
    session.press(Key::Named(key::Named::Enter), None);
    let folder = session.folder.clone();
    let renamed = (session.state.take_pending_open(), std::fs::read_to_string(folder.join("Groceries.md")).ok());
    is(renamed, (Some(folder.join("Groceries.md")), Some("# Groceries\n".to_string())), "an existing document renamed Groceries")
        .expect_err("renaming a document that already existed does not open it");
}
