//! Timed key presses: a text file with lines like `1m10s SPACE 0.5s`
//!
//! Every line contains time since the last reset, a key and (optional) time the key is held for.
//! Times are counted in emulated frames, `RESET` starts the script from the beginning.

use bevy::prelude::KeyCode;

use crate::system::char_to_keycodes;

const FRAME_RATE: f64 = crate::FRAME_RATE;
const DEFAULT_HOLD: usize = 5;
/// protects against scripts doing nothing but resets
const MIN_RESET_TIME: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    Key {
        key_code: KeyCode,
        shift: bool,
        ctrl: bool,
    },
    /// bits as in `AtariSystem::update_consol`
    Consol(u8),
    /// bits 0-3: directions, 4: fire
    Joystick(u8),
    Shift,
    Reset,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub start: usize,
    /// the first frame with the key released
    pub end: usize,
    pub action: Action,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Script(Vec<Event>);

impl Script {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut events = vec![];
        for (n, line) in text.lines().enumerate() {
            let line = line.split('#').next().unwrap_or_default();
            let words = line.split_whitespace().collect::<Vec<_>>();
            if !words.is_empty() {
                events.push(parse_event(&words).map_err(|e| format!("line {}: {}", n + 1, e))?);
            }
        }
        Ok(Self(events))
    }

    pub fn is_reset(&self, frame: usize) -> bool {
        self.0
            .iter()
            .any(|e| e.start == frame && e.action == Action::Reset)
    }

    /// Something is pressed or released in the given frame
    pub fn is_changed(&self, frame: usize) -> bool {
        self.0.iter().any(|e| e.start == frame || e.end == frame)
    }

    /// Keyboard changes in the given frame, releases go first
    pub fn keys(&self, frame: usize) -> impl Iterator<Item = (KeyCode, bool, bool, bool)> + '_ {
        [false, true].into_iter().flat_map(move |pressed| {
            self.0.iter().filter_map(move |e| match e.action {
                Action::Key {
                    key_code,
                    shift,
                    ctrl,
                } if frame == if pressed { e.start } else { e.end } => {
                    Some((key_code, pressed, shift, ctrl))
                }
                _ => None,
            })
        })
    }

    /// Console keys, joystick and shift held in the given frame
    pub fn held(&self, frame: usize) -> (u8, u8, bool) {
        let (mut consol, mut joystick, mut is_shift) = (0, 0, false);
        for event in &self.0 {
            if (event.start..event.end).contains(&frame) {
                match event.action {
                    Action::Consol(bits) => consol |= bits,
                    Action::Joystick(bits) => joystick |= bits,
                    Action::Shift | Action::Key { shift: true, .. } => is_shift = true,
                    _ => (),
                }
            }
        }
        (consol, joystick, is_shift)
    }
}

fn parse_event(words: &[&str]) -> Result<Event, String> {
    let (time, key, hold) = match *words {
        [time, key] => (time, key, None),
        [time, key, hold] => (time, key, Some(hold)),
        _ => return Err("expected: <time> <key> [<hold time>]".to_string()),
    };
    let start = parse_time(time)?;
    let action = parse_key(key)?;
    if action == Action::Reset {
        if hold.is_some() {
            return Err("RESET cannot be held".to_string());
        }
        if start < MIN_RESET_TIME {
            return Err("RESET is allowed after 1s at least".to_string());
        }
    }
    let hold = match hold {
        Some(hold) => parse_time(hold)?.max(1),
        None => DEFAULT_HOLD,
    };
    Ok(Event {
        start,
        end: start + hold,
        action,
    })
}

/// `1m10s`, `2m`, `0.5s`: returns number of frames
fn parse_time(text: &str) -> Result<usize, String> {
    let error = || format!("invalid time: {text} (expected for example 12s, 0.5s or 1m10s)");
    let number = |text: &str| {
        let is_valid = text.chars().all(|c| c.is_ascii_digit() || c == '.');
        let value = text.parse::<f64>().ok().filter(|_| is_valid);
        // a day is more than enough
        value.filter(|v| *v <= 86400.0).ok_or_else(error)
    };
    let (minutes, seconds) = match text.split_once('m') {
        Some((minutes, rest)) => (number(minutes)?, rest),
        None => (0.0, text),
    };
    let seconds = match seconds.strip_suffix('s') {
        Some(seconds) => number(seconds)?,
        None if seconds.is_empty() && !text.is_empty() => 0.0,
        None => return Err(error()),
    };
    Ok(((minutes * 60.0 + seconds) * FRAME_RATE).round() as usize)
}

fn parse_key(text: &str) -> Result<Action, String> {
    let name = text.to_ascii_uppercase();
    let action = match name.as_str() {
        "START" => Action::Consol(1),
        "SELECT" => Action::Consol(2),
        "OPTION" => Action::Consol(4),
        "UP" => Action::Joystick(1),
        "DOWN" => Action::Joystick(2),
        "LEFT" => Action::Joystick(4),
        "RIGHT" => Action::Joystick(8),
        "FIRE" => Action::Joystick(16),
        "SHIFT" => Action::Shift,
        "RESET" => Action::Reset,
        _ => return parse_keyboard_key(&name).ok_or_else(|| format!("unknown key: {text}")),
    };
    Ok(action)
}

fn parse_keyboard_key(name: &str) -> Option<Action> {
    let (mut shift, mut ctrl, mut name) = (false, false, name);
    loop {
        if let Some(rest) = name.strip_prefix("SHIFT+") {
            (shift, name) = (true, rest);
        } else if let Some(rest) = name.strip_prefix("CTRL+") {
            (ctrl, name) = (true, rest);
        } else {
            break;
        }
    }
    let key_code = match name {
        "SPACE" => KeyCode::Space,
        "RETURN" | "ENTER" => KeyCode::Enter,
        "ESC" => KeyCode::Escape,
        "TAB" => KeyCode::Tab,
        "BACKSPACE" => KeyCode::Backspace,
        "CAPS" => KeyCode::CapsLock,
        "HELP" => KeyCode::F1,
        _ => {
            let mut chars = name.chars();
            let (Some(c), None) = (chars.next(), chars.next()) else {
                return None;
            };
            let key_codes = char_to_keycodes(c);
            shift |= key_codes.contains(&KeyCode::ShiftLeft);
            *key_codes.last()?
        }
    };
    Some(Action::Key {
        key_code,
        shift,
        ctrl,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse() {
        let script = Script::parse(
            "# comment\n\n 12s space # comment\r\n1m10s START 0.5s\n2m Ctrl+Shift+a\n0.02s ! 0s\n90s RESET\n",
        )
        .unwrap();
        let key = |key_code, shift, ctrl| Action::Key {
            key_code,
            shift,
            ctrl,
        };
        let events = script.0.iter().map(|e| (e.start, e.end, e.action));
        assert_eq!(
            events.collect::<Vec<_>>(),
            [
                (600, 605, key(KeyCode::Space, false, false)),
                (3500, 3525, Action::Consol(1)),
                (6000, 6005, key(KeyCode::KeyA, true, true)),
                (1, 2, key(KeyCode::Digit1, true, false)),
                (4500, 4505, Action::Reset),
            ]
        );
    }

    #[test]
    fn parse_errors() {
        for (text, error) in [
            ("1s", "line 1: expected"),
            ("\n1s A 1s B", "line 2: expected"),
            ("10 A", "line 1: invalid time"),
            ("s A", "line 1: invalid time"),
            ("m A", "line 1: invalid time"),
            ("-1s A", "line 1: invalid time"),
            ("infs A", "line 1: invalid time"),
            ("1e9s A", "line 1: invalid time"),
            ("99999999s A", "line 1: invalid time"),
            ("1s A x", "line 1: invalid time"),
            ("1s NOPE", "line 1: unknown key: NOPE"),
            ("1s SHIFT+", "line 1: unknown key"),
            ("1s ż", "line 1: unknown key"),
            ("0s RESET", "line 1: RESET is allowed"),
            ("9s RESET 1s", "line 1: RESET cannot"),
        ] {
            let result = Script::parse(text).unwrap_err();
            assert!(result.starts_with(error), "{text}: {result}");
        }
    }

    #[test]
    fn keys_and_joystick() {
        let script = Script::parse("1s A 1s\n2s B\n1s UP 2s\n2s FIRE 0.5s\n2s OPTION").unwrap();
        let keys = |frame| {
            let keys = script.keys(frame).map(|(key, pressed, ..)| (key, pressed));
            keys.collect::<Vec<_>>()
        };
        assert_eq!(keys(50), [(KeyCode::KeyA, true)]);
        assert_eq!(keys(51), []);
        assert_eq!(keys(100), [(KeyCode::KeyA, false), (KeyCode::KeyB, true)]);
        assert_eq!(script.held(49), (0, 0, false));
        assert_eq!(script.held(50), (0, 1, false));
        assert_eq!(script.held(100), (4, 1 | 16, false));
        assert_eq!(script.held(105), (0, 1 | 16, false));
        assert_eq!(script.held(125), (0, 1, false));
        assert_eq!(script.held(150), (0, 0, false));
        let script = Script::parse("1s SHIFT\n2s SHIFT+A").unwrap();
        assert_eq!(script.held(50), (0, 0, true));
        assert_eq!(script.held(55), (0, 0, false));
        assert_eq!(script.held(100), (0, 0, true));
    }

    #[test]
    fn changed_frames() {
        let script = Script::parse("1s UP 2s").unwrap();
        assert!(script.is_changed(150) && !script.is_changed(149));
    }
}
