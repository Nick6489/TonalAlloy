// SPDX-License-Identifier: AGPL-3.0-only
//! The audio side, the same for both formats.

use crate::params::{self, COUNT, Values, of_band, param};
use std::sync::atomic::{AtomicU16, AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, PoisonError};
use tonal_alloy_design::{DirectForm, FilterSpec, FilterType, Slope};
use tonal_alloy_dsp::{
    Audition, BAND_COUNT, BandState, ChannelMode, Dynamics, DynamicsState, Equalizer, LinearPhase,
    Link, MAX_CHANNELS, Smoothing, Spectral, Threshold,
};
use tonal_alloy_protocol::Loudness;
use tonal_alloy_protocol::params::Other;

const CHUNK: usize = 256;

/// What to hear instead, as the editor tells the audio thread. Neither saved nor automated.
#[derive(Default)]
pub struct Solo(AtomicU16);

impl Solo {
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn set(&self, what: Option<Audition>) {
        self.0.store(what.map_or(0, Audition::code), Relaxed);
    }

    pub fn get(&self) -> Option<Audition> {
        Audition::from_code(self.0.load(Relaxed))
    }
}

/// How far the dynamics move the gain of each band, as the audio thread tells the editor.
#[derive(Default)]
pub struct Movement([AtomicU32; BAND_COUNT]);

impl Movement {
    pub fn report(&self, engine: &Engine) {
        for (band, to) in self.0.iter().enumerate() {
            let db = engine.equalizer.movement(band) as f32;
            to.store(db.to_bits(), Relaxed);
        }
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn get(&self, band: usize) -> f64 {
        f64::from(f32::from_bits(self.0[band].load(Relaxed)))
    }
}

/// The setting that is not heard. It is only kept, to be saved with the project.
#[derive(Default)]
pub struct Spare(Mutex<Option<Other>>);

impl Spare {
    pub fn set(&self, other: Option<Other>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = other;
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn get(&self) -> Option<Other> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The state to save, with the values that are heard.
    pub fn save(&self, values: &Values) -> Vec<u8> {
        let mut state = values.save();
        let other = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(other) = &*other {
            other.save(&mut state);
        }
        state
    }
}

/// What the editor wants measured, and what the audio thread says of the loudness.
#[derive(Default)]
pub struct Level {
    /// A number for each wish. Odd ones start a measurement, even ones end it.
    wish: AtomicU32,
    compensation_db: AtomicU32,
    difference_db: AtomicU32,
    seconds: AtomicU32,
}

impl Level {
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn measure(&self, is_on: bool) {
        // only the link to the editor writes this
        let last = self.wish.load(Relaxed);
        let next = (last | 1).wrapping_add(if is_on { 2 } else { 1 });
        self.seconds.store(0, Relaxed);
        self.wish.store(next, Relaxed);
    }

    /// For the audio thread, before each block.
    pub fn instruct(&self, engine: &mut Engine) {
        let wish = self.wish.load(Relaxed);
        if std::mem::replace(&mut engine.wish, wish) != wish {
            engine.equalizer.set_measuring(wish % 2 == 1);
        }
    }

    /// The same after each block.
    pub fn report(&self, engine: &Engine) {
        let (difference, seconds) = engine.equalizer.measured();
        for (to, x) in [
            (&self.compensation_db, engine.equalizer.compensation()),
            (&self.difference_db, difference),
            (&self.seconds, seconds),
        ] {
            to.store((x as f32).to_bits(), Relaxed);
        }
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn get(&self) -> Loudness {
        let of = |x: &AtomicU32| f64::from(f32::from_bits(x.load(Relaxed)));
        Loudness {
            compensation_db: of(&self.compensation_db),
            difference_db: of(&self.difference_db),
            seconds: of(&self.seconds),
        }
    }
}

/// The settings that make the latency.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timing {
    /// In samples.
    pub lookahead: u32,
    /// Half the length of the kernels for linear phase or spectral dynamics, in samples; 0 if
    /// nothing needs them.
    pub half: u32,
    /// What comes from `half`, in samples.
    linear: u32,
}

impl Timing {
    pub fn of(values: &Values, sample_rate: f64) -> Self {
        // also while such a band is bypassed, so that it can be automated
        let is_spectral = (0..BAND_COUNT).any(|b| values.get(of_band(b, params::SPECTRAL)) >= 0.5);
        let half = if is_spectral || values.get(params::PHASE) >= 0.5 {
            let shortest = 2048 * LinearPhase::rate_factor(sample_rate) as u32;
            shortest << values.get(params::RESOLUTION) as u32
        } else {
            0
        };
        Self {
            lookahead: in_samples(values.get(params::LOOKAHEAD), sample_rate),
            half,
            linear: match half {
                0 => 0,
                half => LinearPhase::latency_of(half as usize, sample_rate) as u32,
            },
        }
    }

    /// In samples.
    pub fn latency(self) -> u32 {
        self.lookahead + self.linear
    }

    /// Only a lookahead, of so many samples.
    #[cfg(all(test, windows))]
    pub fn ahead(lookahead: u32) -> Self {
        Self {
            lookahead,
            half: 0,
            linear: 0,
        }
    }

    /// What the equalizer needs for it. This takes some milliseconds.
    pub fn linear_phase(self, sample_rate: f64) -> Phase {
        (self.half > 0).then(|| Box::new(LinearPhase::new(self.half as usize, sample_rate)))
    }
}

fn in_samples(ms: f64, sample_rate: f64) -> u32 {
    (ms / 1000.0 * sample_rate).round() as u32
}

/// The latency the host counts on while the plugin runs. It only changes together with the delay:
/// when the host restarts the plugin, or through [`change`](Self::change). The audio thread does
/// not use this.
#[derive(Default)]
pub struct Latency(Mutex<Option<(f64, Timing)>>);

impl Latency {
    /// Takes note that the plugin runs, at a sample rate, or no longer does.
    pub fn set(&self, running: Option<(f64, &Engine)>) {
        let running = running.map(|(rate, engine)| (rate, engine.timing));
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = running;
    }

    /// In samples, if the plugin runs.
    pub fn get(&self) -> Option<u32> {
        let running = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        running.map(|(_, timing)| timing.latency())
    }

    /// Takes the timing that the settings ask for, if it is another one. Returns the sample rate
    /// and the timing before and after. The caller brings it to the engine and to the host.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn change(&self, values: &Values) -> Option<(f64, Timing, Timing)> {
        let wanted = self.wanted(values)?;
        let mut running = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (rate, timing) = running.as_mut()?;
        Some((*rate, std::mem::replace(timing, wanted), wanted))
    }

    /// What the settings would make of it, if that is something else.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn wanted(&self, values: &Values) -> Option<Timing> {
        let (rate, timing) = (*self.0.lock().unwrap_or_else(PoisonError::into_inner))?;
        Some(Timing::of(values, rate)).filter(|wanted| *wanted != timing)
    }
}

type Phase = Option<Box<LinearPhase>>;

/// Brings a new phase to the audio thread, and the old one back, which must not be freed there.
/// The audio thread never waits for it: if the other side is at it, it looks again at the next
/// block.
#[derive(Default)]
pub struct Exchange(Mutex<(Option<Phase>, Phase)>);

impl Exchange {
    /// For the next block.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn offer(&self, new: Phase) {
        let unused = {
            let mut both = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            both.0.replace(new)
        };
        drop(unused);
    }

    /// Frees what came back.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn collect(&self) {
        let old = {
            let mut both = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            both.1.take()
        };
        drop(old);
    }

    /// Takes back what was offered, for an engine that starts with the newest settings.
    pub fn clear(&self) {
        let both = std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner));
        drop(both);
    }
}

/// The sidechain of one block of the host. A copy, because hosts may put it anywhere in memory.
pub struct SideInput {
    sound: [Vec<f64>; MAX_CHANNELS],
    channels: usize,
    /// How much of the block has been processed.
    at: usize,
}

impl SideInput {
    /// Takes the channels of a block, of `len` samples each. None, or more samples than were
    /// announced, means that there is no sidechain.
    pub fn fill<'a, S: Copy + Into<f64> + 'a>(
        &mut self,
        channels: impl Iterator<Item = &'a [S]>,
        len: usize,
    ) {
        (self.channels, self.at) = (0, 0);
        for (to, from) in self.sound.iter_mut().zip(channels) {
            let (Some(to), Some(from)) = (to.get_mut(..len), from.get(..len)) else {
                self.channels = 0;
                return;
            };
            to.iter_mut().zip(from).for_each(|(t, f)| *t = (*f).into());
            self.channels += 1;
        }
    }
}

pub struct Engine {
    equalizer: Equalizer<DirectForm>,
    /// What it started with.
    timing: Timing,
    /// The last wish of [`Level`].
    wish: u32,
    /// Filled by the shell before each block.
    pub side: SideInput,
    values: [f64; COUNT],
    /// Bands to update before the next sample. Several changes at one moment make one update.
    changed: [bool; BAND_COUNT],
    soloed: Option<Audition>,
}

impl Engine {
    /// `max_frames` is the longest block the host has announced.
    pub fn new(sample_rate: f64, max_frames: usize, values: &Values) -> Self {
        let timing = Timing::of(values, sample_rate);
        let most = in_samples(param(params::LOOKAHEAD).legal(f64::INFINITY), sample_rate);
        let mut engine = Self {
            side: SideInput {
                sound: std::array::from_fn(|_| vec![0.0; max_frames]),
                channels: 0,
                at: 0,
            },
            equalizer: Equalizer::new(sample_rate, Smoothing::default())
                .with_lookahead(timing.lookahead as usize, most as usize)
                .with_linear_phase(timing.linear_phase(sample_rate)),
            timing,
            wish: 0,
            values: std::array::from_fn(|i| param(i).field.default),
            changed: [false; BAND_COUNT],
            soloed: None,
        };
        engine
            .equalizer
            .set_phase_linear(values.get(params::PHASE) >= 0.5);
        engine.follow(values);
        engine.update();
        engine.equalizer.settle();
        engine
    }

    /// Takes over values that changed elsewhere, such as a loaded state.
    pub fn follow(&mut self, values: &Values) {
        for i in 0..COUNT {
            self.apply(i, values.get(i));
        }
    }

    /// Changes the lookahead while the sound goes on, for hosts that do not restart the plugin.
    pub fn set_lookahead(&mut self, samples: u32) {
        self.equalizer.set_lookahead(samples as usize);
    }

    /// The same for the phase, which goes through silence.
    pub fn exchange_phase(&mut self, exchange: &Exchange) {
        let Ok(mut both) = exchange.0.try_lock() else {
            return;
        };
        if both.1.is_none() {
            both.1 = self.equalizer.take_old_linear_phase();
        }
        if self.equalizer.can_change_phase()
            && let Some(new) = both.0.take()
        {
            self.equalizer.set_linear_phase(new);
        }
    }

    /// Hears something instead of the equalizer, or not.
    pub fn solo(&mut self, what: Option<Audition>) {
        if std::mem::replace(&mut self.soloed, what) != what {
            // first what is already asked for: the band may be new
            self.update();
            self.equalizer.set_solo(what);
        }
    }

    pub fn apply(&mut self, index: usize, plain: f64) {
        if std::mem::replace(&mut self.values[index], plain) == plain {
            return;
        }
        match (param(index).band, index) {
            (Some(band), _) => self.changed[band] = true,
            (_, params::BYPASS) => self.equalizer.set_bypassed(plain >= 0.5),
            (_, params::OUTPUT_GAIN) => self.equalizer.set_output_gain(plain),
            (_, params::GAIN_SCALE) => self.equalizer.set_gain_scale(plain / 100.0),
            (_, params::INVERT) => self.equalizer.set_inverted(plain >= 0.5),
            (_, params::OUTPUT_CHANNELS) => self
                .equalizer
                .set_output_channels(choice(&ChannelMode::ALL, plain)),
            (_, params::PARALLEL) => self.equalizer.set_parallel(plain >= 0.5),
            (_, params::PHASE) => self.equalizer.set_phase_linear(plain >= 0.5),
            (_, params::COMPENSATION) => self.equalizer.set_compensated(plain >= 0.5),
            (_, params::LINEAR_DYNAMICS) => self.equalizer.set_linear_dynamics(plain >= 0.5),
            _ => {}
        }
    }

    fn update(&mut self) {
        for band in 0..BAND_COUNT {
            if !std::mem::take(&mut self.changed[band]) {
                continue;
            }
            let value = |field| self.values[of_band(band, field)];
            let spec = FilterSpec {
                kind: choice(&FilterType::ALL, value(params::TYPE)),
                slope: choice(&Slope::ALL, value(params::SLOPE)),
                frequency_hz: value(params::FREQUENCY),
                gain_db: value(params::GAIN),
                q: value(params::Q),
                strength: value(params::STRENGTH) / 100.0,
            };
            let states = [BandState::Off, BandState::Bypassed, BandState::On];
            let state = choice(&states, value(params::STATE));
            let mode = choice(&ChannelMode::ALL, value(params::CHANNELS));
            self.equalizer.set_band(band, spec, state, mode);
            self.equalizer
                .set_dynamics(band, self.dynamics(band, &spec));
        }
    }

    fn dynamics(&self, band: usize, spec: &FilterSpec) -> Dynamics {
        use params::*;
        let value = |field| self.values[of_band(band, field)];
        let states = [
            DynamicsState::Off,
            DynamicsState::Bypassed,
            DynamicsState::On,
        ];
        let is_relative = value(THRESHOLD_REFERENCE) >= 0.5;
        let threshold = if value(THRESHOLD_MODE) >= 0.5 {
            Threshold::Automatic {
                offset_db: value(THRESHOLD_OFFSET),
                knee_scale: value(KNEE_SCALE) / 100.0,
            }
        } else if is_relative {
            Threshold::Manual(value(RELATIVE_THRESHOLD))
        } else {
            Threshold::Manual(value(THRESHOLD))
        };
        let kinds = [
            FilterType::BandPass,
            FilterType::LowPass,
            FilterType::HighPass,
            FilterType::FlatGain,
        ];
        let (kind, frequency_hz, q) = if value(DETECTOR_FILTER) >= 0.5 {
            // what a band works on is what it listens to
            let kind = match spec.kind {
                FilterType::Peak => FilterType::BandPass,
                FilterType::LowShelf => FilterType::LowPass,
                FilterType::HighShelf => FilterType::HighPass,
                _ => FilterType::FlatGain,
            };
            (kind, spec.frequency_hz, spec.q)
        } else {
            let kind = choice(&kinds, value(DETECTOR_TYPE));
            (kind, value(DETECTOR_FREQUENCY), value(DETECTOR_Q))
        };
        let is_pass = matches!(kind, FilterType::LowPass | FilterType::HighPass);
        Dynamics {
            state: choice(&states, value(DYNAMICS)),
            target_db: value(TARGET_GAIN),
            threshold,
            is_relative,
            knee_db: value(KNEE),
            attack_ms: value(ATTACK),
            release_ms: value(RELEASE),
            smoothness: value(SMOOTHNESS) / 100.0,
            rms_ms: value(RMS_LENGTH),
            rms_mix: value(RMS_MIX) / 100.0,
            is_external: value(DETECTOR_SOURCE) >= 0.5,
            channels: choice(&ChannelMode::ALL, value(DETECTOR_CHANNELS)),
            link: choice(&Link::ALL, value(DETECTOR_LINK)),
            spectral: (value(SPECTRAL) >= 0.5).then(|| Spectral {
                threshold_db: value(SPECTRAL_THRESHOLD),
                width_octaves: value(SPECTRAL_WIDTH),
            }),
            filter: FilterSpec {
                kind,
                slope: choice(&Slope::ALL, value(DETECTOR_SLOPE)),
                frequency_hz,
                gain_db: 0.0,
                // a pass filter before a detector has no resonance
                q: if is_pass {
                    std::f64::consts::FRAC_1_SQRT_2
                } else {
                    q
                },
                strength: 1.0,
            },
        }
    }

    /// Everything goes through here.
    fn run(&mut self, channels: &mut [&mut [f64]]) {
        let len = channels.first().map_or(0, |c| c.len());
        let from = self.side.at;
        self.side.at += len;
        let side = self.side.sound.each_ref();
        let side = side.map(|s| s.get(from..from + len).unwrap_or_default());
        let is_there = side.iter().all(|s| s.len() == len);
        let count = if is_there { self.side.channels } else { 0 };
        self.equalizer.process_with_side(channels, &side[..count]);
    }

    /// Processes 64-bit buffers where they are.
    pub fn process(&mut self, channels: &mut [&mut [f64]]) {
        self.update();
        self.run(channels);
    }

    /// Processes 32-bit buffers, in 64 bits on the way.
    pub fn process_single(&mut self, channels: &mut [&mut [f32]]) {
        self.update();
        let len = channels.first().map_or(0, |c| c.len());
        let count = channels.len().min(MAX_CHANNELS);
        let mut wide = [[0.0f64; CHUNK]; MAX_CHANNELS];
        for start in (0..len).step_by(CHUNK) {
            let n = CHUNK.min(len - start);
            for (wide, channel) in wide.iter_mut().zip(&*channels) {
                for (w, x) in wide.iter_mut().zip(&channel[start..start + n]) {
                    *w = f64::from(*x);
                }
            }
            let mut slices = wide.each_mut().map(|w| &mut w[..n]);
            self.run(&mut slices[..count]);
            for (wide, channel) in wide.iter().zip(&mut *channels) {
                for (w, x) in wide.iter().zip(&mut channel[start..start + n]) {
                    *x = *w as f32;
                }
            }
        }
    }
}

fn choice<T: Copy>(from: &[T], value: f64) -> T {
    from[(value as usize).min(from.len() - 1)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::Range;

    /// The order of the choices is the order the engine reads them in.
    #[test]
    fn choices_match_what_they_name() {
        let names = |field| match param(of_band(0, field)).field.range {
            Range::Choice(names) => names,
            _ => unreachable!(),
        };
        let plain = |s: String| s.replace(' ', "");
        for (name, kind) in names(params::TYPE).iter().zip(FilterType::ALL).skip(1) {
            assert_eq!(plain(name.to_string()), format!("{kind:?}"));
        }
        for (name, slope) in names(params::SLOPE).iter().zip(Slope::ALL) {
            assert_eq!(
                plain(name.to_string()),
                format!("{}dB/oct", &format!("{slope:?}")[2..])
            );
        }
        for (name, link) in names(params::DETECTOR_LINK).iter().zip(Link::ALL) {
            assert_eq!(name.to_string(), format!("{link:?}"));
        }
        for (name, mode) in names(params::CHANNELS).iter().zip(ChannelMode::ALL) {
            assert_eq!(name.to_string(), format!("{mode:?}"));
        }
    }

    #[test]
    fn a_solo_is_heard_and_ends() {
        let values = Values::default();
        values.set(of_band(2, params::STATE), 2.0);
        values.set(of_band(2, params::FREQUENCY), 8000.0);
        let solo = Solo::default();
        let mut engine = Engine::new(48_000.0, 0, &values);
        let mut level = |what| {
            solo.set(what);
            engine.solo(solo.get());
            let mut low: Vec<f64> = (0..48_000)
                .map(|i| (std::f64::consts::TAU * f64::from(i) / 480.0).sin())
                .collect();
            engine.process(&mut [&mut low]);
            low[24_000..].iter().fold(0.0f64, |m, x| m.max(x.abs()))
        };
        assert!(level(Some(Audition::Range(2))) < 0.05);
        assert!((level(None) - 1.0).abs() < 1e-3);
        // a bell of 0 dB changes nothing
        assert!(level(Some(Audition::Band(2))) < 1e-6);
    }

    /// A loud sidechain pulls the gain down, however the host cuts the block; a silent one and
    /// the loud track itself do not.
    #[test]
    fn the_sidechain_is_heard_where_it_is_asked_for() {
        use params::*;
        let values = Values::default();
        for (field, plain) in [
            (STATE, 2.0),
            (TYPE, 10.0),
            (DYNAMICS, 2.0),
            (TARGET_GAIN, -12.0),
            (THRESHOLD_MODE, 0.0),
            (DETECTOR_SOURCE, 1.0),
            (ATTACK, 1.0),
        ] {
            values.set(of_band(0, field), plain);
        }
        let level = |side: Option<f32>, pieces: usize| {
            let mut engine = Engine::new(48_000.0, 4800, &values);
            let mut last = 0.0;
            for _ in 0..10 {
                let sidechain = side.map(|x| vec![x; 4800]);
                let channels = sidechain.iter().map(|s| &s[..]);
                engine.side.fill(channels, 4800);
                let mut sound = vec![0.5; 4800];
                for piece in sound.chunks_mut(4800 / pieces) {
                    engine.process(&mut [piece]);
                }
                last = sound[4799];
            }
            last / 0.5
        };
        let low = tonal_alloy_design::db_to_gain(-12.0);
        for pieces in [1, 7, 4800] {
            assert!((level(Some(0.5), pieces) - low).abs() < 1e-3, "{pieces}");
        }
        assert!((level(Some(0.0), 3) - 1.0).abs() < 1e-9);
        // without a sidechain it hears nothing, least of all the track
        assert!((level(None, 3) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn the_latency_is_what_is_reported_until_a_restart() {
        let values = Values::default();
        let latency = Latency::default();
        assert_eq!((latency.get(), latency.wanted(&values)), (None, None));
        values.set(params::LOOKAHEAD, 5.0);
        let start = || {
            let engine = Engine::new(48_000.0, 0, &values);
            latency.set(Some((48_000.0, &engine)));
            engine
        };
        let place = |engine: &mut Engine| {
            engine.follow(&values);
            let mut sound = vec![0.0; 2000];
            sound[0] = 1.0;
            engine.process(&mut [&mut sound]);
            sound.iter().position(|x| *x == 1.0)
        };
        let mut engine = start();
        assert_eq!((latency.get(), latency.wanted(&values)), (Some(240), None));
        assert_eq!(place(&mut engine), Some(240));
        values.set(params::LOOKAHEAD, 10.0);
        assert_eq!(latency.get(), Some(240));
        assert_eq!(latency.wanted(&values).map(Timing::latency), Some(480));
        assert_eq!(place(&mut engine), Some(240));
        // or until both change together
        let (_, before, after) = latency.change(&values).unwrap();
        assert_eq!((before.lookahead, after.lookahead), (240, 480));
        assert_eq!((latency.get(), latency.wanted(&values)), (Some(480), None));
        engine.set_lookahead(480);
        engine.process(&mut [&mut vec![0.0; 4800]]);
        assert_eq!(place(&mut engine), Some(480));
        assert_eq!(latency.change(&values), None);
        values.set(params::LOOKAHEAD, 20.0);
        // also when nothing is processed but the sound passes
        values.set(params::BYPASS, 1.0);
        let mut engine = start();
        assert_eq!((latency.get(), latency.wanted(&values)), (Some(960), None));
        assert_eq!(place(&mut engine), Some(960));
        latency.set(None);
        assert_eq!((latency.get(), latency.wanted(&values)), (None, None));
    }

    #[test]
    fn the_loudness_is_measured_as_often_as_asked() {
        let values = Values::default();
        values.set(of_band(0, params::STATE), 2.0);
        values.set(of_band(0, params::TYPE), 10.0);
        values.set(of_band(0, params::GAIN), -6.0);
        let (level, mut engine) = (Level::default(), Engine::new(48_000.0, 0, &values));
        let mut play = |level: &Level| {
            for _ in 0..100 {
                level.instruct(&mut engine);
                engine.process(&mut [&mut [0.25, -0.25].repeat(240)]);
                level.report(&engine);
            }
            level.get()
        };
        assert_eq!(play(&level), Loudness::default());
        for _ in 0..2 {
            level.measure(true);
            let heard = play(&level);
            assert!((heard.difference_db + 6.0).abs() < 1e-4, "{heard:?}");
            assert!((heard.seconds - 1.0).abs() < 1e-4, "{heard:?}");
        }
        level.measure(false);
        assert_eq!(play(&level), Loudness::default());
    }

    /// In minimum phase, the other bands stay as they are and everything is only later.
    #[test]
    fn a_spectral_band_brings_latency_and_leaves_the_phase_alone() {
        let values = Values::default();
        let set = |band, field, plain| values.set(of_band(band, field), plain);
        for (field, plain) in [(params::STATE, 2.0), (params::GAIN, 6.0)] {
            set(0, field, plain);
        }
        let impulse = |values: &Values| {
            let mut sound = vec![0.0; 12_000];
            sound[0] = 1.0;
            let mut engine = Engine::new(48_000.0, 0, values);
            engine.process(&mut [&mut sound]);
            sound
        };
        let before = impulse(&values);
        assert_eq!(Timing::of(&values, 48_000.0).latency(), 0);
        for (field, plain) in [
            (params::STATE, 2.0),
            (params::TARGET_GAIN, 0.0),
            (params::DYNAMICS, 2.0),
            (params::SPECTRAL, 1.0),
        ] {
            set(1, field, plain);
        }
        let latency = Timing::of(&values, 48_000.0).latency() as usize;
        assert_eq!(latency, 4864);
        let after = impulse(&values);
        let pairs = before.iter().zip(&after[latency..]);
        let worst = pairs.fold(0.0f64, |m, (a, b)| m.max((a - b).abs()));
        assert!(worst < 1e-12, "{worst:e}");
    }

    #[test]
    fn the_phase_changes_while_the_sound_goes_on() {
        let values = Values::default();
        let (latency, exchange) = (Latency::default(), Exchange::default());
        let mut engine = Engine::new(48_000.0, 0, &values);
        latency.set(Some((48_000.0, &engine)));
        for (phase, resolution, samples) in [
            (1.0, 1.0, 4864),
            (1.0, 3.0, 19_456),
            (0.0, 3.0, 0),
            (1.0, 0.0, 2816),
        ] {
            values.set(params::PHASE, phase);
            values.set(params::RESOLUTION, resolution);
            let (rate, before, after) = latency.change(&values).unwrap();
            assert!(before.half != after.half);
            exchange.offer(after.linear_phase(rate));
            let mut place = None;
            // a second to change, then an impulse
            for block in 0..220 {
                engine.exchange_phase(&exchange);
                let mut sound = vec![0.0; 480];
                if block == 150 {
                    sound[0] = 1.0;
                }
                engine.process(&mut [&mut sound]);
                let found = sound.iter().position(|x| x.abs() > 0.5);
                place = place.or(found.map(|i| block * 480 + i));
            }
            assert_eq!(latency.get(), Some(samples));
            assert_eq!(place, Some(150 * 480 + samples as usize));
            // the one before came back
            assert_eq!(exchange.0.lock().unwrap().1.is_some(), before.half > 0);
            exchange.collect();
        }
        // a restart at another sample rate takes about as long
        assert_eq!(Timing::of(&values, 96_000.0).latency(), 2 * 2816);
    }

    /// From a saved state to the sound, in both sample formats.
    #[test]
    fn a_saved_band_is_heard() {
        let saved = Values::default();
        for (field, plain) in [
            (params::STATE, 2.0),
            (params::FREQUENCY, 1000.0),
            (params::GAIN, 12.0),
            (params::CHANNELS, 1.0),
        ] {
            saved.set(of_band(23, field), plain);
        }
        saved.set(params::GAIN_SCALE, 50.0);
        let values = Values::default();
        assert!(values.load(&saved.save()));

        let sine: Vec<f64> = (0..48_000)
            .map(|i| 0.1 * (std::f64::consts::TAU * f64::from(i) / 48.0).sin())
            .collect();
        let level = |x: &[f64]| x[24_000..].iter().fold(0.0f64, |m, v| m.max(v.abs())) / 0.1;
        let boost = tonal_alloy_design::db_to_gain(6.0);

        let (mut l, mut r) = (sine.clone(), sine.clone());
        Engine::new(48_000.0, 0, &values).process(&mut [&mut l, &mut r]);
        assert!((level(&l) - boost).abs() < 1e-3);
        assert_eq!(r, sine);

        let single: Vec<f32> = sine.iter().map(|x| *x as f32).collect();
        let (mut l32, mut r32) = (single.clone(), single);
        Engine::new(48_000.0, 0, &values).process_single(&mut [&mut l32, &mut r32]);
        let worst = l32
            .iter()
            .zip(&l)
            .fold(0.0f64, |m, (a, b)| m.max((f64::from(*a) - b).abs()));
        assert!(worst < 1e-7, "{worst:e}");
    }
}
