use bevy::prelude::*;

use crate::focus::Focused;
use crate::system::AtariSystem;

const AXIS_THRESHOLD: f32 = 0.5;

pub fn update(mut query: Query<&mut AtariSystem, With<Focused>>, gamepads: Query<&Gamepad>) {
    for mut atari_system in query.iter_mut() {
        let mut consol = 0;
        for port in 0..2 {
            let mut dirs = 0;
            let mut fire = false;
            if let Some(pad) = gamepads.iter().nth(port) {
                let stick = pad.left_stick();
                let up = pad.pressed(GamepadButton::DPadUp) || stick.y >= AXIS_THRESHOLD;
                let down = pad.pressed(GamepadButton::DPadDown) || stick.y <= -AXIS_THRESHOLD;
                let left = pad.pressed(GamepadButton::DPadLeft) || stick.x <= -AXIS_THRESHOLD;
                let right = pad.pressed(GamepadButton::DPadRight) || stick.x >= AXIS_THRESHOLD;
                dirs = up as u8 | down as u8 * 2 | left as u8 * 4 | right as u8 * 8;
                fire = pad.any_pressed([
                    GamepadButton::East,
                    GamepadButton::LeftTrigger,
                    GamepadButton::RightTrigger,
                ]);
                consol |= pad.pressed(GamepadButton::South) as u8
                    | pad.pressed(GamepadButton::North) as u8 * 2
                    | pad.pressed(GamepadButton::West) as u8 * 4;
            }
            atari_system.set_joystick(0, port, dirs, fire);
        }
        atari_system.update_consol(1, consol);
    }
}
