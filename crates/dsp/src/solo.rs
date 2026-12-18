// SPDX-License-Identifier: AGPL-3.0-only
// What a soloed band lets through follows Controller::updateSoloFilter of ZL Equalizer 2 at
// abc6de9d (Copyright (C) 2026 zsliu98, AGPL-3.0). The transitions are our own.
//! Solo: hearing only the part of the input that one band works on.

use crate::band::{Band, BandState, fade_curve};
use crate::equalizer::{ChannelMode, to_left_right, to_mid_side};
use crate::filter::CHUNK;
use crate::smooth::{Ramp, Smoothing};
use std::f64::consts::FRAC_1_SQRT_2;
use tonal_alloy_design::{FilterSpec, FilterType, Realization, Slope};

/// The filter that lets through what a band works on: its range for a bell, notch or band
/// pass, and for shelves and cuts the side that they change. A tilt changes everything.
fn audition(spec: FilterSpec) -> FilterSpec {
    use FilterType::*;
    let (kind, slope, q) = match spec.kind {
        Peak | Notch | BandPass => (BandPass, spec.slope, spec.q),
        // a first-order all pass has no Q
        AllPass if spec.slope == Slope::Db6 => (BandPass, Slope::Db12, FRAC_1_SQRT_2),
        AllPass => (BandPass, Slope::Db12, spec.q),
        LowShelf | HighPass => (LowPass, spec.slope, FRAC_1_SQRT_2),
        HighShelf | LowPass => (HighPass, spec.slope, FRAC_1_SQRT_2),
        TiltShelf | FlatTilt | FlatGain => (FlatGain, Slope::Db12, FRAC_1_SQRT_2),
    };
    FilterSpec {
        kind,
        slope,
        q,
        gain_db: 0.0,
        ..spec
    }
}

/// A band to hear: its number, filter and channels.
pub(crate) type Choice = (usize, FilterSpec, ChannelMode);

/// Fades between the equalizer and the soloed part of its input. To another band or other
/// channels it goes through silence, since no state carries over.
pub(crate) struct Solo<R> {
    wanted: Option<Choice>,
    /// The band and channels `filter` is for.
    heard: (usize, ChannelMode),
    filter: Band<R>,
    /// 0 for a moment while `heard` changes, else 1.
    level: Ramp,
    /// 0 when the equalizer is heard, 1 when the solo is.
    presence: Ramp,
    fade_samples: f64,
}

impl<R: Realization> Solo<R> {
    pub(crate) fn new(sample_rate: f64, smoothing: Smoothing) -> Self {
        let mut filter = Band::new(FilterSpec::default(), sample_rate, smoothing);
        filter.set_state(BandState::On);
        Self {
            wanted: None,
            heard: (0, ChannelMode::Stereo),
            filter,
            level: Ramp::at(1.0),
            presence: Ramp::at(0.0),
            fade_samples: smoothing.fade * sample_rate,
        }
    }

    fn is_silent(&self) -> bool {
        self.presence.target() == 0.0 && self.presence.remaining() == 0
    }

    fn is_between(&self) -> bool {
        self.level.target() == 0.0
    }

    /// Hears a band, or nothing. Repeating the same changes nothing.
    pub(crate) fn go(&mut self, to: Option<Choice>) {
        self.wanted = to;
        let Some((index, spec, mode)) = to else {
            return self.presence.go_over(0.0, self.fade_samples);
        };
        if self.is_silent() {
            self.take((index, spec, mode));
            self.level = Ramp::at(1.0);
        } else if self.heard == (index, mode) {
            self.filter.set_spec(audition(spec));
            self.level.go_over(1.0, self.fade_samples);
        } else if self.is_between() && self.level.remaining() == 0 {
            self.take((index, spec, mode));
            self.level.go_over(1.0, self.fade_samples);
        } else {
            self.level.go_over(0.0, self.fade_samples);
        }
        self.presence.go_over(1.0, self.fade_samples);
    }

    fn take(&mut self, (index, spec, mode): Choice) {
        self.heard = (index, mode);
        self.filter.set_spec(audition(spec));
        self.filter.settle();
    }

    /// Arrives at once, and forgets the signal.
    pub(crate) fn settle(&mut self) {
        if let Some(choice) = self.wanted {
            self.take(choice);
        }
        self.level = Ramp::at(1.0);
        self.presence = Ramp::at(if self.wanted.is_some() { 1.0 } else { 0.0 });
    }

    /// Samples until it moves to another band, if it is about to. A piece must end there.
    pub(crate) fn until_change(&self) -> Option<usize> {
        (!self.is_silent() && self.is_between()).then(|| self.level.remaining())
    }

    /// The soloed part of `n` samples of input, or `None` while only the equalizer is heard.
    pub(crate) fn render<const C: usize>(
        &mut self,
        input: &[[f64; CHUNK]; C],
        n: usize,
    ) -> Option<[[f64; CHUNK]; C]> {
        if self.is_silent() {
            return None;
        }
        let mut out = *input;
        let mut io = out.each_mut().map(|c| &mut c[..n]);
        match &mut io[..] {
            [left, right] => match self.heard.1 {
                ChannelMode::Stereo => self.filter.process(&mut [left, right]),
                ChannelMode::Left => {
                    self.filter.process(&mut [left]);
                    right.fill(0.0);
                }
                ChannelMode::Right => {
                    self.filter.process(&mut [right]);
                    left.fill(0.0);
                }
                half => {
                    to_mid_side(left, right);
                    let (kept, other) = if half == ChannelMode::Mid {
                        (&mut *left, &mut *right)
                    } else {
                        (&mut *right, &mut *left)
                    };
                    self.filter.process(&mut [kept]);
                    other.fill(0.0);
                    to_left_right(left, right);
                }
            },
            // on a mono signal every band works on all of it
            all => self.filter.process(all),
        }
        if self.level.remaining() > 0 || self.is_between() {
            for i in 0..n {
                let k = fade_curve(self.level.next());
                out.iter_mut().for_each(|c| c[i] *= k);
            }
            if self.is_between() && self.level.remaining() == 0 {
                self.go(self.wanted);
            }
        }
        Some(out)
    }

    /// How much of the solo is heard in the next sample, before the fade curve.
    pub(crate) fn next_presence(&mut self) -> f64 {
        self.presence.next()
    }
}
