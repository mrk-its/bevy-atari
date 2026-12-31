use std::cell::RefCell;
use std::sync::Arc;

use crate::EmulatorConfig;
pub use bevy::prelude::*;
use rand::rngs::SmallRng;
use rand::{Rng, SeedableRng};
#[cfg(target_arch = "wasm32")]
#[path = "web.rs"]
mod audio;

#[cfg(not(target_arch = "wasm32"))]
#[path = "native.rs"]
mod audio;

const RANDOM: usize = 0x0A;
const KBCODE: usize = 0x09;
const SKCTL: usize = 0x0f;
const SKSTAT: usize = 0x0f;
const IRQST: usize = 0x0e;
const IRQEN: usize = 0x0e;

pub const CLOCK_177: f32 = 1778400.0;
pub const DIVIDER_64K: u32 = 28;
pub const DIVIDER_15K: u32 = 114;

bitflags! {
    #[derive(Default)]
    pub struct AUDCTL: u8 {
        const CLOCK_15 = 1;
        const CH2_HIGH_PASS = 2;
        const CH1_HIGH_PASS = 4;
        const CH34_LINKED_CNT = 8;
        const CH12_LINKED_CNT = 16;
        const CH3_FAST_CLOCK = 32;
        const CH1_FAST_CLOCK = 64;
        const POLY_9BIT = 128;
    }
}
bitflags! {
    pub struct AUDC: u8 {
        const NOT_5BIT = 128;
        const NOISE_4BIT = 64;
        const NOT_NOISE = 32;
        const VOL_ONLY = 16;
        const VOL_MASK = 15;
    }
}

bitflags! {
    pub struct IRQ: u8 {
        const BRK = 0x80;
        const KEY = 0x40;
        const SIN = 0x20;
        const SOUT = 0x10;
        const SCMP = 0x08;
        const T4 = 0x04;
        const T2 = 0x02;
        const T1 = 0x01;
    }
}

pub struct PokeyRegWrite {
    index: u8,
    value: u8,
    timestamp: u64,
}

/// AUDF1-4, AUDC1-4, AUDCTL and console speaker
const N_REGS: usize = 10;

#[derive(Default)]
pub struct PokeyRegQueue {
    pub stereo: bool,
    queue: [Vec<PokeyRegWrite>; 2],
    /// the last written values
    regs: [[u8; N_REGS]; 2],
    pub total_cycles: u64,
}

impl PokeyRegQueue {
    pub fn write(&mut self, index: u8, value: u8) {
        let pokey_index = if !self.stereo {
            0
        } else {
            ((index >> 4) & 1) as usize
        };
        let index = index & 0xf;
        if let Some(reg) = self.regs[pokey_index].get_mut(index as usize) {
            *reg = value;
        }
        self.queue[pokey_index].push(PokeyRegWrite {
            index,
            value,
            timestamp: self.total_cycles,
        })
    }

    fn clear(&mut self) {
        self.queue.iter_mut().for_each(Vec::clear);
    }

    /// Replaces queued writes with the current state of all registers
    fn sync(&mut self) {
        for (queue, regs) in self.queue.iter_mut().zip(&self.regs) {
            queue.clear();
            queue.extend(regs.iter().enumerate().map(|(index, value)| PokeyRegWrite {
                index: index as u8,
                value: *value,
                timestamp: self.total_cycles,
            }));
        }
    }
}
pub struct Pokey {
    audio_context: audio::Context,
    muted: bool,
    /// some register writes were not sent to audio context
    needs_sync: bool,
    kbcode: u8,
    skstat: u8,
    /// the pressed key needs other state of shift than the real one
    shift_override: bool,
    irqst: u8,
    pub irqen: IRQ,
    rng: SmallRng,
    pub pokey_reg_queue: Arc<RefCell<PokeyRegQueue>>,
    pub delta_t: f64,
}

impl Default for Pokey {
    fn default() -> Self {
        let rng = SmallRng::from_seed([0; if cfg!(target_arch = "wasm32") { 16 } else { 32 }]);

        Self {
            muted: false,
            needs_sync: false,
            rng,
            kbcode: 0xff,
            skstat: 0xff,
            shift_override: false,
            irqst: 0xff,
            irqen: IRQ::from_bits_truncate(0xff),
            pokey_reg_queue: Default::default(),
            delta_t: 0.0,
            audio_context: Default::default(),
        }
    }
}
unsafe impl Send for Pokey {}
unsafe impl Sync for Pokey {}

impl Pokey {
    pub fn read(&mut self, addr: usize) -> u8 {
        let addr = addr & 0xf;
        let value = match addr {
            RANDOM => self.rng.gen(),
            KBCODE => self.kbcode,
            IRQST => self.irqst,
            SKSTAT => self.skstat,
            _ => 0xff,
        };
        // warn!("POKEY read: {:02x}: {:02x}", addr, value);
        value
    }
    pub fn mute(&mut self, muted: bool) {
        self.muted = muted;
    }
    // const IDLE_DELAY: usize = 2;

    pub fn send_regs(&mut self) {
        if self.muted || !self.audio_context.is_running() {
            self.pokey_reg_queue.borrow_mut().clear();
            self.needs_sync = true;
            return;
        }
        let mut reg_queue = self.pokey_reg_queue.borrow_mut();
        if self.needs_sync {
            reg_queue.sync();
            self.needs_sync = false;
        }

        let audio_context_time = self.audio_context.current_time();

        let atari_time = reg_queue.total_cycles as f64 / (312.0 * 114.0 * 50.0);

        let time_diff = atari_time - self.delta_t - audio_context_time;
        if time_diff.abs() >= 0.05 {
            self.delta_t = atari_time - audio_context_time;
            info!("too big time diff: {}, syncing", time_diff,);
        }

        let reg_queues = if reg_queue.stereo {
            &reg_queue.queue[..]
        } else {
            &reg_queue.queue[..1]
        };

        self.audio_context.send_regs(reg_queues, self.delta_t);
        reg_queue.clear();
    }

    pub fn scanline_tick(&mut self, _scanline: usize) {}

    pub fn write(&mut self, addr: usize, value: u8) {
        if addr & 0xf <= 8 {
            self.pokey_reg_queue.borrow_mut().write(addr as u8, value)
        }

        let addr = addr & 0xf;
        match addr {
            SKCTL => {
                if value & 3 == 0 {
                    // info!("POKEY reset!");
                }
            }
            IRQEN => {
                self.irqen = IRQ::from_bits_truncate(value);
                self.irqst |= !self.irqen.bits;
            }
            _ => (),
        }
    }

    pub fn release_key(&mut self) {
        self.skstat |= 0xc;
    }

    /// Shift has its own bit in SKSTAT, it works without any other key too
    pub fn set_shift(&mut self, is_pressed: bool) {
        let is_key_pressed = self.skstat & 4 == 0;
        if !(is_key_pressed && self.shift_override) {
            self.skstat = self.skstat & !8 | ((!is_pressed as u8) << 3);
        }
    }

    pub fn key_press(
        &mut self,
        event: &KeyCode,
        is_pressed: bool,
        is_shift: bool,
        is_ctl: bool,
        config: &EmulatorConfig,
    ) -> bool {
        let mut is_ctl = is_ctl;
        let is_shift_pressed = is_shift;
        let mut is_shift = is_shift;

        let kbcode = match *event {
            KeyCode::Digit1 => 0x1f,
            KeyCode::Digit2 => {
                if is_shift {
                    0x35
                } else {
                    0x1e
                }
            }
            KeyCode::Digit3 => 0x1a,
            KeyCode::Digit4 => 0x18,
            KeyCode::Digit5 => 0x1d,
            KeyCode::Digit6 => {
                if is_shift {
                    0x07
                } else {
                    0x1b
                }
            }
            KeyCode::Digit7 => {
                if is_shift {
                    0x1b
                } else {
                    0x33
                }
            }
            KeyCode::Digit8 => {
                if is_shift {
                    is_shift = false;
                    0x7
                } else {
                    0x35
                }
            }
            KeyCode::Digit9 => 0x30,
            KeyCode::Digit0 => 0x32,
            KeyCode::KeyA => 0x3f,
            KeyCode::KeyB => 0x15,
            KeyCode::KeyC => 0x12,
            KeyCode::KeyD => 0x3a,
            KeyCode::KeyE => 0x2a,
            KeyCode::KeyF => 0x38,
            KeyCode::KeyG => 0x3d,
            KeyCode::KeyH => 0x39,
            KeyCode::KeyI => 0x0d,
            KeyCode::KeyJ => 0x01,
            KeyCode::KeyK => 0x05,
            KeyCode::KeyL => 0x00,
            KeyCode::KeyM => 0x25,
            KeyCode::KeyN => 0x23,
            KeyCode::KeyO => 0x08,
            KeyCode::KeyP => 0x0a,
            KeyCode::KeyQ => 0x2f,
            KeyCode::KeyR => 0x28,
            KeyCode::KeyS => 0x3e,
            KeyCode::KeyT => 0x2d,
            KeyCode::KeyU => 0x0b,
            KeyCode::KeyV => 0x10,
            KeyCode::KeyW => 0x2e,
            KeyCode::KeyX => 0x16,
            KeyCode::KeyY => 0x2b,
            KeyCode::KeyZ => 0x17,
            KeyCode::Escape => 0x1c,
            KeyCode::CapsLock => 0x3c,
            // KeyCode::ControlLeft => {}
            // KeyCode::ShiftLeft => {}
            // KeyCode::ControlRight => {}
            // KeyCode::ShiftRight => {}
            KeyCode::Backspace => 0x34,
            KeyCode::Enter => 0x0c,
            KeyCode::Space => 0x21,
            KeyCode::NumpadMultiply => 0x07,
            KeyCode::NumpadAdd => 0x06,
            KeyCode::Comma => {
                if is_shift {
                    is_shift = false;
                    0x36
                } else {
                    0x20
                }
            }
            KeyCode::Period => {
                if is_shift {
                    is_shift = false;
                    0x37
                } else {
                    0x22
                }
            }
            KeyCode::Semicolon => 0x02,
            KeyCode::Slash => 0x26,
            KeyCode::Tab => 0x2c,
            KeyCode::Minus => 0x0e,
            KeyCode::BracketLeft => {
                is_shift = true;
                0x20
            }
            KeyCode::BracketRight => {
                is_shift = true;
                0x22
            }
            KeyCode::Equal => {
                if is_shift {
                    is_shift = false;
                    0x06
                } else {
                    0x0f
                }
            }
            KeyCode::Quote => {
                if is_shift {
                    0x1e
                } else {
                    is_shift = true;
                    0x33
                }
            }
            KeyCode::Backslash => {
                if is_shift {
                    0x0f
                } else {
                    is_shift = true;
                    0x06
                }
            }
            KeyCode::F1 => 0x11,
            KeyCode::F7 => {
                // break
                if is_pressed {
                    self.irqst &= !0x80;
                    self.skstat = 0xff;
                    self.kbcode = 0xff;
                }
                return is_pressed;
            }
            // KeyCode::CapsLock => 0x3c,
            KeyCode::ArrowUp => {
                is_ctl = (is_ctl || config.arrows_force_ctl) ^ config.arrows_neg_ctl;
                0x0e
            }
            KeyCode::ArrowDown => {
                is_ctl = (is_ctl || config.arrows_force_ctl) ^ config.arrows_neg_ctl;
                0x0f
            }
            KeyCode::ArrowLeft => {
                is_ctl = (is_ctl || config.arrows_force_ctl) ^ config.arrows_neg_ctl;
                0x06
            }
            KeyCode::ArrowRight => {
                is_ctl = (is_ctl || config.arrows_force_ctl) ^ config.arrows_neg_ctl;
                0x07
            }
            _ => return false,
        };
        self.shift_override = is_shift != is_shift_pressed;
        self.kbcode = self.kbcode & 0x3f | ((is_shift as u8) << 6) | ((is_ctl as u8) << 7);
        self.skstat = self.skstat & !(0xc) | ((!is_shift as u8) << 3) | ((!is_pressed as u8) << 2);
        if is_pressed {
            self.kbcode = self.kbcode & !0x3f | kbcode & 0x3f;
            self.irqst &= !0x40;
        };
        // info!("kbcode: {:?}, is_pressed: {:?}", self.kbcode, is_pressed);
        is_pressed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shift_state() {
        let config = serde_json::from_str("{}").unwrap();
        let mut pokey = Pokey::default();
        let shift = |pokey: &mut Pokey| pokey.read(SKSTAT) & 8 == 0;
        // alone
        pokey.set_shift(true);
        assert!(shift(&mut pokey) && pokey.read(SKSTAT) & 4 != 0);
        assert_eq!(pokey.read(KBCODE), 0xff);
        pokey.set_shift(false);
        assert!(!shift(&mut pokey));
        // pressed and released while other key is held
        pokey.key_press(&KeyCode::Space, true, false, false, &config);
        pokey.set_shift(true);
        assert!(shift(&mut pokey));
        pokey.set_shift(false);
        assert!(!shift(&mut pokey));
        // [ is shift + , on Atari
        pokey.key_press(&KeyCode::BracketLeft, true, false, false, &config);
        pokey.set_shift(false);
        assert!(shift(&mut pokey));
        pokey.key_press(&KeyCode::BracketLeft, false, false, false, &config);
        pokey.set_shift(false);
        assert!(!shift(&mut pokey));
    }

    #[test]
    fn sync_replaces_queue_with_current_state() {
        let mut queue = PokeyRegQueue::default();
        queue.write(1, 0xa0);
        queue.write(1, 0xaf);
        queue.clear();
        queue.write(0, 0x10);
        queue.total_cycles = 123;
        queue.sync();
        let writes = queue.queue[0]
            .iter()
            .map(|w| (w.index, w.value, w.timestamp))
            .collect::<Vec<_>>();
        assert_eq!(writes.len(), N_REGS);
        assert_eq!(writes[..3], [(0, 0x10, 123), (1, 0xaf, 123), (2, 0, 123)]);
    }
}
