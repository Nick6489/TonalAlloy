// SPDX-License-Identifier: AGPL-3.0-only
//! The audio side, the same for both formats.

use crate::params::{self, COUNT, Values, of_band, param};
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
use tonal_alloy_design::{DirectForm, FilterSpec, FilterType, Slope};
use tonal_alloy_dsp::{BAND_COUNT, BandState, ChannelMode, Equalizer, MAX_CHANNELS, Smoothing};

const CHUNK: usize = 256;

/// The band to hear alone, as the editor tells the audio thread. Neither saved nor automated.
#[derive(Default)]
pub struct Solo(AtomicU8);

impl Solo {
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn set(&self, band: Option<usize>) {
        let number = band.filter(|b| *b < BAND_COUNT).map_or(0, |b| b as u8 + 1);
        self.0.store(number, Relaxed);
    }

    pub fn get(&self) -> Option<usize> {
        usize::from(self.0.load(Relaxed)).checked_sub(1)
    }
}

pub struct Engine {
    equalizer: Equalizer<DirectForm>,
    values: [f64; COUNT],
    /// Bands to update before the next sample. Several changes at one moment make one update.
    changed: [bool; BAND_COUNT],
    soloed: Option<usize>,
}

impl Engine {
    pub fn new(sample_rate: f64, values: &Values) -> Self {
        let mut engine = Self {
            equalizer: Equalizer::new(sample_rate, Smoothing::default()),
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

    /// Hears one band alone, or all.
    pub fn solo(&mut self, band: Option<usize>) {
        if std::mem::replace(&mut self.soloed, band) != band {
            // first what is already asked for: the band may be new
            self.update();
            self.equalizer.set_solo(band);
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
        }
    }

    /// Processes 64-bit buffers where they are.
    pub fn process(&mut self, channels: &mut [&mut [f64]]) {
        self.update();
        self.equalizer.process(channels);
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
            self.equalizer.process(&mut slices[..count]);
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
        let mut engine = Engine::new(48_000.0, &values);
        let mut level = |band| {
            solo.set(band);
            engine.solo(solo.get());
            let mut low: Vec<f64> = (0..48_000)
                .map(|i| (std::f64::consts::TAU * f64::from(i) / 480.0).sin())
                .collect();
            engine.process(&mut [&mut low]);
            low[24_000..].iter().fold(0.0f64, |m, x| m.max(x.abs()))
        };
        assert!(level(Some(2)) < 0.05);
        assert!((level(None) - 1.0).abs() < 1e-3);
        // there is no such band
        assert!((level(Some(24)) - 1.0).abs() < 1e-3);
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
        Engine::new(48_000.0, &values).process(&mut [&mut l, &mut r]);
        assert!((level(&l) - boost).abs() < 1e-3);
        assert_eq!(r, sine);

        let single: Vec<f32> = sine.iter().map(|x| *x as f32).collect();
        let (mut l32, mut r32) = (single.clone(), single);
        Engine::new(48_000.0, &values).process_single(&mut [&mut l32, &mut r32]);
        let worst = l32
            .iter()
            .zip(&l)
            .fold(0.0f64, |m, (a, b)| m.max((f64::from(*a) - b).abs()));
        assert!(worst < 1e-7, "{worst:e}");
    }
}
