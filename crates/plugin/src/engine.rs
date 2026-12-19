// SPDX-License-Identifier: AGPL-3.0-only
//! The audio side, the same for both formats.

use crate::params::{self, COUNT, Values, of_band, param};
use std::sync::atomic::{AtomicU16, AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, PoisonError};
use tonal_alloy_design::{DirectForm, FilterSpec, FilterType, Slope};
use tonal_alloy_dsp::{
    Audition, BAND_COUNT, BandState, ChannelMode, Dynamics, DynamicsState, Equalizer, Link,
    MAX_CHANNELS, Smoothing, Threshold,
};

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

/// The latency the host counts on while the plugin runs. It only changes together with the delay:
/// when the host restarts the plugin, or through [`change`](Self::change). The audio thread does
/// not use this.
#[derive(Default)]
pub struct Latency(Mutex<Option<(f64, u32)>>);

impl Latency {
    /// Takes note that the plugin runs, at a sample rate, or no longer does.
    pub fn set(&self, running: Option<(f64, &Engine)>) {
        let running = running.map(|(rate, engine)| (rate, engine.equalizer.latency() as u32));
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = running;
    }

    /// In samples, if the plugin runs.
    pub fn get(&self) -> Option<u32> {
        let running = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        running.map(|(_, samples)| samples)
    }

    /// Takes the latency that the settings ask for, if it is another one, and returns it. The
    /// caller brings it to the engine and to the host.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn change(&self, values: &Values) -> Option<u32> {
        let wanted = self.wanted(values)?;
        if let Some((_, samples)) = &mut *self.0.lock().unwrap_or_else(PoisonError::into_inner) {
            *samples = wanted;
        }
        Some(wanted)
    }

    /// What the settings would make of it, if that is something else.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn wanted(&self, values: &Values) -> Option<u32> {
        let (rate, samples) = (*self.0.lock().unwrap_or_else(PoisonError::into_inner))?;
        Some(latency_of(values, rate)).filter(|wanted| *wanted != samples)
    }
}

/// The latency in samples that these settings make.
pub fn latency_of(values: &Values, sample_rate: f64) -> u32 {
    in_samples(values.get(params::LOOKAHEAD), sample_rate)
}

fn in_samples(ms: f64, sample_rate: f64) -> u32 {
    (ms / 1000.0 * sample_rate).round() as u32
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
        let most = in_samples(param(params::LOOKAHEAD).legal(f64::INFINITY), sample_rate);
        let mut engine = Self {
            side: SideInput {
                sound: std::array::from_fn(|_| vec![0.0; max_frames]),
                channels: 0,
                at: 0,
            },
            equalizer: Equalizer::new(sample_rate, Smoothing::default())
                .with_lookahead(latency_of(values, sample_rate) as usize, most as usize),
            values: std::array::from_fn(|i| param(i).field.default),
            changed: [false; BAND_COUNT],
            soloed: None,
        };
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

    /// Changes the latency while the sound goes on, for hosts that do not restart the plugin.
    pub fn set_latency(&mut self, samples: u32) {
        self.equalizer.set_lookahead(samples as usize);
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
            (_, params::PARALLEL) => self.equalizer.set_parallel(plain >= 0.5),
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
        assert_eq!(latency.wanted(&values), Some(480));
        assert_eq!(place(&mut engine), Some(240));
        // or until both change together
        assert_eq!(latency.change(&values), Some(480));
        assert_eq!((latency.get(), latency.wanted(&values)), (Some(480), None));
        engine.set_latency(480);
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
