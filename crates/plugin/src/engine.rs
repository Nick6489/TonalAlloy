// SPDX-License-Identifier: AGPL-3.0-only
//! The audio side, the same for both formats.

use crate::params::{BYPASS, GAIN, PARAMS, Values};
use tonal_alloy_design::{FilterSpec, FilterType, StateVariable};
use tonal_alloy_dsp::{Band, BandState, MAX_CHANNELS, Smoothing};

const CHUNK: usize = 256;

pub struct Engine {
    band: Band<StateVariable>,
    applied: [f64; PARAMS.len()],
}

impl Engine {
    pub fn new(sample_rate: f64, values: &Values) -> Self {
        let applied = std::array::from_fn(|i| values.get(i));
        let mut band = Band::new(spec(applied[GAIN]), sample_rate, Smoothing::default());
        band.set_state(state(applied[BYPASS]));
        Self { band, applied }
    }

    /// Takes over values that changed elsewhere, such as a loaded state.
    pub fn follow(&mut self, values: &Values) {
        for i in 0..PARAMS.len() {
            self.apply(i, values.get(i));
        }
    }

    pub fn apply(&mut self, index: usize, plain: f64) {
        if std::mem::replace(&mut self.applied[index], plain) == plain {
            return;
        }
        match index {
            GAIN => self.band.set_spec(spec(plain)),
            _ => self.band.set_state(state(plain)),
        }
    }

    /// Processes 64-bit buffers where they are.
    pub fn process(&mut self, channels: &mut [&mut [f64]]) {
        self.band.process(channels);
    }

    /// Processes 32-bit buffers, in 64 bits on the way.
    pub fn process_single(&mut self, channels: &mut [&mut [f32]]) {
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
            self.band.process(&mut slices[..count]);
            for (wide, channel) in wide.iter().zip(&mut *channels) {
                for (w, x) in wide.iter().zip(&mut channel[start..start + n]) {
                    *x = *w as f32;
                }
            }
        }
    }
}

fn spec(gain_db: f64) -> FilterSpec {
    FilterSpec {
        kind: FilterType::FlatGain,
        gain_db,
        ..FilterSpec::default()
    }
}

fn state(bypass: f64) -> BandState {
    if bypass >= 0.5 {
        BandState::Bypassed
    } else {
        BandState::On
    }
}
