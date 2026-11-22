mod colors;
pub mod keys;
mod view;

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use alacritty_terminal::event::{Event as PtyEvent, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point as GridPoint, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{self, Config, Term, TermMode};
use alacritty_terminal::tty;
use iced_wgpu::core::Size;

pub use view::{TerminalMessage, TerminalView};

pub type Waker = Arc<dyn Fn() + Send + Sync>;

const START_COLUMNS: u16 = 80;
const START_LINES: u16 = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cells {
    pub columns: u16,
    pub lines: u16,
}

impl Dimensions for Cells {
    fn total_lines(&self) -> usize {
        self.lines as usize
    }

    fn screen_lines(&self) -> usize {
        self.lines as usize
    }

    fn columns(&self) -> usize {
        self.columns as usize
    }
}

impl Cells {
    fn window(self, cell: Size) -> WindowSize {
        WindowSize {
            num_lines: self.lines,
            num_cols: self.columns,
            cell_width: cell.width.round() as u16,
            cell_height: cell.height.round() as u16,
        }
    }
}

struct Shared {
    fresh: AtomicBool,
    exited: AtomicBool,
    replies: Mutex<Vec<String>>,
    wake: Waker,
}

#[derive(Clone)]
pub struct Listener(Arc<Shared>);

impl EventListener for Listener {
    fn send_event(&self, event: PtyEvent) {
        match event {
            PtyEvent::Wakeup => self.0.fresh.store(true, Ordering::Release),
            PtyEvent::PtyWrite(reply) => self.0.replies.lock().unwrap_or_else(PoisonError::into_inner).push(reply),
            PtyEvent::Exit | PtyEvent::ChildExit(_) => self.0.exited.store(true, Ordering::Release),
            _ => return,
        }
        (self.0.wake)();
    }
}

pub struct Terminal {
    term: Arc<FairMutex<Term<Listener>>>,
    sender: EventLoopSender,
    shared: Arc<Shared>,
    cells: Cells,
}

fn environment() -> HashMap<String, String> {
    HashMap::from([
        (String::from("TERM"), String::from("xterm-256color")),
        (String::from("COLORTERM"), String::from("truecolor")),
    ])
}

impl Terminal {
    pub fn spawn(folder: &Path, wake: Waker) -> std::io::Result<Terminal> {
        Terminal::running(None, folder, wake)
    }

    fn running(shell: Option<tty::Shell>, folder: &Path, wake: Waker) -> std::io::Result<Terminal> {
        let cells = Cells { columns: START_COLUMNS, lines: START_LINES };
        let options = tty::Options {
            shell,
            working_directory: Some(folder.to_path_buf()),
            drain_on_exit: true,
            env: environment(),
            #[cfg(target_os = "windows")]
            escape_args: false,
        };
        let pty = tty::new(&options, cells.window(Size::new(8.0, 16.0)), 0)?;
        let shared = Arc::new(Shared {
            fresh: AtomicBool::new(true),
            exited: AtomicBool::new(false),
            replies: Mutex::new(Vec::new()),
            wake,
        });
        let listener = Listener(shared.clone());
        let term = Arc::new(FairMutex::new(Term::new(Config::default(), &cells, listener.clone())));
        let reader = EventLoop::new(term.clone(), listener, pty, true, false)?;
        let sender = reader.channel();
        reader.spawn();
        Ok(Terminal { term, sender, shared, cells })
    }

    pub fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        let bytes = bytes.into();
        if bytes.is_empty() {
            return;
        }
        let mut term = self.term.lock();
        term.scroll_display(Scroll::Bottom);
        term.selection = None;
        drop(term);
        let _ = self.sender.send(Msg::Input(bytes));
    }

    pub fn paste(&self, text: &str) {
        let bracketed = self.mode().contains(TermMode::BRACKETED_PASTE);
        let bytes = keys::pasted(text, bracketed);
        self.write(bytes);
    }

    pub fn resize(&mut self, cells: Cells, cell: Size) {
        if cells == self.cells || cells.columns == 0 || cells.lines == 0 {
            return;
        }
        self.cells = cells;
        self.term.lock().resize(cells);
        let _ = self.sender.send(Msg::Resize(cells.window(cell)));
    }

    pub fn cells(&self) -> Cells {
        self.cells
    }

    pub fn is_fresh(&self) -> bool {
        self.shared.fresh.load(Ordering::Acquire)
    }

    pub fn take_fresh(&self) -> bool {
        self.shared.fresh.swap(false, Ordering::AcqRel)
    }

    pub fn exited(&self) -> bool {
        self.shared.exited.load(Ordering::Acquire)
    }

    pub fn answer_queries(&self) {
        let replies = std::mem::take(&mut *self.shared.replies.lock().unwrap_or_else(PoisonError::into_inner));
        for reply in replies {
            let _ = self.sender.send(Msg::Input(Cow::Owned(reply.into_bytes())));
        }
    }

    pub fn mode(&self) -> TermMode {
        *self.term.lock().mode()
    }

    pub fn scroll(&self, lines: i32) {
        self.term.lock().scroll_display(Scroll::Delta(lines));
    }

    fn grid_point(term: &Term<Listener>, row: usize, column: usize) -> GridPoint {
        let offset = term.grid().display_offset();
        let last = term.columns().saturating_sub(1);
        term::viewport_to_point(offset, GridPoint::new(row, Column(column.min(last))))
    }

    pub fn select_from(&self, row: usize, column: usize, side: Side) {
        let mut term = self.term.lock();
        let point = Terminal::grid_point(&term, row, column);
        term.selection = Some(Selection::new(SelectionType::Simple, point, side));
    }

    pub fn select_to(&self, row: usize, column: usize, side: Side) {
        let mut term = self.term.lock();
        let point = Terminal::grid_point(&term, row, column);
        if let Some(selection) = term.selection.as_mut() {
            selection.update(point, side);
        }
    }

    pub fn selected(&self) -> Option<String> {
        self.term.lock().selection_to_string().filter(|text| !text.is_empty())
    }

    pub fn screen_text(&self) -> Vec<String> {
        let term = self.term.lock();
        let grid = term.grid();
        (0..term.screen_lines())
            .map(|row| {
                let line = Line(row as i32);
                let text: String = (0..term.columns()).map(|column| grid[line][Column(column)].c).collect();
                text.trim_end().to_string()
            })
            .collect()
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.sender.send(Msg::Shutdown);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        if got == wanted {
            return Ok(());
        }
        Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
    }

    fn settled(terminal: &Terminal, until: impl Fn(&[String]) -> bool) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let screen = terminal.screen_text();
            if until(&screen) || Instant::now() > deadline {
                return screen;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[cfg(unix)]
    #[test]
    fn what_is_typed_into_the_shell_runs_and_its_output_lands_on_the_screen() {
        let shell = tty::Shell::new(String::from("/bin/sh"), Vec::new());
        let terminal = Terminal::running(Some(shell), Path::new("/"), Arc::new(|| {})).expect("a shell starts in a terminal");
        let printed = |lines: &[String]| lines.iter().any(|line| line == "acord-terminal");
        let before = printed(&terminal.screen_text());
        terminal.write(b"printf 'acord%s\\n' -terminal\r".as_slice());
        let after = printed(&settled(&terminal, printed));
        is((before, after), (false, true), "a line reading acord-terminal, before the command is typed and after")
            .expect("the typed command reaches the shell through the PTY, and its output, which its echo never spells, is parsed onto the grid");
    }
}
