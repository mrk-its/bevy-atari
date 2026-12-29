//! Six emulators running in parallel, displayed on sides of a rotating cube (`#cube=true`)
//! or a grid of cubes (`#cubes=27`). All cubes share the same six textures.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use bevy::{
    core_pipeline::tonemapping::Tonemapping, image::ImageSampler,
    input::mouse::AccumulatedMouseMotion, math::Affine3A, prelude::*, window::PrimaryWindow,
};

use crate::{config::EmulatorConfig, focus::Focused, system::AtariSystem, ScreenTexture};

pub const N_SIDES: i32 = 6;
const SIZE: f32 = 5.0;
const CAMERA_DISTANCE: f32 = 12.0;
/// radians per second, around vertical axis of the cube
const SPIN_SPEED: f32 = 0.35;
/// radians per second, around horizontal axis of the screen, it lets every side be visible
const TILT_SPEED: f32 = 0.13;
/// radians per pixel
const DRAG_SPEED: f32 = 0.008;
/// automatic rotation is resumed after this time (in seconds) since the end of dragging
const RESUME_DELAY: f32 = 3.0;
/// maximum cursor movement (in pixels) between pressing and releasing the button
const CLICK_DISTANCE: f32 = 5.0;
/// distance between centers of neighbouring cubes, relative to their size
const GRID_SPACING: f32 = 1.4;

pub struct CubePlugin;

impl Plugin for CubePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(PostStartup, setup)
            .add_systems(Update, (rotate, select));
    }
}

/// Parent of all cubes, they are rotated together
#[derive(Component)]
struct Grid;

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

/// Six orientations of a cube, in every direction each of them displays a different side
fn orientation(n: usize) -> Quat {
    let turn = Quat::from_axis_angle(Vec3::ONE.normalize(), (n % 3) as f32 * TAU / 3.0);
    let flip = Quat::from_axis_angle(
        Vec3::new(1.0, -1.0, 0.0).normalize(),
        (n / 3 % 2) as f32 * PI,
    );
    turn * flip
}

/// Transforms of cubes filling a cubic grid, it has the same size as a single cube (or slightly bigger)
fn grid(n_cubes: usize) -> impl Iterator<Item = Transform> {
    let n = (1..).find(|n| n * n * n >= n_cubes).unwrap_or(1);
    let size = 1.0 + (n - 1) as f32 * GRID_SPACING;
    let scale = if n > 1 { 1.1 / size } else { 1.0 };
    (0..n_cubes).map(move |i| {
        let (x, y, z) = (i % n, i / n % n, i / n / n);
        let offset = Vec3::new(x as f32, y as f32, z as f32) - (n - 1) as f32 / 2.0;
        // neighbouring cubes display different programs on their front sides
        Transform::from_translation(offset * SIZE * GRID_SPACING * scale)
            .with_rotation(orientation(x + 2 * y + 3 * z))
            .with_scale(Vec3::splat(scale))
    })
}

fn setup(
    mut commands: Commands,
    ataris: Query<(Entity, &ScreenTexture)>,
    config: Res<EmulatorConfig>,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let mesh = meshes.add(Rectangle::new(SIZE, SIZE));
    let sides = ataris
        .iter()
        .map(|(atari, texture)| {
            if let Some(image) = images.get_mut(&texture.0) {
                image.into_inner().sampler = ImageSampler::linear();
            }
            let material = materials.add(StandardMaterial {
                base_color_texture: Some(texture.0.clone()),
                unlit: true,
                ..default()
            });
            (atari, material)
        })
        .collect::<Vec<_>>();

    let parent = commands
        .spawn((Grid, Transform::default(), Visibility::default()))
        .id();
    for transform in grid(config.n_cubes()) {
        let cube = commands
            .spawn((ChildOf(parent), transform, Visibility::default()))
            .id();
        for (n, (atari, material)) in sides.iter().enumerate() {
            commands.spawn((
                Side(*atari),
                ChildOf(cube),
                Mesh3d(mesh.clone()),
                MeshMaterial3d(material.clone()),
                side_transform(n),
            ));
        }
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
    mut grid: Single<&mut Transform, With<Grid>>,
    time: Res<Time>,
    buttons: Res<ButtonInput<MouseButton>>,
    mouse: Res<AccumulatedMouseMotion>,
    mut pause: Local<f32>,
) {
    let rotation = if buttons.pressed(MouseButton::Left) {
        if mouse.delta != Vec2::ZERO {
            *pause = RESUME_DELAY;
        }
        let delta = mouse.delta * DRAG_SPEED;
        Quat::from_rotation_y(delta.x) * Quat::from_rotation_x(delta.y) * grid.rotation
    } else if *pause > 0.0 {
        *pause -= time.delta_secs();
        return;
    } else {
        Quat::from_rotation_x(TILT_SPEED * time.delta_secs())
            * grid.rotation
            * Quat::from_rotation_y(-SPIN_SPEED * time.delta_secs())
    };
    grid.rotation = rotation.normalize();
}

/// Distance to the point of the side hit by the ray
fn hit_distance(side: &Affine3A, ray: Ray3d) -> Option<f32> {
    let to_side = side.inverse();
    let origin = to_side.transform_point3(ray.origin);
    let direction = to_side.transform_vector3(*ray.direction);
    if direction.z >= 0.0 {
        return None; // back of the side
    }
    let distance = -origin.z / direction.z;
    let point = origin + direction * distance;
    (point.x.abs() <= SIZE / 2.0 && point.y.abs() <= SIZE / 2.0).then_some(distance)
}

/// Clicked emulator gets access to the keyboard and speakers
fn select(
    mut commands: Commands,
    window: Single<&Window, With<PrimaryWindow>>,
    camera: Single<(&Camera, &GlobalTransform), With<Camera3d>>,
    buttons: Res<ButtonInput<MouseButton>>,
    #[cfg(feature = "egui")] egui_input: Res<bevy_egui::input::EguiWantsInput>,
    mut pressed_at: Local<Option<Vec2>>,
    sides: Query<(&Side, &GlobalTransform)>,
    mut ataris: Query<(Entity, &mut AtariSystem)>,
) {
    let cursor = window.cursor_position();
    if buttons.just_pressed(MouseButton::Left) {
        *pressed_at = cursor;
        #[cfg(feature = "egui")]
        if egui_input.wants_any_pointer_input() {
            *pressed_at = None;
        }
    }
    if !buttons.just_released(MouseButton::Left) {
        return;
    }
    let (Some(pressed_at), Some(cursor)) = (pressed_at.take(), cursor) else {
        return;
    };
    if pressed_at.distance(cursor) > CLICK_DISTANCE {
        return; // the cube was dragged
    }
    let (camera, camera_transform) = *camera;
    let Ok(ray) = camera.viewport_to_world(camera_transform, cursor) else {
        return;
    };
    let hit = sides
        .iter()
        .filter_map(|(side, transform)| Some((side, hit_distance(&transform.affine(), ray)?)))
        .min_by(|a, b| a.1.total_cmp(&b.1));
    let Some((Side(selected), _)) = hit else {
        return;
    };
    for (entity, mut atari_system) in ataris.iter_mut() {
        let is_selected = entity == *selected;
        atari_system.pokey.mute(!is_selected);
        if is_selected {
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

    fn front_side(grid_transform: &Transform, n_cubes: usize) -> Option<usize> {
        grid(n_cubes)
            .flat_map(|cube| (0..N_SIDES as usize).map(move |n| (n, cube * side_transform(n))))
            .filter_map(|(n, side)| {
                let side = (*grid_transform * side).compute_affine();
                let ray = Ray3d::new(Vec3::Z * CAMERA_DISTANCE, Dir3::NEG_Z);
                Some((n, hit_distance(&side, ray)?))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|v| v.0)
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
        let entity = app.world_mut().spawn((Grid, Transform::default())).id();
        assert_eq!(front_side(&Transform::default(), 1), Some(0));
        let mut front = [1, 27].map(|n| (n, std::collections::HashSet::new()));
        for _ in 0..(50 * 90) {
            app.update();
            let transform = app.world().get::<Transform>(entity).unwrap();
            for (n_cubes, front) in &mut front {
                front.extend(front_side(transform, *n_cubes));
            }
        }
        assert!(front.iter().all(|(_, front)| front.len() == 6));
    }

    #[test]
    fn every_direction_displays_all_programs() {
        let mut programs = std::collections::HashMap::<IVec3, std::collections::HashSet<_>>::new();
        for cube in grid(27) {
            for n in 0..N_SIDES as usize {
                let direction = cube.rotation * side_transform(n).rotation * Vec3::Z;
                programs
                    .entry(direction.round().as_ivec3())
                    .or_default()
                    .insert(n);
            }
        }
        assert_eq!(programs.len(), 6);
        assert!(programs.values().all(|programs| programs.len() == 6));
    }

    #[test]
    fn grid_is_centered() {
        for n in [1, 8, 27, 1000] {
            let cubes = grid(n).collect::<Vec<_>>();
            assert_eq!(cubes.len(), n);
            let center = cubes.iter().map(|c| c.translation).sum::<Vec3>() / n as f32;
            assert!(center.length() < 1e-3);
            assert!(cubes
                .iter()
                .all(|c| c.translation.abs().max_element() < SIZE));
        }
    }
}
