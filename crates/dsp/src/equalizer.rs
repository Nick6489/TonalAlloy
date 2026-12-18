// SPDX-License-Identifier: AGPL-3.0-only
// The order of the channel groups follows Controller::processDynamic of ZL Equalizer 2 at
// abc6de9d (Copyright (C) 2026 zsliu98, AGPL-3.0).
//! All bands together: routing, overall gain, polarity and bypass.

use crate::band::{Band, BandState, fade_curve};
use crate::filter::CHUNK;
use crate::smooth::{Glide, Ramp, Smoothing};
use crate::solo::{self, Solo};
use tonal_alloy_design::{FilterSpec, GAIN_RANGE_DB, Realization, db_to_gain};

/// How many bands an equalizer has.
pub const BAND_COUNT: usize = 24;

/// What part of a stereo signal a band works on. On a mono signal every band works on all of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChannelMode {
    /// Both channels alike.
    Stereo,
    /// The left channel only.
    Left,
    /// The right channel only.
    Right,
    /// What both channels share: `(left + right) / 2`.
    Mid,
    /// Their difference: `(left - right) / 2`.
    Side,
}

impl ChannelMode {
    /// Every mode, in processing order.
    pub const ALL: [Self; 5] = [Self::Stereo, Self::Left, Self::Right, Self::Mid, Self::Side];
}

struct Slot<R> {
    band: Band<R>,
    /// The filter asked for, before gain scaling.
    spec: FilterSpec,
    state: BandState,
    mode: ChannelMode,
    /// Differs from `mode` while the band fades out to change channels.
    wanted_mode: ChannelMode,
}

/// The equalizer. Bands run one after the other: first all stereo ones, then left, right, mid
/// and side. The groups matter because left or right bands and mid or side bands do not give
/// the same result in another order. Within a group the order makes no difference.
///
/// Memory is allocated when it is created and never again.
pub struct Equalizer<R> {
    slots: Vec<Slot<R>>,
    /// The band to hear alone.
    soloed: Option<usize>,
    solo: Solo<R>,
    gain_scale: f64,
    output_db: Glide,
    /// From 1 to -1 when the polarity is inverted.
    polarity: Ramp,
    /// 1 when the equalizer is heard, 0 when bypassed.
    presence: Ramp,
    sample_rate: f64,
    smoothing: Smoothing,
}

impl<R: Realization> Equalizer<R> {
    /// An equalizer with all bands off.
    ///
    /// # Panics
    /// If the sample rate is not a positive number.
    pub fn new(sample_rate: f64, smoothing: Smoothing) -> Self {
        let spec = FilterSpec::default();
        Self {
            slots: (0..BAND_COUNT)
                .map(|_| Slot {
                    band: Band::new(spec, sample_rate, smoothing),
                    spec,
                    state: BandState::Off,
                    mode: ChannelMode::Stereo,
                    wanted_mode: ChannelMode::Stereo,
                })
                .collect(),
            soloed: None,
            solo: Solo::new(sample_rate, smoothing),
            gain_scale: 1.0,
            output_db: Glide::at(0.0, smoothing.path),
            polarity: Ramp::at(1.0),
            presence: Ramp::at(1.0),
            sample_rate,
            smoothing,
        }
    }

    /// Sets everything about one band. A band that changes channels fades out, moves, and
    /// fades in again.
    ///
    /// # Panics
    /// If there is no such band.
    pub fn set_band(
        &mut self,
        index: usize,
        spec: FilterSpec,
        state: BandState,
        mode: ChannelMode,
    ) {
        let slot = &mut self.slots[index];
        slot.spec = spec.sanitized();
        slot.state = state;
        slot.wanted_mode = mode;
        if mode != slot.mode && !slot.band.is_idle() {
            slot.band.set_state(BandState::Off);
        } else {
            slot.settle(self.gain_scale);
        }
        if self.soloed == Some(index) {
            self.solo.go(self.choice());
        }
    }

    /// Hears only what one band works on: that part of the input, before any band changes it
    /// and without the output gain. A band that is off cannot be heard alone; a bypassed one
    /// can. `None` ends it.
    pub fn set_solo(&mut self, band: Option<usize>) {
        self.soloed = band.filter(|b| *b < BAND_COUNT);
        self.solo.go(self.choice());
    }

    fn choice(&self) -> Option<solo::Choice> {
        let index = self.soloed?;
        let slot = &self.slots[index];
        (slot.state != BandState::Off).then_some((index, slot.spec, slot.wanted_mode))
    }

    /// Multiplies the gain in dB of every band. 1 changes nothing, 0 flattens, -1 inverts.
    pub fn set_gain_scale(&mut self, scale: f64) {
        if scale.is_finite() && scale != self.gain_scale {
            self.gain_scale = scale;
            for slot in &mut self.slots {
                slot.band.set_spec(slot.scaled(scale));
            }
        }
    }

    /// Sets the gain after all bands.
    pub fn set_output_gain(&mut self, db: f64) {
        if db.is_finite() {
            let samples = self.smoothing.gain * self.sample_rate;
            self.output_db.go(db, samples);
        }
    }

    /// Inverts the output, or not.
    pub fn set_inverted(&mut self, inverted: bool) {
        let to = if inverted { -1.0 } else { 1.0 };
        self.polarity
            .go_over(to, self.smoothing.fade * self.sample_rate);
    }

    /// Returns the input unchanged, or not. The bands follow the signal meanwhile.
    pub fn set_bypassed(&mut self, bypassed: bool) {
        let to = if bypassed { 0.0 } else { 1.0 };
        self.presence
            .go_over(to, self.smoothing.fade * self.sample_rate);
    }

    /// Arrives at once at everything asked for, and forgets the signal. Called before playback
    /// starts, so that the first sample is already right.
    pub fn settle(&mut self) {
        for slot in &mut self.slots {
            slot.settle(self.gain_scale);
            slot.band.settle();
        }
        self.solo.settle();
        self.output_db = Glide::at(self.output_db.target(), self.smoothing.path);
        self.polarity = Ramp::at(self.polarity.target());
        self.presence = Ramp::at(self.presence.target());
    }

    /// Processes one or two channels of equal length in place. Nothing is clipped.
    ///
    /// # Panics
    /// If there are more than two channels or their lengths differ.
    pub fn process(&mut self, channels: &mut [&mut [f64]]) {
        match channels {
            [] => {}
            [a] => self.run([a]),
            [a, b] => self.run([a, b]),
            _ => panic!("at most {} channels", crate::MAX_CHANNELS),
        }
    }

    fn run<const C: usize>(&mut self, mut io: [&mut [f64]; C]) {
        let len = io[0].len();
        assert!(io.iter().all(|c| c.len() == len), "channel lengths differ");
        let mut start = 0;
        while start < len {
            // a piece ends where a band changes channels, so that it does so on time
            let n = self
                .slots
                .iter()
                .filter(|s| s.mode != s.wanted_mode)
                .map(|s| s.band.fade_remaining())
                .chain(self.solo.until_change())
                .fold(CHUNK.min(len - start), usize::min)
                .max(1);
            let mut piece = io.each_mut().map(|c| &mut c[start..start + n]);
            let mut dry = [[0.0; CHUNK]; C];
            for (dry, wet) in dry.iter_mut().zip(&piece) {
                dry[..n].copy_from_slice(wet);
            }
            self.run_bands(&mut piece);
            let solo = self.solo.render(&dry, n);
            self.finish(&dry, solo.as_ref(), &mut piece);
            for slot in &mut self.slots {
                if slot.mode != slot.wanted_mode && slot.band.is_idle() {
                    slot.settle(self.gain_scale);
                }
            }
            start += n;
        }
    }

    fn run_bands(&mut self, io: &mut [&mut [f64]]) {
        for mode in ChannelMode::ALL {
            let mut is_mid_side = false;
            for slot in self.slots.iter_mut().filter(|s| s.mode == mode) {
                if slot.band.is_idle() {
                    continue;
                }
                let [left, right] = io else {
                    slot.band.process(io);
                    continue;
                };
                match mode {
                    ChannelMode::Stereo => slot.band.process(&mut [left, right]),
                    ChannelMode::Left => slot.band.process(&mut [left]),
                    ChannelMode::Right => slot.band.process(&mut [right]),
                    ChannelMode::Mid | ChannelMode::Side => {
                        if !is_mid_side {
                            is_mid_side = true;
                            to_mid_side(left, right);
                        }
                        let channel = if mode == ChannelMode::Mid {
                            left
                        } else {
                            right
                        };
                        slot.band.process(&mut [channel]);
                    }
                }
            }
            if is_mid_side && let [left, right] = io {
                to_left_right(left, right);
            }
        }
    }

    /// Output gain and polarity, then solo, then bypass.
    fn finish<const C: usize>(
        &mut self,
        dry: &[[f64; CHUNK]; C],
        solo: Option<&[[f64; CHUNK]; C]>,
        io: &mut [&mut [f64]; C],
    ) {
        let n = io[0].len();
        let moving = self.output_db.is_moving()
            || self.polarity.remaining() > 0
            || self.presence.remaining() > 0;
        if !moving && solo.is_none() {
            let gain = db_to_gain(self.output_db.next()) * self.polarity.next();
            let bypassed = self.presence.next() == 0.0;
            for (io, dry) in io.iter_mut().zip(dry) {
                if bypassed {
                    io.copy_from_slice(&dry[..n]);
                } else if gain != 1.0 {
                    io.iter_mut().for_each(|x| *x *= gain);
                }
            }
            return;
        }
        for i in 0..n {
            let gain = db_to_gain(self.output_db.next()) * self.polarity.next();
            let k = fade_curve(self.presence.next());
            let alone = solo.map_or(0.0, |_| fade_curve(self.solo.next_presence()));
            for (c, io) in io.iter_mut().enumerate() {
                let mut x = io[i] * gain;
                if let Some(solo) = solo {
                    x = mix(x, solo[c][i], alone);
                }
                io[i] = mix(dry[c][i], x, k);
            }
        }
    }
}

impl<R: Realization> Slot<R> {
    fn scaled(&self, scale: f64) -> FilterSpec {
        let gain_db = (self.spec.gain_db * scale).clamp(GAIN_RANGE_DB.0, GAIN_RANGE_DB.1);
        FilterSpec {
            gain_db,
            ..self.spec
        }
    }

    /// Brings the band to everything asked for. It is idle or already on the right channels.
    fn settle(&mut self, scale: f64) {
        self.mode = self.wanted_mode;
        self.band.set_spec(self.scaled(scale));
        self.band.set_state(self.state);
    }
}

/// From `a` to `b`, exact at both ends.
fn mix(a: f64, b: f64, k: f64) -> f64 {
    if k == 1.0 { b } else { a + k * (b - a) }
}

pub(crate) fn to_mid_side(left: &mut [f64], right: &mut [f64]) {
    for (l, r) in left.iter_mut().zip(right) {
        (*l, *r) = (0.5 * (*l + *r), 0.5 * (*l - *r));
    }
}

pub(crate) fn to_left_right(mid: &mut [f64], side: &mut [f64]) {
    for (m, s) in mid.iter_mut().zip(side) {
        (*m, *s) = (*m + *s, *m - *s);
    }
}
