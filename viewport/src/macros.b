```rust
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

fn entered(waits_by_default: bool, tap_shift: bool) -> String {
    let (t, enter) = t_then_enter(waits_by_default, tap_shift);
    format!("{t:?} then {enter:?}")
}

fn ran(typed: &str) -> String {
    let (mut macros, at) = in_macro_mode(false);
    typed_through(&mut macros, at, typed);
    format!("{:?}", macros.feed(&key_event(Key::Named(Named::Enter), true), at))
}
```

seed Macros::feed {
    make listed_after("g") when ["gg"]
    make listed_after(":") when [":w", ":noh", ":"]
    make listed_after(":4") when [":"]
    break listed_after("") when ["gg"]

    seed Macros::wait_for_enter {
        make entered(false, true) when "Taken then Ran(Terminal(Bottom))"
        make entered(true, false) when "Taken then Ran(Terminal(Bottom))"
        break entered(false, false) when "Taken then Ran(Terminal(Bottom))"
    }

    seed Macros::feed {
        make ran("/a[b-c]/i") when "Ran(Search { back: false, pattern: \"a[b-c]/i\" })"
        make ran(":12") when "Ran(Line(12))"
        break ran(":x") when "Ran(Line(0))"
    }
}
