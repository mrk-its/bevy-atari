use crate::system::AtariSystem;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;

#[derive(Component, Default)]
pub struct Focused;

pub fn update(
    windows: Query<&Window, With<PrimaryWindow>>,
    mut commands: Commands,
    mouse_buttons: Res<ButtonInput<MouseButton>>,
    mut query: Query<
        (Entity, &mut AtariSystem, &Transform, Option<&Focused>),
        (Without<Focus>, Without<Camera>),
    >,
    mut focus_query: Query<&mut Transform, (With<Focus>, Without<Camera>)>,
    camera_query: Query<&Transform, With<Camera>>,
) {
    let (mut focus_transform, camera_transform) =
        if let (Some(a), Some(b)) = (focus_query.iter_mut().next(), camera_query.iter().next()) {
            (a, b)
        } else {
            return;
        };
    if !mouse_buttons.just_pressed(MouseButton::Left) {
        return;
    }
    let window = if let Ok(window) = windows.single() {
        window
    } else {
        return;
    };
    let cursor_position = if let Some(pos) = window.cursor_position() {
        pos
    } else {
        return;
    };
    // window coordinates have origin in the top left corner
    let cursor_position = Vec3::new(
        cursor_position.x - window.width() / 2.0,
        window.height() / 2.0 - cursor_position.y,
        0.0,
    );

    bevy::log::info!("corrected cursor position: {:?}", cursor_position);

    let wp = (*camera_transform * cursor_position).truncate();

    let slot_size = Vec2::new(400.0, 256.0);

    for (entity, mut atari_system, transform, was_focused) in query.iter_mut() {
        let was_focused = was_focused.is_some();
        let translation = transform.translation.truncate();
        let sw = translation - slot_size / 2.0;
        let ne = translation + slot_size / 2.0;

        let is_focused = wp.x >= sw.x && wp.y >= sw.y && wp.x < ne.x && wp.y < ne.y;
        atari_system.pokey.mute(!is_focused);
        if is_focused {
            focus_transform.translation = transform.translation;
            focus_transform.translation.z = -1.0;
        }

        if is_focused ^ was_focused {
            let mut cmd = commands.entity(entity);
            if is_focused {
                cmd.insert(Focused);
            } else {
                cmd.remove::<Focused>();
            }
        }
    }
}

#[derive(Component)]
pub struct Focus;

pub fn setup(mut commands: Commands) {
    commands.spawn((
        Focus,
        Sprite::from_color(Color::srgb(0.0, 0.0, 1.0), Vec2::new(384.0 + 4.0, 240.0 + 4.0)),
        Transform::from_xyz(0.0, 0.0, 100.0),
    ));
}
