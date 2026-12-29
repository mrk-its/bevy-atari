//! Six emulators running in parallel, displayed on sides of a rotating cube (`#cube=true`)

use std::f32::consts::FRAC_PI_2;

use bevy::{
    core_pipeline::tonemapping::Tonemapping, image::ImageSampler,
    input::mouse::AccumulatedMouseMotion, prelude::*,
};

use crate::{focus::Focused, system::AtariSystem, ScreenTexture};

pub const N_SIDES: i32 = 6;
const SIZE: f32 = 5.0;
const CAMERA_DISTANCE: f32 = 12.0;
/// radians per second, around vertical axis of the cube
const SPIN_SPEED: f32 = 0.35;
/// radians per second, around horizontal axis of the screen, it lets every side be visible
const TILT_SPEED: f32 = 0.13;
/// radians per pixel
const DRAG_SPEED: f32 = 0.008;
/// automatic rotation is resumed after this time (in seconds) since the last mouse click
const RESUME_DELAY: f32 = 3.0;
/// prevents switching sound back and forth when two sides are almost equally visible
const FOCUS_MARGIN: f32 = 0.1;

pub struct CubePlugin;

impl Plugin for CubePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(PostStartup, setup)
            .add_systems(Update, (rotate, update_focus).chain());
    }
}

#[derive(Component)]
struct Cube;

/// Side of the cube displaying screen of the given emulator
#[derive(Component)]
struct Side(Entity);

/// Places a side facing +Z on the n-th side of the cube
fn side_transform(n: usize) -> Transform {
    let rotation = match n {
        0..4 => Quat::from_rotation_y(n as f32 * FRAC_PI_2),
        4 => Quat::from_rotation_x(-FRAC_PI_2),
        _ => Quat::from_rotation_x(FRAC_PI_2),
    };
    Transform::from_rotation(rotation).with_translation(rotation * Vec3::Z * SIZE / 2.0)
}

fn setup(
    mut commands: Commands,
    ataris: Query<(Entity, &ScreenTexture)>,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let mesh = meshes.add(Rectangle::new(SIZE, SIZE));
    let cube = commands
        .spawn((Cube, Transform::default(), Visibility::default()))
        .id();
    for (n, (atari, texture)) in ataris.iter().enumerate() {
        if let Some(image) = images.get_mut(&texture.0) {
            image.into_inner().sampler = ImageSampler::linear();
        }
        commands.spawn((
            Side(atari),
            ChildOf(cube),
            Mesh3d(mesh.clone()),
            MeshMaterial3d(materials.add(StandardMaterial {
                base_color_texture: Some(texture.0.clone()),
                unlit: true,
                ..default()
            })),
            side_transform(n),
        ));
    }
    commands.spawn((
        Camera3d::default(),
        // keep original atari colors
        Tonemapping::None,
        Msaa::Sample4,
        Transform::from_xyz(0.0, 0.0, CAMERA_DISTANCE).looking_at(Vec3::ZERO, Vec3::Y),
    ));
}

fn rotate(
    mut cube: Single<&mut Transform, With<Cube>>,
    time: Res<Time>,
    buttons: Res<ButtonInput<MouseButton>>,
    mouse: Res<AccumulatedMouseMotion>,
    mut pause: Local<f32>,
) {
    let rotation = if buttons.pressed(MouseButton::Left) {
        *pause = RESUME_DELAY;
        let delta = mouse.delta * DRAG_SPEED;
        Quat::from_rotation_y(delta.x) * Quat::from_rotation_x(delta.y) * cube.rotation
    } else if *pause > 0.0 {
        *pause -= time.delta_secs();
        return;
    } else {
        Quat::from_rotation_x(TILT_SPEED * time.delta_secs())
            * cube.rotation
            * Quat::from_rotation_y(-SPIN_SPEED * time.delta_secs())
    };
    cube.rotation = rotation.normalize();
}

/// How much the side is directed towards the camera: 1.0 - fully, below 0.0 - not visible
fn visibility(cube: &Transform, side: &Transform) -> f32 {
    (cube.rotation * side.rotation * Vec3::Z).z
}

/// Only the front emulator has access to the keyboard and speakers
fn update_focus(
    mut commands: Commands,
    cube: Single<&Transform, With<Cube>>,
    sides: Query<(&Side, &Transform), Without<Cube>>,
    mut ataris: Query<(Entity, &mut AtariSystem, Has<Focused>)>,
) {
    let current = ataris.iter().find(|(_, _, focused)| *focused).map(|v| v.0);
    let score = |(side, transform): &(&Side, &Transform)| {
        let bonus = if Some(side.0) == current {
            FOCUS_MARGIN
        } else {
            0.0
        };
        visibility(&cube, transform) + bonus
    };
    let Some((Side(front), _)) = sides.iter().max_by(|a, b| score(a).total_cmp(&score(b))) else {
        return;
    };
    if current == Some(*front) {
        return;
    }
    for (entity, mut atari_system, _) in ataris.iter_mut() {
        let is_front = entity == *front;
        atari_system.pokey.mute(!is_front);
        if is_front {
            commands.entity(entity).insert(Focused);
        } else {
            commands.entity(entity).remove::<Focused>();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sides_form_a_cube() {
        let normals = (0..N_SIDES as usize)
            .map(|n| (side_transform(n).rotation * Vec3::Z).round().as_ivec3())
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(normals.len(), 6);
        assert!(normals.iter().all(|n| n.abs().element_sum() == 1));
    }

    #[test]
    fn every_side_becomes_the_front_one() {
        let mut app = App::new();
        let step = std::time::Duration::from_millis(20);
        app.add_plugins(MinimalPlugins)
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(step))
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<AccumulatedMouseMotion>()
            .add_systems(Update, rotate);
        let cube = app.world_mut().spawn((Cube, Transform::default())).id();
        let mut front = std::collections::HashSet::new();
        for _ in 0..(50 * 90) {
            app.update();
            let cube = app.world().get::<Transform>(cube).unwrap();
            front.extend(
                (0..N_SIDES as usize).filter(|n| visibility(cube, &side_transform(*n)) > 0.85),
            );
        }
        assert_eq!(front.len(), 6);
    }
}
