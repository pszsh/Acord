use iced_wgpu::core::keyboard::{self, key::Named, Key};
use iced_wgpu::core::{mouse, touch, Event};
use winit::event::WindowEvent;
use winit::keyboard::ModifiersState;

pub fn events(event: &WindowEvent, scale: f32, modifiers: ModifiersState) -> Vec<Event> {
    match convert(event, scale, modifiers) {
        Some(Event::Keyboard(keys)) => vec![Event::Keyboard(commanded_keys(keys))],
        Some(Event::Touch(finger)) => pointed(finger),
        Some(Event::Window(_)) | None => Vec::new(),
        Some(other) => vec![other],
    }
}

#[cfg(not(target_os = "ios"))]
fn convert(event: &WindowEvent, scale: f32, modifiers: ModifiersState) -> Option<Event> {
    iced_winit::conversion::window_event(event.clone(), scale, modifiers)
}

#[cfg(target_os = "ios")]
fn convert(event: &WindowEvent, scale: f32, _modifiers: ModifiersState) -> Option<Event> {
    use iced_wgpu::core::{Point, SmolStr};
    use winit::event::{ElementState, TouchPhase};
    match event {
        WindowEvent::Touch(finger) => {
            let at = finger.location.to_logical::<f32>(scale as f64);
            let (id, position) = (touch::Finger(finger.id), Point::new(at.x, at.y));
            Some(Event::Touch(match finger.phase {
                TouchPhase::Started => touch::Event::FingerPressed { id, position },
                TouchPhase::Moved => touch::Event::FingerMoved { id, position },
                TouchPhase::Ended => touch::Event::FingerLifted { id, position },
                TouchPhase::Cancelled => touch::Event::FingerLost { id, position },
            }))
        }
        WindowEvent::KeyboardInput { event, .. } => {
            let key = match &event.logical_key {
                winit::keyboard::Key::Character(typed) if matches!(typed.as_str(), "\n" | "\r") => Key::Named(Named::Enter),
                winit::keyboard::Key::Character(typed) => Key::Character(SmolStr::new(typed.as_str())),
                winit::keyboard::Key::Named(winit::keyboard::NamedKey::Backspace) => Key::Named(Named::Backspace),
                _ => return None,
            };
            let physical_key = keyboard::key::Physical::Unidentified(keyboard::key::NativeCode::Unidentified);
            let location = keyboard::Location::Standard;
            let modifiers = keyboard::Modifiers::empty();
            Some(Event::Keyboard(match event.state {
                ElementState::Pressed => keyboard::Event::KeyPressed {
                    text: event.text.as_ref().map(|t| SmolStr::new(t.as_str())),
                    modified_key: key.clone(),
                    key,
                    physical_key,
                    location,
                    modifiers,
                    repeat: false,
                },
                ElementState::Released => keyboard::Event::KeyReleased { modified_key: key.clone(), key, physical_key, location, modifiers },
            }))
        }
        _ => None,
    }
}

fn commanded(modifiers: keyboard::Modifiers) -> keyboard::Modifiers {
    match cfg!(target_os = "macos") || !modifiers.control() {
        true => modifiers,
        false => modifiers | keyboard::Modifiers::LOGO,
    }
}

fn typed(key: &Key, modifiers: keyboard::Modifiers) -> bool {
    let printable = matches!(key, Key::Character(_) | Key::Named(Named::Space));
    printable && !modifiers.logo() && !modifiers.control()
}

fn commanded_keys(keys: keyboard::Event) -> keyboard::Event {
    match keys {
        keyboard::Event::KeyPressed { key, modified_key, physical_key, location, modifiers, text, repeat } => {
            let modifiers = commanded(modifiers);
            let text = text.filter(|_| typed(&key, modifiers));
            keyboard::Event::KeyPressed { key, modified_key, physical_key, location, modifiers, text, repeat }
        }
        keyboard::Event::KeyReleased { key, modified_key, physical_key, location, modifiers } => {
            keyboard::Event::KeyReleased { key, modified_key, physical_key, location, modifiers: commanded(modifiers) }
        }
        keyboard::Event::ModifiersChanged(modifiers) => keyboard::Event::ModifiersChanged(commanded(modifiers)),
    }
}

fn pointed(finger: touch::Event) -> Vec<Event> {
    match finger {
        touch::Event::FingerPressed { position, .. } => vec![
            Event::Mouse(mouse::Event::CursorMoved { position }),
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        ],
        touch::Event::FingerMoved { position, .. } => vec![Event::Mouse(mouse::Event::CursorMoved { position })],
        touch::Event::FingerLifted { position, .. } | touch::Event::FingerLost { position, .. } => vec![
            Event::Mouse(mouse::Event::CursorMoved { position }),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ],
    }
}
