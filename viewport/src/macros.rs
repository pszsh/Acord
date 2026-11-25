use std::time::{Duration, Instant};

use iced_wgpu::core::keyboard::{self, key::Named, Key, Modifiers};
use iced_wgpu::core::Event;

use crate::dock::Place;

const TAP_HELD: Duration = Duration::from_millis(300);
const TAP_GAP: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Editor,
    Live,
    View,
    SourceView,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Macro {
    Terminal(Place),
    Files,
    Mode(Mode),
    Search { back: bool, pattern: String },
    Match { back: bool },
    Top,
    Bottom,
    Line(usize),
    Save,
    ClearSearch,
    Undo,
    CutLine,
    CopyLine,
    PutLine,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fed {
    Passed,
    Taken,
    Ran(Macro),
}

#[derive(Clone, Copy)]
enum Takes {
    Nothing(fn() -> Macro),
    Text(fn(&str) -> Result<Macro, String>),
}

#[derive(Clone, Copy)]
pub struct Entry {
    pub keys: &'static str,
    pub shown: &'static str,
    pub name: &'static str,
    takes: Takes,
}

const fn now(keys: &'static str, name: &'static str, ran: fn() -> Macro) -> Entry {
    Entry { keys, shown: keys, name, takes: Takes::Nothing(ran) }
}

const fn text(keys: &'static str, shown: &'static str, name: &'static str, ran: fn(&str) -> Result<Macro, String>) -> Entry {
    Entry { keys, shown, name, takes: Takes::Text(ran) }
}

fn search(back: bool, pattern: &str) -> Result<Macro, String> {
    match pattern.is_empty() {
        true => Err(String::from("Type a pattern to search for.")),
        false => Ok(Macro::Search { back, pattern: pattern.to_string() }),
    }
}

fn line(number: &str) -> Result<Macro, String> {
    match number.trim().parse::<usize>() {
        Ok(n) if n > 0 => Ok(Macro::Line(n)),
        _ => Err(format!("{number} is not a line number.")),
    }
}

pub const MACROS: [Entry; 20] = [
    now("t", "Terminal in the bottom pane", || Macro::Terminal(Place::Bottom)),
    now("T", "Terminal in the side pane", || Macro::Terminal(Place::Side)),
    now("f", "File tree", || Macro::Files),
    now("i", "Editor mode", || Macro::Mode(Mode::Editor)),
    now("l", "Live mode", || Macro::Mode(Mode::Live)),
    now("v", "View mode", || Macro::Mode(Mode::View)),
    now("V", "View mode on the source, without typing", || Macro::Mode(Mode::SourceView)),
    text("/", "/pattern/flags", "Search forward", |p| search(false, p)),
    text("?", "?pattern/flags", "Search backward", |p| search(true, p)),
    now("n", "Next match", || Macro::Match { back: false }),
    now("N", "Previous match", || Macro::Match { back: true }),
    now("gg", "Top of the document", || Macro::Top),
    now("G", "End of the document", || Macro::Bottom),
    now(":w", "Save", || Macro::Save),
    now(":noh", "Clear the search highlights", || Macro::ClearSearch),
    text(":", ":line", "Go to a line", line),
    now("u", "Undo", || Macro::Undo),
    now("dd", "Cut the line", || Macro::CutLine),
    now("yy", "Copy the line", || Macro::CopyLine),
    now("p", "Put the line below", || Macro::PutLine),
];

impl Entry {
    fn takes_text(&self) -> bool {
        matches!(self.takes, Takes::Text(_))
    }

    fn alive(&self, typed: &str) -> bool {
        self.keys.starts_with(typed) || (self.takes_text() && typed.starts_with(self.keys))
    }
}

fn exact(typed: &str) -> Option<fn() -> Macro> {
    MACROS.iter().find(|entry| entry.keys == typed).and_then(|entry| match entry.takes {
        Takes::Nothing(ran) => Some(ran),
        Takes::Text(_) => None,
    })
}

fn longer_than(typed: &str) -> bool {
    MACROS.iter().any(|entry| !entry.takes_text() && entry.keys.len() > typed.len() && entry.keys.starts_with(typed))
}

fn written(typed: &str) -> Option<Result<Macro, String>> {
    if let Some(ran) = exact(typed) {
        return Some(Ok(ran()));
    }
    let entry = MACROS.iter().filter(|entry| entry.takes_text() && typed.starts_with(entry.keys)).max_by_key(|entry| entry.keys.len())?;
    Some(match entry.takes {
        Takes::Text(ran) => ran(&typed[entry.keys.len()..]),
        Takes::Nothing(ran) => Ok(ran()),
    })
}

#[derive(Debug, Default)]
pub struct Macros {
    option_down: Option<Instant>,
    last_tap: Option<Instant>,
    on: bool,
    typed: String,
    waits: bool,
    waits_by_default: bool,
    shift_down: Option<Instant>,
    note: Option<String>,
}

fn is_modifier(key: &Key) -> bool {
    matches!(
        key,
        Key::Named(
            Named::Alt
                | Named::AltGraph
                | Named::Shift
                | Named::Control
                | Named::Super
                | Named::Meta
                | Named::Hyper
                | Named::CapsLock
                | Named::Fn
                | Named::FnLock
        )
    )
}

fn key_name(key: &Key) -> String {
    match key {
        Key::Character(c) => c.to_string(),
        Key::Named(named) => format!("{named:?}"),
        Key::Unidentified => String::from("?"),
    }
}

impl Macros {
    pub fn on(&self) -> bool {
        self.on
    }

    pub fn wait_for_enter(&mut self, waits: bool) {
        self.waits_by_default = waits;
    }

    pub fn status(&self) -> Option<String> {
        match (self.on, self.waits) {
            (true, false) => Some(format!("Macro › {}", self.typed)),
            (true, true) => Some(format!("Macro, Enter runs › {}", self.typed)),
            (false, _) => self.note.clone(),
        }
    }

    pub fn listing(&self) -> Vec<&'static Entry> {
        match self.on {
            true => MACROS.iter().filter(|entry| entry.alive(&self.typed)).collect(),
            false => Vec::new(),
        }
    }

    pub fn say(&mut self, note: String) {
        self.note = Some(note);
    }

    pub fn begin_with(&mut self, typed: &str) {
        self.enter();
        self.typed = typed.to_string();
    }

    fn enter(&mut self) {
        self.on = true;
        self.typed.clear();
        self.waits = self.waits_by_default;
        self.note = None;
    }

    fn leave(&mut self) {
        self.on = false;
        self.typed.clear();
        self.shift_down = None;
    }

    pub fn feed(&mut self, event: &Event, at: Instant) -> Fed {
        match event {
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                self.modifiers(*modifiers, at);
                Fed::Passed
            }
            Event::Keyboard(keyboard::Event::KeyPressed { modified_key, .. }) => self.pressed(modified_key, at),
            Event::Keyboard(keyboard::Event::KeyReleased { key: Key::Named(Named::Shift), .. }) if self.on => {
                self.shift_released(at);
                Fed::Taken
            }
            Event::Keyboard(keyboard::Event::KeyReleased { key, .. }) if self.on && !is_modifier(key) => Fed::Taken,
            _ => Fed::Passed,
        }
    }

    fn shift_released(&mut self, at: Instant) {
        if let Some(down) = self.shift_down.take()
            && at.duration_since(down) <= TAP_HELD
        {
            self.waits = !self.waits;
        }
    }

    fn modifiers(&mut self, modifiers: Modifiers, at: Instant) {
        if modifiers == Modifiers::ALT {
            self.option_down.get_or_insert(at);
            return;
        }
        let Some(down) = self.option_down.take() else { return };
        if !modifiers.is_empty() || at.duration_since(down) > TAP_HELD {
            self.last_tap = None;
            return;
        }
        self.tap(at);
    }

    fn tap(&mut self, at: Instant) {
        if self.on {
            self.leave();
            return;
        }
        match self.last_tap.take() {
            Some(previous) if at.duration_since(previous) <= TAP_GAP => self.enter(),
            _ => self.last_tap = Some(at),
        }
    }

    fn pressed(&mut self, key: &Key, at: Instant) -> Fed {
        if is_modifier(key) {
            if self.on && *key == Key::Named(Named::Shift) {
                self.shift_down = Some(at);
            }
            return match self.on {
                true => Fed::Taken,
                false => Fed::Passed,
            };
        }
        self.option_down = None;
        self.last_tap = None;
        if !self.on {
            self.note = None;
            return Fed::Passed;
        }
        self.shift_down = None;
        match key {
            Key::Named(Named::Escape) => {
                self.leave();
                Fed::Taken
            }
            Key::Named(Named::Backspace) => {
                if self.typed.pop().is_none() {
                    self.leave();
                }
                Fed::Taken
            }
            Key::Named(Named::Enter) => self.finish(),
            Key::Named(Named::Space) => self.typing(" "),
            Key::Character(typed) => self.typing(typed),
            _ => self.refuse(key_name(key)),
        }
    }

    fn typing(&mut self, typed: &str) -> Fed {
        self.typed.push_str(typed);
        if !MACROS.iter().any(|entry| entry.alive(&self.typed)) {
            return self.refuse(self.typed.clone());
        }
        match (self.waits, exact(&self.typed)) {
            (false, Some(ran)) if !longer_than(&self.typed) => {
                self.leave();
                Fed::Ran(ran())
            }
            _ => Fed::Taken,
        }
    }

    fn finish(&mut self) -> Fed {
        let typed = std::mem::take(&mut self.typed);
        self.leave();
        match written(&typed) {
            Some(Ok(ran)) => Fed::Ran(ran),
            Some(Err(why)) => {
                self.note = Some(why);
                Fed::Taken
            }
            None => self.refuse(typed),
        }
    }

    fn refuse(&mut self, typed: String) -> Fed {
        self.leave();
        self.note = Some(format!("No macro for {typed}"));
        Fed::Taken
    }
}

fn key_event(key: Key, pressed: bool) -> Event {
    let physical_key = keyboard::key::Physical::Unidentified(keyboard::key::NativeCode::Unidentified);
    let location = keyboard::Location::Standard;
    Event::Keyboard(match pressed {
        true => keyboard::Event::KeyPressed { key: key.clone(), modified_key: key, physical_key, location, modifiers: Modifiers::empty(), text: None, repeat: false },
        false => keyboard::Event::KeyReleased { key: key.clone(), modified_key: key, physical_key, location, modifiers: Modifiers::empty() },
    })
}

fn in_macro_mode(waits_by_default: bool) -> (Macros, Instant) {
    let start = Instant::now();
    let mut macros = Macros::default();
    macros.wait_for_enter(waits_by_default);
    for (down, up) in [(0, 60), (120, 180)] {
        macros.feed(&Event::Keyboard(keyboard::Event::ModifiersChanged(Modifiers::ALT)), start + Duration::from_millis(down));
        macros.feed(&Event::Keyboard(keyboard::Event::ModifiersChanged(Modifiers::empty())), start + Duration::from_millis(up));
    }
    (macros, start + Duration::from_millis(300))
}

fn typed_through(macros: &mut Macros, at: Instant, keys: &str) -> Vec<Fed> {
    keys.chars().map(|c| macros.feed(&key_event(Key::Character(c.to_string().into()), true), at)).collect()
}

fn listed_after(typed: &str) -> Vec<&'static str> {
    let (mut macros, at) = in_macro_mode(false);
    typed_through(&mut macros, at, typed);
    macros.listing().into_iter().map(|entry| entry.keys).collect()
}

fn listing_is(typed: &str, wanted: &[&str]) -> Result<(), String> {
    let got = listed_after(typed);
    match got == wanted {
        true => Ok(()),
        false => Err(format!("after typing {typed:?} in macro mode the list held {got:?}, wanted {wanted:?}")),
    }
}

#[sapling::seed(macros::Macros::feed)]
fn each_key_typed_drops_the_macros_it_no_longer_leads_to() -> Result<(), String> {
    listing_is("g", &["gg"])?;
    listing_is(":", &[":w", ":noh", ":"])?;
    listing_is(":4", &[":"])
}

#[sapling::breaks(each_key_typed_drops_the_macros_it_no_longer_leads_to)]
fn before_a_key_is_typed_every_macro_is_listed() -> Result<(), String> {
    listing_is("", &["gg"])
}

fn t_then_enter(waits_by_default: bool, tap_shift: bool) -> (Fed, Fed) {
    let (mut macros, at) = in_macro_mode(waits_by_default);
    if tap_shift {
        macros.feed(&key_event(Key::Named(Named::Shift), true), at);
        macros.feed(&key_event(Key::Named(Named::Shift), false), at + Duration::from_millis(80));
    }
    let t = macros.feed(&key_event(Key::Character("t".into()), true), at + Duration::from_millis(200));
    let enter = macros.feed(&key_event(Key::Named(Named::Enter), true), at + Duration::from_millis(220));
    (t, enter)
}

fn waits_for_enter(waits_by_default: bool, tap_shift: bool) -> Result<(), String> {
    let got = t_then_enter(waits_by_default, tap_shift);
    let wanted = (Fed::Taken, Fed::Ran(Macro::Terminal(Place::Bottom)));
    match got == wanted {
        true => Ok(()),
        false => Err(format!("with Enter waited on by default {waits_by_default} and Shift tapped {tap_shift}, t then Enter gave {got:?}, wanted {wanted:?}")),
    }
}

#[sapling::seed(each_key_typed_drops_the_macros_it_no_longer_leads_to)]
fn a_shift_tap_makes_a_macro_wait_for_enter_and_the_setting_turns_that_around() -> Result<(), String> {
    waits_for_enter(false, true)?;
    waits_for_enter(true, false)
}

#[sapling::breaks(a_shift_tap_makes_a_macro_wait_for_enter_and_the_setting_turns_that_around)]
fn without_a_shift_tap_a_macro_runs_as_it_is_typed() -> Result<(), String> {
    waits_for_enter(false, false)
}

fn written_runs(typed: &str, wanted: Fed) -> Result<(), String> {
    let (mut macros, at) = in_macro_mode(false);
    typed_through(&mut macros, at, typed);
    let got = macros.feed(&key_event(Key::Named(Named::Enter), true), at);
    match got == wanted {
        true => Ok(()),
        false => Err(format!("{typed} then Enter gave {got:?}, wanted {wanted:?}")),
    }
}

#[sapling::seed(each_key_typed_drops_the_macros_it_no_longer_leads_to)]
fn a_macro_that_takes_text_runs_on_what_follows_it() -> Result<(), String> {
    written_runs("/a[b-c]/i", Fed::Ran(Macro::Search { back: false, pattern: String::from("a[b-c]/i") }))?;
    written_runs(":12", Fed::Ran(Macro::Line(12)))
}

#[sapling::breaks(a_macro_that_takes_text_runs_on_what_follows_it)]
fn a_line_that_is_not_a_number_runs_nothing() -> Result<(), String> {
    written_runs(":x", Fed::Ran(Macro::Line(0)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced_wgpu::core::keyboard::key::{Code, Physical};
    use iced_wgpu::core::keyboard::Location;

    fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
        if got == wanted {
            return Ok(());
        }
        Err(format!("{what}: got {got:?}, wanted {wanted:?}"))
    }

    fn modifiers(m: Modifiers) -> Event {
        Event::Keyboard(keyboard::Event::ModifiersChanged(m))
    }

    fn press(key: Key) -> Event {
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: key.clone(),
            modified_key: key,
            physical_key: Physical::Code(Code::KeyT),
            location: Location::Standard,
            modifiers: Modifiers::empty(),
            text: None,
            repeat: false,
        })
    }

    fn typed(c: &str) -> Event {
        press(Key::Character(c.into()))
    }

    struct Clock {
        start: Instant,
    }

    impl Clock {
        fn at(&self, ms: u64) -> Instant {
            self.start + Duration::from_millis(ms)
        }
    }

    fn tap(macros: &mut Macros, clock: &Clock, down: u64, up: u64) {
        macros.feed(&modifiers(Modifiers::ALT), clock.at(down));
        macros.feed(&modifiers(Modifiers::empty()), clock.at(up));
    }

    fn entered(gap_ms: u64) -> bool {
        let clock = Clock { start: Instant::now() };
        let mut macros = Macros::default();
        tap(&mut macros, &clock, 0, 80);
        tap(&mut macros, &clock, 80 + gap_ms, 160 + gap_ms);
        macros.on()
    }

    #[test]
    fn two_taps_of_option_close_together_enter_macro_mode_and_two_far_apart_do_not() {
        is((entered(150), entered(700)), (true, false), "two taps 150 ms apart, then 700 ms apart")
            .expect("taps within 500 ms of each other enter macro mode, and taps further apart are each a first tap");
    }

    mod from_two_taps_of_option_close_together_enter_macro_mode_and_two_far_apart_do_not {
        use super::*;

        fn on_after(first_tap: impl Fn(&mut Macros, &Clock)) -> bool {
            let clock = Clock { start: Instant::now() };
            let mut macros = Macros::default();
            first_tap(&mut macros, &clock);
            tap(&mut macros, &clock, 500, 560);
            macros.on()
        }

        #[test]
        fn an_option_held_too_long_is_no_tap_and_a_short_one_is() {
            let held = on_after(|m, c| tap(m, c, 0, 400));
            let short = on_after(|m, c| tap(m, c, 200, 400));
            is((held, short), (false, true), "Option held 400 ms then tapped, then held 200 ms then tapped")
                .expect("an Option held past 300 ms is no tap, so the next tap is only a first one");
        }

        #[test]
        fn option_pressed_with_another_key_is_no_tap_and_option_alone_is() {
            let chorded = on_after(|m, c| {
                m.feed(&modifiers(Modifiers::ALT), c.at(300));
                m.feed(&typed("b"), c.at(320));
                m.feed(&modifiers(Modifiers::empty()), c.at(340));
            });
            let alone = on_after(|m, c| tap(m, c, 300, 340));
            is((chorded, alone), (false, true), "Option with b between its press and release, then Option alone")
                .expect("Option used as a modifier is no tap, and the same timing with no key between is");
        }

        fn in_mode() -> (Macros, Clock) {
            let clock = Clock { start: Instant::now() };
            let mut macros = Macros::default();
            tap(&mut macros, &clock, 0, 60);
            tap(&mut macros, &clock, 120, 180);
            (macros, clock)
        }

        #[test]
        fn t_opens_the_terminal_at_the_bottom_capital_t_at_the_side_and_f_the_file_tree_and_each_leaves_the_mode() {
            let ran = |key: &str| {
                let (mut macros, clock) = in_mode();
                let fed = macros.feed(&typed(key), clock.at(300));
                (fed, macros.on())
            };
            is(
                (ran("t"), ran("T"), ran("f")),
                ((Fed::Ran(Macro::Terminal(Place::Bottom)), false), (Fed::Ran(Macro::Terminal(Place::Side)), false), (Fed::Ran(Macro::Files), false)),
                "t, then T, then f, each typed in macro mode",
            )
            .expect("lowercase t is the bottom pane, uppercase T the side pane and f the file tree, and running any of them ends macro mode");
        }

        #[test]
        fn shift_held_to_type_a_capital_stays_in_the_mode_and_a_key_with_no_macro_leaves_and_is_named() {
            let (mut macros, clock) = in_mode();
            let shift = macros.feed(&press(Key::Named(Named::Shift)), clock.at(300));
            let still_on = macros.on();
            let q = macros.feed(&typed("q"), clock.at(320));
            is(
                (shift, still_on, q, macros.on(), macros.status()),
                (Fed::Taken, true, Fed::Taken, false, Some(String::from("No macro for q"))),
                "Shift pressed in macro mode, then q",
            )
            .expect("a modifier on its way to a capital keeps the mode, and a key that is no macro ends it and says which key");
        }

        #[test]
        fn outside_the_mode_every_key_reaches_the_document() {
            let clock = Clock { start: Instant::now() };
            let mut macros = Macros::default();
            tap(&mut macros, &clock, 0, 60);
            is(macros.feed(&typed("t"), clock.at(100)), Fed::Passed, "t typed after a single tap")
                .expect("one tap is not macro mode, so t is the document's");
        }
    }
}
