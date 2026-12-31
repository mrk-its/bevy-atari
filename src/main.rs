#[macro_use]
extern crate bitflags;
use std::time::Duration;
pub mod antic;
mod atari800_state;
// pub mod atari_text;
pub mod atr;
mod cartridge;
pub mod config;
mod cube;
pub mod gamepad;
pub mod gdb;
pub mod gtia;
use config::EmulatorConfig;
#[cfg(target_arch = "wasm32")]
mod js_api;
pub mod messages;
pub mod multiplexer;
pub mod pia;
pub mod platform;
pub mod pokey;

pub mod resources;
#[cfg(feature = "egui")]
mod ui;
use gdb::GdbMessage;
use platform::FileSystem;
use resources::UIConfig;

pub mod focus;

mod hooks;
mod script;
mod system;
pub mod time_used_plugin;

use crate::cartridge::Cartridge;

include!(concat!(env!("OUT_DIR"), "/build_config.rs"));

use bevy::{
    app::PluginGroupBuilder,
    diagnostic::FrameTimeDiagnosticsPlugin,
    input::InputSystems,
    log::LogPlugin,
    prelude::*,
    render::renderer::RenderDevice,
    window::{WindowResized, WindowResolution},
};
use bevy_atari_antic::{AnticData, AtariAnticPlugin};
#[cfg(feature = "egui")]
use bevy_egui::{EguiPlugin, EguiPrimaryContextPass};
use emulator_6502::{Interface6502, MOS6502};
use focus::Focused;
use script::Script;
use system::{Antic, AtariSystem};

/// PAL frame rate, emulation speed does not depend on display refresh rate
const FRAME_RATE: f64 = 50.0;

// #[global_allocator]
// static ALLOC: wee_alloc::WeeAlloc = wee_alloc::WeeAlloc::INIT;

#[derive(States, Default, Clone, Debug, Eq, PartialEq, Hash)]
pub enum EmulatorState {
    Idle,
    #[default]
    Running,
}

#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BreakPoint {
    PC(u16),
    IndirectPC(u16),
    NotPC(u16),
    ScanLine(usize),
}

#[derive(Debug, PartialEq, Eq)]
enum Step {
    None,
    Into,
    Over { sp: u8 },
    NextScanline { scanline: usize },
    NextFrame,
}

impl Default for Step {
    fn default() -> Self {
        Step::None
    }
}

#[derive(Debug, Component, Default)]
pub struct Debugger {
    pub paused: bool,
    breakpoints: Vec<BreakPoint>,
    gdb_sender: Option<gdb::GdbSender>,
    step: Step,
}

impl Debugger {
    // #[allow(dead_code)]
    // fn set_breakpoint(&mut self, break_point: BreakPoint) {
    //     self.paused = false;
    //     // self.break_point = Some(break_point);
    // }
    fn pause(&mut self) {
        if !self.paused {
            self.paused = true;
            self.send_message(GdbMessage::Paused);
            // self.break_point = None;
        }
    }
    fn cont(&mut self) {
        self.paused = false;
    }
    fn pause_resume(&mut self) {
        if self.paused {
            self.cont()
        } else {
            self.pause()
        }
    }
    fn step_into(&mut self) {
        self.paused = false;
        self.step = Step::Into;
    }
    fn step_over(&mut self, system: &mut AtariSystem, cpu: &MOS6502) {
        self.paused = false;
        self.step = if system.read(cpu.get_program_counter()) == 0x20 {
            Step::Over {
                sp: cpu.get_stack_pointer(),
            }
        } else {
            Step::Into
        };
    }
    fn next_scanline(&mut self, antic: &Antic) {
        self.paused = false;
        self.step = Step::NextScanline {
            scanline: antic.scan_line,
        }
    }
    fn next_frame(&mut self) {
        self.paused = false;
        self.step = Step::NextFrame;
    }
    fn clear_breakpoints(&mut self) {
        self.breakpoints.clear();
    }
    fn add_breakpoint(&mut self, bp: BreakPoint) {
        info!("add_breakpoint {:x?}", bp);
        self.breakpoints.push(bp);
    }
    fn del_breakpoint(&mut self, bp: BreakPoint) {
        info!("del_breakpoint {:x?}", bp);
        let mut index = 0;
        while index < self.breakpoints.len() {
            if self.breakpoints[index] == bp {
                self.breakpoints.swap_remove(index);
                continue;
            }
            index += 1;
        }
    }
    fn send_message(&mut self, msg: GdbMessage) {
        if let Some(sender) = self.gdb_sender.as_ref() {
            sender.send(msg).unwrap(); // TODO
        }
    }
}

#[derive(Component, Default)]
pub struct CPU {
    cpu: MOS6502,
    /// locked up by KIL opcode, only reset helps
    jammed: bool,
}

/// KIL opcodes lock up the real CPU, emulator_6502 panics on them
fn is_kil(opcode: u8) -> bool {
    opcode & 0x1f == 0x12 || opcode & 0x9f == 0x02
}

#[derive(Component, Default)]
pub struct AtariSlot(pub i32);

#[derive(Component, Default)]
pub struct AnticDataHandle(pub Handle<AnticData>);

/// Atari screen
#[derive(Component, Default)]
pub struct ScreenTexture(pub Handle<Image>);

/// Keyboard state seen by the emulator.
///
/// Emulated frames are not in sync with displayed ones, so key presses
/// are collected here until the next emulated frame.
#[derive(Resource, Default)]
struct AtariKeyboard(ButtonInput<KeyCode>);

#[derive(Bundle, Default)]
pub struct AtariBundle {
    slot: AtariSlot,
    system: AtariSystem,
    debugger: Debugger,
    cpu: CPU,
    antic_data_handle: AnticDataHandle,
    texture: ScreenTexture,
}

// fn gunzip(data: &[u8]) -> Vec<u8> {
//     let mut decoder = flate2::read::GzDecoder::new(&data[..]);
//     let mut result = Vec::new();
//     decoder.read_to_end(&mut result).unwrap();
//     result
// }

#[derive(Default)]
struct KeyAutoRepeater {
    timer: Timer,
}

impl KeyAutoRepeater {
    pub fn pressed(&mut self, input: &ButtonInput<KeyCode>, delta: Duration) -> Vec<KeyCode> {
        let just_pressed = input.get_just_pressed().copied().collect::<Vec<_>>();
        if !just_pressed.is_empty() {
            self.timer = Timer::from_seconds(0.4, TimerMode::Once);
            return just_pressed;
        }
        self.timer.tick(delta);
        if self.timer.is_finished() {
            input.get_pressed().copied().collect()
        } else {
            vec![]
        }
    }
}

fn collect_keys(input: Res<ButtonInput<KeyCode>>, mut keyboard: ResMut<AtariKeyboard>) {
    for key in input.get_just_pressed() {
        keyboard.0.press(*key);
    }
    for key in input.get_just_released() {
        keyboard.0.release(*key);
    }
}

fn debug_keyboard(
    mut query: Query<(&mut Debugger, &mut CPU, &mut AtariSystem), With<Focused>>,
    mut auto_repeat: Local<KeyAutoRepeater>,
    keyboard: Res<ButtonInput<KeyCode>>,
    time: Res<Time<Real>>,
    config: Res<UIConfig>,
) {
    let is_shift = keyboard.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    if let Some((mut debugger, mut cpu, mut system)) = query.iter_mut().next() {
        for key_code in auto_repeat.pressed(&keyboard, time.delta()) {
            match key_code {
                KeyCode::F5 => system.reset(&mut cpu.cpu, false, !config.basic),
                KeyCode::F8 => debugger.paused = !debugger.paused,
                KeyCode::F10 => debugger.step_over(&mut system, &cpu.cpu),
                KeyCode::F11 => debugger.step_into(),
                KeyCode::F12 => {
                    if is_shift {
                        debugger.next_frame()
                    } else {
                        debugger.next_scanline(&system.antic)
                    }
                }
                _ => (),
            }
        }
    }
}

fn atari_system(
    mut query: Query<(
        Option<&Focused>,
        &mut AtariSystem,
        &mut CPU,
        &mut Debugger,
        &AnticDataHandle,
    )>,
    mut antic_data_assets: ResMut<Assets<AnticData>>,
    mut keyboard: ResMut<AtariKeyboard>,
    render_device: Res<RenderDevice>,
    config: Res<EmulatorConfig>,
) {
    for (focused, mut atari_system, mut cpu, mut debugger, antic_data_handle) in query.iter_mut() {
        atari_system.configure(&config);
        let CPU {
            cpu: ref mut cpu_core,
            ref mut jammed,
        } = *cpu;
        let mut cpu = cpu_core;
        // into_inner marks asset as modified, it is not uploaded to GPU otherwise
        let antic_data = antic_data_assets
            .get_mut(&antic_data_handle.0)
            .unwrap()
            .into_inner();

        antic_data.config.debug_scan_line = atari_system.antic.scan_line as i32 - 8;
        if debugger.paused {
            continue;
        }

        if let Some(ref collisions_data) = antic_data.collisions_data {
            collisions_data.read_collisions(&*render_device);
        }

        loop {
            if (atari_system.antic.scan_line, atari_system.antic.cycle) == (0, 0) {
                if focused.is_some()
                    && atari_system.handle_keyboard(&mut keyboard.0, &mut cpu, &config)
                {
                    cpu.interrupt_request();
                }
                if atari_system.run_script(&mut cpu, &config) {
                    cpu.interrupt_request();
                }
                let shift = [KeyCode::ShiftLeft, KeyCode::ShiftRight];
                let is_shift = keyboard.0.any_pressed(shift) || keyboard.0.any_just_pressed(shift);
                atari_system.update_shift(focused.is_some() && is_shift);
            };

            antic::tick(&mut *atari_system, &mut cpu, &mut *antic_data);

            if debugger.paused {
                break;
            }

            if cpu.get_remaining_cycles() == 0 {
                let pc = cpu.get_program_counter();
                let is_jammed = is_kil(atari_system.read(pc));
                if is_jammed && !*jammed {
                    warn!("CPU locked up by KIL opcode at {:04x}", pc);
                }
                *jammed = is_jammed;
            } else {
                // reset sequence takes a few cycles
                *jammed = false;
            }
            if !*jammed {
                cpu.cycle(&mut *atari_system);
                hooks::hook(&mut cpu, &mut atari_system);
            }

            let finished_instr = cpu.get_remaining_cycles() == 0;
            if finished_instr {
                antic::post_instr_tick(&mut *atari_system, &antic_data.collisions_data);
            }
            atari_system.inc_cycle();

            if finished_instr {
                let mut pause = false;
                for breakpoint in &debugger.breakpoints {
                    match breakpoint {
                        BreakPoint::PC(pc) => {
                            if cpu.get_program_counter() == *pc {
                                pause = true;
                                break;
                            }
                        }
                        BreakPoint::NotPC(pc) => {
                            if cpu.get_program_counter() != *pc {
                                pause = true;
                                break;
                            }
                        }
                        BreakPoint::IndirectPC(addr) => {
                            let pc = atari_system.read(*addr) as u16
                                + atari_system.read(addr + 1) as u16 * 256;
                            if pc != 0 && cpu.get_program_counter() == pc {
                                pause = true;
                                break;
                            }
                        }
                        _ => (),
                    }
                }
                if !pause {
                    match debugger.step {
                        Step::Into => {
                            pause = true;
                            debugger.step = Step::None
                        }
                        Step::Over { sp } => {
                            if cpu.get_stack_pointer() == sp {
                                pause = true;
                                debugger.step = Step::None;
                            }
                        }
                        Step::NextScanline { scanline } => {
                            if atari_system.antic.scan_line != scanline {
                                pause = true;
                                debugger.step = Step::None;
                            }
                        }
                        _ => (),
                    }
                }
                if pause {
                    debugger.pause();
                }
            }
            if atari_system.antic.cycle == 0 {
                // if let Some(BreakPoint::ScanLine(scan_line)) = &debugger.break_point {
                //     if *scan_line == atari_system.antic.scan_line {
                //         debugger.paused = true;
                //         debugger.break_point = None;
                //         display_config.debug = true;
                //         break;
                //     }
                // }
                if atari_system.antic.scan_line == 248 {
                    atari_system.pokey.send_regs();
                    if debugger.step == Step::NextFrame {
                        debugger.step = Step::None;
                        debugger.pause();
                    }
                    break;
                }
            }
            if debugger.paused && !atari_system.antic.wsync() {
                break;
            }
        }
    }
    keyboard.0.clear();
}

const XEX_LOADER: &[u8; 144] = include_bytes!("../xex_loader/xex_loader.atr");

fn xex2atr(data: &[u8]) -> Vec<u8> {
    let n_sectors = (data.len() + 127) / 128 + 1;
    let size = n_sectors * 128 / 16; // size in paragraphs;
    let size_h = (size / 256) as u8;
    let size_l = (size % 256) as u8;

    let mut atr_buf = vec![0; n_sectors * 128 + 16];

    atr_buf[0..144].copy_from_slice(XEX_LOADER);
    atr_buf[144..144 + data.len()].copy_from_slice(data);
    atr_buf[2] = size_l;
    atr_buf[3] = size_h;

    // the last 6 bytes of sector have special meaning
    // first 3 is lenght of xex file
    // remaining ones is xex reading offset, zeroed on start
    atr_buf[144 - 6] = (data.len() & 0xff) as u8;
    atr_buf[144 - 5] = ((data.len() >> 8) & 0xff) as u8;
    atr_buf[144 - 4] = ((data.len() >> 16) & 0xff) as u8;
    atr_buf
}

fn set_binary(
    atari_system: &mut AtariSystem,
    _cpu: &mut CPU,
    key: &str,
    path: &str,
    data: Option<&[u8]>,
) {
    match key {
        "basic" => {
            atari_system.set_basic(data);
        }
        "osrom" => {
            info!("loading osrom, len: {:?}", data.as_ref().map(|v| v.len()));
            atari_system.set_osrom(data);
        }
        "disk_1" | "disk_2" | "disk_3" | "disk_4" => {
            let n = (key.bytes().nth(5).unwrap() - 48 - 1) as usize;
            if n == 0 {
                // script belongs to the previous program
                atari_system.set_script(Default::default());
            }
            atari_system.set_disk(n, data.map(|data| atr::ATR::new(path, &data)));
        }
        "keys" => {
            let script = data.map(|data| Script::parse(&String::from_utf8_lossy(data)));
            atari_system.set_script(script.unwrap_or(Ok(Default::default())).unwrap_or_else(|e| {
                error!("{}: {}", path, e);
                Default::default()
            }));
        }
        "xex" => {
            let data = data.map(xex2atr);
            set_binary(
                atari_system,
                _cpu,
                "disk_1",
                path,
                data.as_ref().map(|v| v.as_slice()),
            );
        }
        "car" => {
            atari_system.set_script(Default::default());
            atari_system.set_cart(
                data.map(|data| <dyn Cartridge>::from_bytes(&data).ok())
                    .flatten(),
            );
        }
        // "state" => {
        //     if let Some(data) = data {
        //         let data = gunzip(&data);
        //         let a800_state = atari800_state::Atari800State::new(&data);
        //         a800_state.reload(&mut *atari_system, &mut cpu.cpu);
        //         // *frame = FrameState::default();
        //         state.set(EmulatorState::Running).ok();
        //         info!("LOADED! {:?}", *state);
        //     }
        // }
        _ => {
            warn!("unknown binary");
        }
    }
}

#[allow(dead_code)]
fn fs_events(
    mut query: Query<(&AtariSlot, &mut AtariSystem, &mut CPU, &mut Debugger), With<Focused>>,
    mut events: MessageReader<platform::FsEvent>,
    fs: Res<FileSystem>,
) {
    for (_atari_slot, mut atari_system, mut cpu, mut _debugger) in query.iter_mut() {
        for event in events.read() {
            match event {
                platform::FsEvent::AttachBinary { key, path, data } => {
                    set_binary(&mut atari_system, &mut cpu, &key, path, Some(data));
                    atari_system.reset(&mut cpu.cpu, true, true)
                }
                _ => continue,
            }
        }
        atari_system.store_disks(&fs);
    }
}

fn compute_atari_screen_scale(window_width: f32, window_height: f32) -> bevy::math::Vec3 {
    let scale = (window_width / 384.0).min(window_height / 240.0);
    Vec3::new(scale, scale, 1.0)
}

#[derive(Component)]
pub struct FullScreen;

fn setup(
    mut commands: Commands,
    windows: Query<&Window>,
    mut images: ResMut<Assets<Image>>,
    mut antic_data_assets: ResMut<Assets<AnticData>>,
    render_device: Res<RenderDevice>,
    gdb_channel: Res<gdb::GdbChannel>,
    config: Res<EmulatorConfig>,
) {
    let is_cube = config.n_cubes() > 0;
    let n_ataris = if is_cube { cube::N_SIDES } else { 1 };
    for slot in 0..n_ataris {
        let main_image = bevy_atari_antic::create_main_image(&mut images);
        let antic_data = AnticData::new(&render_device, main_image.clone(), config.collisions);
        let mut atari_bundle = AtariBundle {
            slot: AtariSlot(slot),
            antic_data_handle: AnticDataHandle(antic_data_assets.add(antic_data)),
            texture: ScreenTexture(main_image.clone()),
            debugger: Debugger {
                gdb_sender: gdb_channel.0.clone(),
                ..Default::default()
            },
            ..Default::default()
        };
        let is_focused = slot == 0 && !config.is_multi();
        atari_bundle.system.pokey.mute(!is_focused);

        #[cfg(not(target_arch = "wasm32"))]
        embed_binaries(&mut atari_bundle.system, &mut atari_bundle.cpu);

        atari_bundle
            .system
            .reset(&mut atari_bundle.cpu.cpu, true, true);
        // atari_bundle.debugger.breakpoints.push(BreakPoint::IndirectPC(0x2e0));

        let mut entity_commands = commands.spawn(atari_bundle);
        if is_focused {
            entity_commands.insert(Focused);
        }

        if !is_cube {
            let scale = windows.iter().next().map_or(Vec3::ONE, |window| {
                compute_atari_screen_scale(window.width(), window.height())
            });
            commands.spawn((
                FullScreen,
                Sprite::from_image(main_image),
                Transform::from_scale(scale),
            ));
            commands.spawn((Camera2d, Msaa::Off));
        }
    }
}

pub fn resized_events(
    mut window_resized_events: MessageReader<WindowResized>,
    mut query: Query<(&mut Transform, &mut Visibility), With<FullScreen>>,
    ui_config: Res<resources::UIConfig>,
) {
    let resized = window_resized_events.read().last();
    for (mut transform, mut visibility) in query.iter_mut() {
        if let Some(event) = resized {
            bevy::log::info!("window resized to {} {}", event.width, event.height);
            transform.scale = compute_atari_screen_scale(event.width, event.height);
        }
        visibility.set_if_neq(if ui_config.small_screen {
            Visibility::Hidden
        } else {
            Visibility::Visible
        });
    }
}

fn default_plugins(config: &EmulatorConfig) -> PluginGroupBuilder {
    #[allow(unused_mut)]
    let mut log_filter = "wgpu=warn".to_string();
    #[cfg(target_arch = "wasm32")]
    {
        let local_storage = web_sys::window().unwrap().local_storage().unwrap().unwrap();
        if let Ok(Some(_log_filter)) = local_storage.get_item("log") {
            log_filter = _log_filter;
        }
    }

    let window_size = Vec2::new(384.0, 240.0) * config.scale;
    DefaultPlugins
        .set(LogPlugin {
            filter: log_filter,
            ..Default::default()
        })
        .set(WindowPlugin {
            primary_window: Some(Window {
                title: WINDOW_TITLE.to_string(),
                resolution: WindowResolution::new(window_size.x as u32, window_size.y as u32),
                #[cfg(target_arch = "wasm32")]
                resizable: false,
                #[cfg(target_arch = "wasm32")]
                canvas: Some("#bevy-canvas".to_string()),
                ..Default::default()
            }),
            ..Default::default()
        })
}

fn create_app(plugins: impl FnOnce(&EmulatorConfig) -> PluginGroupBuilder) -> App {
    let mut app = App::new();
    app.add_plugins(config::ConfigPlugin);
    let config = app.world().resource::<EmulatorConfig>().clone();

    app.insert_resource(ClearColor(Color::BLACK))
        .insert_resource(UIConfig {
            basic: config.basic,
            ..Default::default()
        })
        .init_resource::<AtariKeyboard>()
        .add_plugins(plugins(&config))
        .insert_resource(Time::<Fixed>::from_hz(FRAME_RATE))
        // do not try to catch up after longer stalls (inactive browser tab for example)
        .insert_resource(Time::<Virtual>::from_max_delta(Duration::from_millis(100)))
        .init_state::<EmulatorState>()
        .add_plugins((
            AtariAnticPlugin,
            time_used_plugin::TimeUsedPlugin,
            FrameTimeDiagnosticsPlugin::default(),
            gdb::GdbPlugin,
        ))
        .add_message::<platform::FsEvent>()
        .insert_resource(FileSystem::new())
        .add_systems(Startup, setup)
        .add_systems(
            PreUpdate,
            (collect_keys, gamepad::update).after(InputSystems),
        )
        .add_systems(
            FixedUpdate,
            atari_system.run_if(in_state(EmulatorState::Running)),
        )
        .add_systems(
            Update,
            (
                messages::events,
                platform::pump_fs_events,
                fs_events,
                debug_keyboard,
                resized_events,
            )
                .chain(),
        );

    #[cfg(feature = "egui")]
    app.add_plugins(EguiPlugin::default())
        .add_systems(EguiPrimaryContextPass, ui::show_ui);

    if config.n_cubes() > 0 {
        app.add_plugins(cube::CubePlugin);
    }
    if config.is_multi() {
        app.add_systems(Startup, focus::setup)
            .add_systems(Update, focus::update);
    }
    app
}

fn main() {
    create_app(default_plugins).run();
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::{
        input::{
            keyboard::{Key, KeyboardInput},
            ButtonState,
        },
        render::gpu_readback::{Readback, ReadbackComplete},
        time::TimeUpdateStrategy,
        window::ExitCondition,
        winit::WinitPlugin,
    };
    use std::collections::HashSet;

    #[derive(Resource, Default)]
    struct Picture(Vec<u8>);

    fn update(app: &mut App, frames: usize) {
        for _ in 0..frames {
            app.update();
        }
    }

    fn send_key(app: &mut App, key_code: KeyCode, state: ButtonState) {
        app.world_mut().write_message(KeyboardInput {
            key_code,
            logical_key: Key::F3,
            state,
            text: None,
            repeat: false,
            window: Entity::PLACEHOLDER,
        });
    }

    /// Returns the current screen (RGBA), emulation is stopped while it is being read
    fn screenshot(app: &mut App, name: &str) -> Vec<u8> {
        let set_state = |app: &mut App, state| {
            app.world_mut()
                .resource_mut::<NextState<EmulatorState>>()
                .set(state)
        };
        set_state(app, EmulatorState::Idle);
        app.insert_resource(Picture::default());
        update(app, 3);
        let world = app.world_mut();
        let image = world.query::<&ScreenTexture>().single(world).unwrap().0.clone();
        let readback = world
            .spawn(Readback::texture(image))
            .observe(
                |event: On<ReadbackComplete>, mut picture: ResMut<Picture>| {
                    picture.0 = event.data.clone();
                },
            )
            .id();
        for _ in 0..200 {
            app.update();
            if !app.world().resource::<Picture>().0.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        app.world_mut().despawn(readback);
        set_state(app, EmulatorState::Running);

        let picture = app.world().resource::<Picture>().0.clone();
        assert_eq!(picture.len(), 384 * 240 * 4);
        if let Ok(dir) = std::env::var("DUMP_DIR") {
            let mut ppm = b"P6 384 240 255\n".to_vec();
            ppm.extend(picture.chunks_exact(4).flat_map(|c| &c[..3]));
            std::fs::write(format!("{dir}/{name}.ppm"), ppm).unwrap();
        }
        picture
    }

    /// Returns indices of blinking (selected) Self Test menu items
    fn blinking_items(app: &mut App) -> Vec<usize> {
        let mut colors: [HashSet<Vec<u8>>; 4] = Default::default();
        for _ in 0..12 {
            update(app, 7);
            let picture = screenshot(app, "blink");
            let background = &picture[..4];
            for (item, colors) in colors.iter_mut().enumerate() {
                let start = (98 + item * 16) * 384 * 4;
                let color = picture[start..start + 8 * 384 * 4]
                    .chunks_exact(4)
                    .find(|color| *color != background)
                    .unwrap();
                colors.insert(color.to_vec());
            }
        }
        (0..4).filter(|item| colors[*item].len() > 1).collect()
    }

    /// Boots the os rom without any window, set DUMP_DIR=<path> to store screenshots
    #[test]
    fn boots_to_self_test() {
        let mut app = create_app(|config| {
            default_plugins(config)
                .set(WindowPlugin {
                    primary_window: None,
                    exit_condition: ExitCondition::DontExit,
                    ..Default::default()
                })
                .disable::<WinitPlugin>()
        });
        app.insert_resource(TimeUpdateStrategy::ManualDuration(
            Duration::from_secs_f64(1.0 / FRAME_RATE),
        ));
        app.finish();
        app.cleanup();
        app.update();

        messages::send_message(messages::Message::BinaryData {
            key: "osrom".to_string(),
            path: "os.rom".to_string(),
            data: Some(include_bytes!("../os.rom").to_vec()),
            slot: None,
        });
        messages::send_message(messages::Message::Reset {
            cold: true,
            disable_basic: Some(true),
        });
        update(&mut app, 400);

        let menu = screenshot(&mut app, "menu");
        // background, title, menu, lines and highlighted keys
        let colors = menu.chunks_exact(4).collect::<HashSet<_>>();
        assert_eq!(colors.len(), 5);

        assert_eq!(blinking_items(&mut app), [0]);

        // F3 (SELECT) moves menu selection
        send_key(&mut app, KeyCode::F3, ButtonState::Pressed);
        update(&mut app, 10);
        send_key(&mut app, KeyCode::F3, ButtonState::Released);
        update(&mut app, 10);
        assert_eq!(blinking_items(&mut app), [1]);
        screenshot(&mut app, "select");

        // script works without focus, RESET starts it from the beginning
        let world = app.world_mut();
        let entity = world.query_filtered::<Entity, With<AtariSystem>>().single(world).unwrap();
        world.entity_mut(entity).remove::<Focused>();
        messages::send_message(messages::Message::BinaryData {
            key: "keys".to_string(),
            path: "test.keys".to_string(),
            data: Some(
                b"7s SHIFT 0.5s\n8s SELECT\n9s SPACE\n9s LEFT 1s\n9s FIRE 0.5s\n10s SELECT 0.2s\n14s RESET".to_vec(),
            ),
            slot: Some(0),
        });
        messages::send_message(messages::Message::Reset {
            cold: true,
            disable_basic: Some(true),
        });
        let frame = |app: &mut App| {
            let world = app.world_mut();
            world.query::<&AtariSystem>().single(world).unwrap().frame()
        };
        // CH (code of the last key), STICK0 and STRIG0 set by the OS
        let input = |app: &mut App| {
            let world = app.world_mut();
            let mut system = world.query::<&mut AtariSystem>().single_mut(world).unwrap();
            [0x2fc, 0x278, 0x284].map(|addr| system.read(addr))
        };
        let shift = |app: &mut App| {
            let world = app.world_mut();
            let mut system = world.query::<&mut AtariSystem>().single_mut(world).unwrap();
            system.pokey.read(0xf) & 8 == 0
        };
        update(&mut app, 340);
        assert!(!shift(&mut app));
        update(&mut app, 25);
        assert!(shift(&mut app));
        update(&mut app, 75);
        assert!(!shift(&mut app));
        assert_eq!(input(&mut app), [0xff, 0x0f, 1]);
        update(&mut app, 20);
        assert_eq!(input(&mut app), [0x21, 0x0b, 0]);
        update(&mut app, 25);
        assert_eq!(input(&mut app)[1..], [0x0b, 1]);
        update(&mut app, 35);
        assert_eq!(input(&mut app)[1..], [0x0f, 1]);
        assert_eq!(blinking_items(&mut app), [2]);
        let mut last_frame = 0;
        while frame(&mut app) >= last_frame {
            last_frame = frame(&mut app);
            assert!(last_frame < 710);
            update(&mut app, 1);
        }
        assert!((698..=700).contains(&last_frame), "{last_frame}");
        messages::send_message(messages::Message::BinaryData {
            key: "keys".to_string(),
            path: "test.keys".to_string(),
            data: None,
            slot: Some(0),
        });
        update(&mut app, 400);
        assert_eq!(blinking_items(&mut app), [0]);
        app.world_mut().entity_mut(entity).insert(Focused);

        // shift alone on the real keyboard
        send_key(&mut app, KeyCode::ShiftLeft, ButtonState::Pressed);
        update(&mut app, 3);
        assert!(shift(&mut app));
        send_key(&mut app, KeyCode::ShiftLeft, ButtonState::Released);
        update(&mut app, 3);
        assert!(!shift(&mut app));

        // KIL opcode stops the CPU until reset, the rest is still running
        for cmd in ["write 600 02", "pc 600"] {
            messages::send_message(messages::Message::Command {
                cmd: cmd.to_string(),
            });
        }
        update(&mut app, 10);
        let cpu_state = |app: &mut App| {
            let world = app.world_mut();
            let cpu = world.query::<&CPU>().single(world).unwrap();
            (cpu.jammed, cpu.cpu.get_program_counter())
        };
        assert_eq!(cpu_state(&mut app), (true, 0x600));
        messages::send_message(messages::Message::Reset {
            cold: true,
            disable_basic: Some(true),
        });
        update(&mut app, 400);
        assert!(!cpu_state(&mut app).0);
        assert_eq!(blinking_items(&mut app), [0]);
    }

    #[test]
    fn kil_opcodes() {
        let opcodes = (0..=255).filter(|opcode| is_kil(*opcode));
        assert_eq!(
            opcodes.collect::<Vec<_>>(),
            [0x02, 0x12, 0x22, 0x32, 0x42, 0x52, 0x62, 0x72, 0x92, 0xb2, 0xd2, 0xf2]
        );
    }
}
