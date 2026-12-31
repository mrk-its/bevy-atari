//! Six emulators running in parallel, displayed on sides of a rotating cube (`#cube=true`)
//! or a grid of cubes (`#cubes=27`). All cubes share the same six textures.
//! A click on a side shows it in a close-up, the next click brings the rotating grid back.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use bevy::{
    core_pipeline::tonemapping::Tonemapping,
    ecs::system::SystemParam,
    image::ImageSampler,
    input::mouse::AccumulatedMouseMotion,
    math::{Affine2, Affine3A, StableInterpolate},
    prelude::*,
    window::PrimaryWindow,
};

use crate::{config::EmulatorConfig, focus::Focused, system::AtariSystem, ScreenTexture};

pub const N_SIDES: i32 = 6;
const SIZE: f32 = 5.0;
/// width to height ratio of the emulated screen (384x240, pixels are square)
const SCREEN_ASPECT: f32 = 1.6;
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
/// the same for touches, fingers are less precise
const TAP_DISTANCE: f32 = 15.0;
/// distance between centers of neighbouring cubes, relative to their size
const GRID_SPACING: f32 = 1.4;
/// part of the window height (or width, if it is smaller) taken by a side in the close-up
const CLOSE_UP_SIZE: f32 = 0.45;
/// how fast the grid moves to the close-up and back, the distance left drops e times in 1 / CLOSE_UP_SPEED seconds
const CLOSE_UP_SPEED: f32 = 4.0;
/// scale of cubes hidden in the close-up, it is not zero to keep their transforms invertible
const HIDDEN_SCALE: f32 = 0.001;
/// not black, as many programs have black screen
const BACKGROUND_COLOR: Color = Color::srgb_u8(0x0e, 0x11, 0x18);
/// edges separate black sides from each other
const EDGE_COLOR: Color = Color::srgb_u8(0x4a, 0x55, 0x70);
const EDGE_WIDTH: f32 = 0.015 * SIZE;

pub struct CubePlugin;

impl Plugin for CubePlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(ClearColor(BACKGROUND_COLOR))
            .init_resource::<CloseUp>()
            .add_systems(PostStartup, setup)
            .add_systems(Update, (update_cubes, select, rotate, move_grid).chain());
    }
}

/// Parent of all cubes, they are rotated together
#[derive(Component)]
struct Grid;

/// Transform of the cube within the grid, the actual one is different when the cube is hidden
#[derive(Component)]
struct Cube(Transform);

/// The side displayed in front of the camera, if there is any
#[derive(Resource, Default)]
struct CloseUp(Option<CloseUpSide>);

struct CloseUpSide {
    side: Entity,
    /// placement of the side within the grid
    transform: Transform,
}

impl CloseUpSide {
    /// Transform of the grid, which puts the side upright in the center of the screen
    fn grid_transform(&self, projection: &PerspectiveProjection) -> Transform {
        let visible_size = 2.0 * (projection.fov / 2.0).tan() * projection.aspect_ratio.min(1.0);
        let distance = SIZE * self.transform.scale.x / (CLOSE_UP_SIZE * visible_size);
        let rotation = self.transform.rotation.inverse();
        let center = Vec3::Z * (CAMERA_DISTANCE - distance);
        Transform::from_rotation(rotation)
            .with_translation(center - rotation * self.transform.translation)
    }

    /// Cubes from layers in front of the side would cover it
    fn is_covered_by(&self, cube: &Transform) -> bool {
        let normal = self.transform.rotation * Vec3::Z;
        (cube.translation - self.transform.translation).dot(normal) > 0.0
    }
}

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

/// Fits the screen to the width of a square side and centers it vertically. Coordinates above and below the screen
/// are clamped by the sampler, so its first and last line (usually the border color) fill the rest of the side.
fn letterbox() -> Affine2 {
    Affine2::from_scale_angle_translation(
        Vec2::new(1.0, SCREEN_ASPECT),
        0.0,
        Vec2::new(0.0, (1.0 - SCREEN_ASPECT) / 2.0),
    )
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

/// Transforms of bars placed on 12 edges of the cube, every bar is a box stretched along X axis
fn edges() -> impl Iterator<Item = Transform> {
    let turns = [
        Quat::IDENTITY,
        Quat::from_rotation_z(FRAC_PI_2),
        Quat::from_rotation_y(FRAC_PI_2),
    ];
    turns.into_iter().flat_map(|turn| {
        [(-1.0, -1.0), (-1.0, 1.0), (1.0, -1.0), (1.0, 1.0)].map(|(y, z)| {
            Transform::from_rotation(turn)
                .with_translation(turn * Vec3::new(0.0, y, z) * SIZE / 2.0)
        })
    })
}

fn edges_mesh() -> Mesh {
    let bar = Mesh::from(Cuboid::new(SIZE + EDGE_WIDTH, EDGE_WIDTH, EDGE_WIDTH));
    edges()
        .map(|transform| bar.clone().transformed_by(transform))
        .reduce(|mut mesh, bar| {
            mesh.merge(&bar).expect("the same kind of meshes");
            mesh
        })
        .unwrap()
}

/// Everything needed to spawn a cube
#[derive(Resource)]
struct CubeParts {
    /// emulators and materials with their screens
    sides: Vec<(Entity, Handle<StandardMaterial>)>,
    side_mesh: Handle<Mesh>,
    edges_mesh: Handle<Mesh>,
    edges_material: Handle<StandardMaterial>,
}

fn setup(
    mut commands: Commands,
    ataris: Query<(Entity, &ScreenTexture)>,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let sides = ataris
        .iter()
        .map(|(atari, texture)| {
            if let Some(image) = images.get_mut(&texture.0) {
                image.into_inner().sampler = ImageSampler::linear();
            }
            let material = materials.add(StandardMaterial {
                base_color_texture: Some(texture.0.clone()),
                uv_transform: letterbox(),
                unlit: true,
                ..default()
            });
            (atari, material)
        })
        .collect::<Vec<_>>();
    commands.insert_resource(CubeParts {
        sides,
        side_mesh: meshes.add(Rectangle::new(SIZE, SIZE)),
        edges_mesh: meshes.add(edges_mesh()),
        edges_material: materials.add(StandardMaterial {
            base_color: EDGE_COLOR,
            unlit: true,
            ..default()
        }),
    });
    commands.spawn((Grid, Transform::default(), Visibility::default()));
    commands.spawn((
        Camera3d::default(),
        // keep original atari colors
        Tonemapping::None,
        Msaa::Sample4,
        Transform::from_xyz(0.0, 0.0, CAMERA_DISTANCE).looking_at(Vec3::ZERO, Vec3::Y),
    ));
}

/// Spawns cubes on start and when their number is changed, emulators are not affected
fn update_cubes(
    mut commands: Commands,
    parent: Single<Entity, With<Grid>>,
    cubes: Query<Entity, With<Cube>>,
    parts: Res<CubeParts>,
    config: Res<EmulatorConfig>,
    mut close_up: ResMut<CloseUp>,
    mut n_cubes: Local<usize>,
) {
    // 0 means the flat screen, it cannot be turned on without reloading of the page
    if config.n_cubes() == *n_cubes || config.n_cubes() == 0 {
        return;
    }
    *n_cubes = config.n_cubes();
    close_up.0 = None;
    for cube in &cubes {
        commands.entity(cube).despawn();
    }
    for transform in grid(*n_cubes) {
        let cube = commands
            .spawn((
                Cube(transform),
                ChildOf(*parent),
                transform,
                Visibility::default(),
            ))
            .id();
        commands.spawn((
            ChildOf(cube),
            Mesh3d(parts.edges_mesh.clone()),
            MeshMaterial3d(parts.edges_material.clone()),
        ));
        for (n, (atari, material)) in parts.sides.iter().enumerate() {
            commands.spawn((
                Side(*atari),
                ChildOf(cube),
                Mesh3d(parts.side_mesh.clone()),
                MeshMaterial3d(material.clone()),
                side_transform(n),
            ));
        }
    }
}

/// Mouse or a finger
#[derive(SystemParam)]
struct Pointer<'w> {
    buttons: Res<'w, ButtonInput<MouseButton>>,
    mouse: Res<'w, AccumulatedMouseMotion>,
    touches: Res<'w, Touches>,
}

impl Pointer<'_> {
    /// Movement since the last frame, if the button or a finger is pressed.
    /// `finger` has to be kept between calls: `Touch::delta` is not zeroed when the finger stops.
    fn drag(&self, finger: &mut Option<(u64, Vec2)>) -> Option<Vec2> {
        let last = finger.take();
        if self.buttons.pressed(MouseButton::Left) {
            return Some(self.mouse.delta);
        }
        let mut touches = self.touches.iter();
        let touch = touches.next()?;
        if touches.next().is_some() {
            return Some(Vec2::ZERO); // more fingers do not rotate anything
        }
        *finger = Some((touch.id(), touch.position()));
        Some(match last {
            Some((id, position)) if id == touch.id() => touch.position() - position,
            _ => Vec2::ZERO,
        })
    }

    /// Returns position of a finished click or tap. `start` has to be kept between calls,
    /// `is_blocked` means the pointer is used by something else.
    fn click(
        &self,
        start: &mut Option<Vec2>,
        cursor: Option<Vec2>,
        is_blocked: bool,
    ) -> Option<Vec2> {
        if self.buttons.just_pressed(MouseButton::Left) {
            *start = cursor;
        }
        if let Some(touch) = self.touches.iter_just_pressed().next() {
            let is_single = self.touches.iter().count() <= 1;
            *start = is_single.then_some(touch.position());
        }
        if is_blocked || self.touches.any_just_canceled() {
            *start = None;
        }
        let (end, max_distance) = if self.buttons.just_released(MouseButton::Left) {
            (cursor?, CLICK_DISTANCE)
        } else {
            let touch = self.touches.iter_just_released().next()?;
            (touch.position(), TAP_DISTANCE)
        };
        // the cube was dragged if the distance is bigger
        (start.take()?.distance(end) <= max_distance).then_some(end)
    }
}

fn rotate(
    mut grid: Single<&mut Transform, With<Grid>>,
    time: Res<Time>,
    pointer: Pointer,
    close_up: Res<CloseUp>,
    mut pause: Local<f32>,
    mut finger: Local<Option<(u64, Vec2)>>,
) {
    let drag = pointer.drag(&mut finger);
    if close_up.0.is_some() {
        *pause = 0.0;
        return;
    }
    let rotation = if let Some(drag) = drag {
        if drag != Vec2::ZERO {
            *pause = RESUME_DELAY;
        }
        let delta = drag * DRAG_SPEED;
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

/// Smoothly moves the grid to the close-up of the selected side or back to the center of the screen
fn move_grid(
    mut grid: Single<&mut Transform, With<Grid>>,
    mut cubes: Query<(&Cube, &mut Transform, &mut Visibility), Without<Grid>>,
    projection: Single<&Projection, With<Camera3d>>,
    close_up: Res<CloseUp>,
    time: Res<Time>,
) {
    let Projection::Perspective(projection) = *projection else {
        return;
    };
    let dt = time.delta_secs();
    let mut translation = Vec3::ZERO;
    if let Some(side) = &close_up.0 {
        let target = side.grid_transform(projection);
        translation = target.translation;
        grid.rotation
            .smooth_nudge(&target.rotation, CLOSE_UP_SPEED, dt);
        grid.rotation = grid.rotation.normalize();
    }
    grid.translation
        .smooth_nudge(&translation, CLOSE_UP_SPEED, dt);

    for (Cube(cube), mut transform, mut visibility) in cubes.iter_mut() {
        let is_hidden = matches!(&close_up.0, Some(side) if side.is_covered_by(cube));
        let scale = cube.scale * if is_hidden { HIDDEN_SCALE } else { 1.0 };
        if transform.scale != scale {
            // twice as fast as the grid, to get out of its way
            transform
                .scale
                .smooth_nudge(&scale, 2.0 * CLOSE_UP_SPEED, dt);
            if transform.scale.abs_diff_eq(scale, cube.scale.x * 1e-4) {
                transform.scale = scale;
            }
        }
        visibility.set_if_neq(if is_hidden && transform.scale == scale {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        });
    }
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

/// Clicked emulator gets access to the keyboard and speakers and is displayed in the close-up.
/// A click on the side being already there or outside of cubes ends the close-up.
fn select(
    mut commands: Commands,
    window: Single<&Window, With<PrimaryWindow>>,
    camera: Single<(&Camera, &GlobalTransform), With<Camera3d>>,
    pointer: Pointer,
    #[cfg(feature = "egui")] egui_input: Res<bevy_egui::input::EguiWantsInput>,
    mut pressed_at: Local<Option<Vec2>>,
    sides: Query<(Entity, &Side, &Transform, &GlobalTransform, &ChildOf)>,
    cubes: Query<&Cube>,
    mut close_up: ResMut<CloseUp>,
    mut ataris: Query<(Entity, &mut AtariSystem)>,
) {
    #[cfg(feature = "egui")]
    let is_blocked = egui_input.wants_any_pointer_input();
    #[cfg(not(feature = "egui"))]
    let is_blocked = false;
    let cursor = window.cursor_position();
    let Some(cursor) = pointer.click(&mut pressed_at, cursor, is_blocked) else {
        return;
    };
    let (camera, camera_transform) = *camera;
    let Ok(ray) = camera.viewport_to_world(camera_transform, cursor) else {
        return;
    };
    let hit = sides
        .iter()
        .filter_map(|(entity, side, transform, global_transform, parent)| {
            let Cube(cube) = cubes.get(parent.parent()).ok()?;
            if matches!(&close_up.0, Some(side) if side.is_covered_by(cube)) {
                return None;
            }
            let distance = hit_distance(&global_transform.affine(), ray)?;
            let close_up_side = CloseUpSide {
                side: entity,
                transform: *cube * *transform,
            };
            Some((side, close_up_side, distance))
        })
        .min_by(|a, b| a.2.total_cmp(&b.2));
    let Some((Side(selected), side, _)) = hit else {
        close_up.0 = None;
        return;
    };
    if matches!(&close_up.0, Some(current) if current.side == side.side) {
        close_up.0 = None;
        return;
    }
    close_up.0 = Some(side);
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

    #[test]
    fn every_edge_has_a_bar() {
        let centers = edges()
            .map(|edge| (edge.translation * 2.0 / SIZE).round().as_ivec3())
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(centers.len(), 12);
        for edge in edges() {
            let center = (edge.translation * 2.0 / SIZE).round();
            assert_eq!(center.abs().element_sum(), 2.0);
            // the bar goes along the axis it is centered on
            let direction = (edge.rotation * Vec3::X).abs().round();
            assert_eq!(direction + center.abs(), Vec3::ONE);
        }
        assert_eq!(edges_mesh().count_vertices(), 12 * 24);
    }

    #[test]
    fn screen_is_letterboxed() {
        let uv = |x, y| letterbox().transform_point2(Vec2::new(x, y));
        assert!(uv(0.5, 0.5).abs_diff_eq(Vec2::splat(0.5), 1e-6));
        // the picture takes full width and 1 / 1.6 of height
        let bar = (1.0 - 1.0 / SCREEN_ASPECT) / 2.0;
        assert!(uv(0.0, bar).abs_diff_eq(Vec2::ZERO, 1e-6));
        assert!(uv(1.0, 1.0 - bar).abs_diff_eq(Vec2::ONE, 1e-6));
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
            .init_resource::<Touches>()
            .init_resource::<CloseUp>()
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

    fn all_sides(n_cubes: usize) -> impl Iterator<Item = CloseUpSide> {
        grid(n_cubes).flat_map(|cube| {
            (0..N_SIDES as usize).map(move |n| CloseUpSide {
                side: Entity::PLACEHOLDER,
                transform: cube * side_transform(n),
            })
        })
    }

    #[test]
    fn close_up_side_is_upright_and_not_covered() {
        let projection = PerspectiveProjection::default();
        let ray = Ray3d::new(Vec3::Z * CAMERA_DISTANCE, Dir3::NEG_Z);
        for n_cubes in [1, 27] {
            for side in all_sides(n_cubes) {
                let grid_transform = side.grid_transform(&projection);
                let displayed = grid_transform * side.transform;
                assert!(displayed.rotation.angle_between(Quat::IDENTITY) < 1e-2);
                assert!(displayed.translation.truncate().length() < 1e-4);

                let nearest = grid(n_cubes)
                    .filter(|cube| !side.is_covered_by(cube))
                    .flat_map(|cube| (0..N_SIDES as usize).map(move |n| cube * side_transform(n)))
                    .filter_map(|s| hit_distance(&(grid_transform * s).compute_affine(), ray))
                    .min_by(f32::total_cmp)
                    .unwrap();
                assert!((nearest - (CAMERA_DISTANCE - displayed.translation.z)).abs() < 1e-3);
            }
        }
    }

    #[test]
    fn close_up_and_back() {
        let mut app = App::new();
        let step = std::time::Duration::from_millis(20);
        app.add_plugins(MinimalPlugins)
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(step))
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<AccumulatedMouseMotion>()
            .init_resource::<Touches>()
            .init_resource::<CloseUp>()
            .add_systems(Update, (rotate, move_grid).chain());
        let world = app.world_mut();
        world.spawn((Camera3d::default(), Projection::default()));
        let entity = world.spawn((Grid, Transform::default())).id();
        for cube in grid(27) {
            world.spawn((Cube(cube), cube, Visibility::default()));
        }
        // a side of the cube in the middle, there is one layer in front of it
        let side = all_sides(27).nth(13 * N_SIDES as usize).unwrap();
        let target = side.grid_transform(&PerspectiveProjection::default());
        let n_hidden = |app: &mut App| {
            let mut query = app.world_mut().query::<(&Cube, &Transform, &Visibility)>();
            query
                .iter(app.world())
                .filter(|(cube, transform, visibility)| {
                    let is_hidden = **visibility == Visibility::Hidden;
                    assert_eq!(is_hidden, transform.scale != cube.0.scale);
                    is_hidden
                })
                .count()
        };

        app.world_mut().resource_mut::<CloseUp>().0 = Some(side);
        (0..200).for_each(|_| app.update());
        let transform = *app.world().get::<Transform>(entity).unwrap();
        assert!(transform.translation.distance(target.translation) < 1e-2);
        assert!(transform.rotation.angle_between(target.rotation) < 1e-2);
        assert_eq!(n_hidden(&mut app), 9);

        app.world_mut().resource_mut::<CloseUp>().0 = None;
        (0..200).for_each(|_| app.update());
        let transform = *app.world().get::<Transform>(entity).unwrap();
        assert!(transform.translation.length() < 1e-2);
        assert!(transform.rotation.angle_between(target.rotation) > 0.5);
        assert_eq!(n_hidden(&mut app), 0);
    }

    #[test]
    fn touches() {
        use bevy::input::touch::{touch_screen_input_system, TouchInput, TouchPhase};

        #[derive(Resource, Default)]
        struct Result(Vec2, Vec<Vec2>);

        fn collect(
            pointer: Pointer,
            mut result: ResMut<Result>,
            mut start: Local<Option<Vec2>>,
            mut finger: Local<Option<(u64, Vec2)>>,
        ) {
            result.0 += pointer.drag(&mut finger).unwrap_or_default();
            result.1.extend(pointer.click(&mut start, None, false));
        }

        let mut app = App::new();
        app.init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<AccumulatedMouseMotion>()
            .init_resource::<Touches>()
            .init_resource::<Result>()
            .add_message::<TouchInput>()
            .add_systems(Update, (touch_screen_input_system, collect).chain());
        // every item of the list is a frame with events of fingers
        let mut run = |frames: &[&[(TouchPhase, u64, f32)]]| {
            app.insert_resource(Result::default());
            for events in frames {
                for (phase, id, x) in *events {
                    app.world_mut().write_message(TouchInput {
                        phase: *phase,
                        position: Vec2::new(*x, 50.0),
                        window: Entity::PLACEHOLDER,
                        force: None,
                        id: *id,
                    });
                }
                app.update();
            }
            let result = app.world().resource::<Result>();
            (result.0.x, result.1.iter().map(|v| v.x).collect::<Vec<_>>())
        };
        use TouchPhase::*;
        // tap, also a very short one
        assert_eq!(
            run(&[&[(Started, 1, 100.0)], &[], &[(Ended, 1, 100.0)], &[]]),
            (0.0, vec![100.0])
        );
        assert_eq!(
            run(&[&[(Started, 2, 100.0), (Ended, 2, 100.0)], &[]]),
            (0.0, vec![100.0])
        );
        // drag
        let drag: &[&[_]] = &[
            &[(Started, 3, 100.0)],
            &[(Moved, 3, 110.0), (Moved, 3, 120.0)],
            &[],
            &[(Moved, 3, 150.0)],
            &[(Ended, 3, 150.0)],
        ];
        assert_eq!(run(drag), (50.0, vec![]));
        // two fingers do nothing
        let pinch: &[&[_]] = &[
            &[(Started, 4, 100.0)],
            &[(Started, 5, 200.0)],
            &[(Moved, 5, 300.0)],
            &[(Ended, 4, 100.0), (Ended, 5, 300.0)],
            &[],
        ];
        assert_eq!(run(pinch), (0.0, vec![]));
        assert_eq!(
            run(&[&[(Started, 6, 100.0)], &[(Canceled, 6, 100.0)], &[]]),
            (0.0, vec![])
        );
    }

    #[test]
    fn number_of_cubes_may_be_changed() {
        let mut app = App::new();
        let ataris = [(); N_SIDES as usize].map(|_| app.world_mut().spawn_empty().id());
        app.insert_resource(CubeParts {
            sides: ataris.map(|atari| (atari, default())).to_vec(),
            side_mesh: default(),
            edges_mesh: default(),
            edges_material: default(),
        })
        .init_resource::<CloseUp>()
        .insert_resource(serde_json::from_str::<EmulatorConfig>("{}").unwrap())
        .add_systems(Update, update_cubes);
        app.world_mut().spawn(Grid);

        let mut last_cube = None;
        // (configured, expected)
        for (n_cubes, expected) in [(27, 27), (27, 27), (8, 8), (0, 8), (1, 1), (27, 27)] {
            app.world_mut().resource_mut::<CloseUp>().0 = all_sides(1).next();
            app.world_mut().resource_mut::<EmulatorConfig>().cubes = n_cubes;
            app.update();
            let world = app.world_mut();
            let cubes = world
                .query_filtered::<Entity, With<Cube>>()
                .iter(world)
                .collect::<Vec<_>>();
            assert_eq!(cubes.len(), expected);
            let n_sides = world.query::<&Side>().iter(world).count();
            assert_eq!(n_sides, expected * N_SIDES as usize);
            assert_eq!(world.query::<&Mesh3d>().iter(world).count(), expected * 7);
            // nothing is respawned without a need
            let is_same = last_cube == Some(cubes[0]);
            assert_eq!(world.resource::<CloseUp>().0.is_some(), is_same);
            last_cube = Some(cubes[0]);
            assert!(ataris.iter().all(|atari| world.get_entity(*atari).is_ok()));
        }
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
