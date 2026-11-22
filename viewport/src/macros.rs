use std::time::{Duration, Instant};

use iced_wgpu::core::keyboard::{self, key::Named, Key, Modifiers};
use iced_wgpu::core::Event;

use crate::dock::Place;

const TAP_HELD: Duration = Duration::from_millis(300);
const TAP_GAP: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Macro {
    Terminal(Place),
    Files,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fed {
    Passed,
    Taken,
    Ran(Macro),
}

#[derive(Debug, Default)]
pub struct Macros {
    option_down: Option<Instant>,
    last_tap: Option<Instant>,
    on: bool,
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

pub const MACROS: [(&str, Macro); 3] = [
    ("t", Macro::Terminal(Place::Bottom)),
    ("T", Macro::Terminal(Place::Side)),
    ("f", Macro::Files),
];

impl Macro {
    pub fn name(self) -> &'static str {
        match self {
            Macro::Terminal(Place::Bottom) => "Terminal in the bottom pane",
            Macro::Terminal(Place::Side) => "Terminal in the side pane",
            Macro::Files => "File tree",
        }
    }
}

fn macro_for(key: &Key) -> Option<Macro> {
    let Key::Character(typed) = key else { return None };
    MACROS.iter().find(|(name, _)| typed.as_str() == *name).map(|(_, ran)| *ran)
}

impl Macros {
    pub fn on(&self) -> bool {
        self.on
    }

    pub fn status(&self) -> Option<String> {
        match self.on {
            true => Some(String::from("Macro ›")),
            false => self.note.clone(),
        }
    }

    pub fn say(&mut self, note: String) {
        self.note = Some(note);
    }

    pub fn feed(&mut self, event: &Event, at: Instant) -> Fed {
        match event {
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                self.modifiers(*modifiers, at);
                Fed::Passed
            }
            Event::Keyboard(keyboard::Event::KeyPressed { modified_key, .. }) => self.pressed(modified_key),
            Event::Keyboard(keyboard::Event::KeyReleased { key, .. }) if self.on && !is_modifier(key) => Fed::Taken,
            _ => Fed::Passed,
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
            self.on = false;
            return;
        }
        match self.last_tap.take() {
            Some(previous) if at.duration_since(previous) <= TAP_GAP => {
                self.on = true;
                self.note = None;
            }
            _ => self.last_tap = Some(at),
        }
    }

    fn pressed(&mut self, key: &Key) -> Fed {
        if is_modifier(key) {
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
        self.on = false;
        if let Key::Named(Named::Escape) = key {
            return Fed::Taken;
        }
        match macro_for(key) {
            Some(ran) => Fed::Ran(ran),
            None => {
                self.note = Some(format!("No macro for {}", key_name(key)));
                Fed::Taken
            }
        }
    }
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
