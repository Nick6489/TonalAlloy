// SPDX-License-Identifier: AGPL-3.0-only
// What a soloed band lets through follows Controller::updateSoloFilter of ZL Equalizer 2 at
// abc6de9d (Copyright (C) 2026 zsliu98, AGPL-3.0). The transitions are our own.
//! Solo: hearing only the part of the input that one band works on, what its detector hears, or
//! only what a band or the whole equalizer changes.

use crate::band::{Band, BandState, fade_curve};
use crate::equalizer::{ChannelMode, to_left_right, to_mid_side};
use crate::filter::CHUNK;
use crate::smooth::{Ramp, Smoothing};
use std::f64::consts::FRAC_1_SQRT_2;
use tonal_alloy_design::{FilterSpec, FilterType, Realization, Slope};

/// What can be heard instead of the equalizer. Bands are counted from 0.
///
/// The deltas are differences between two signals at the same place, before the output gain. What
/// a band does is the sum of its static and its dynamic part, and so is what all bands do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Audition {
    /// The part of the input that a band works on, before any band changes it.
    Range(usize),
    /// What the detector of a band hears.
    Detector(usize),
    /// What a band adds to or takes from the signal that reaches it.
    Band(usize),
    /// What its dynamics do: the band minus the same band held at its own gain.
    BandDynamics(usize),
    /// What the band would do without dynamics.
    BandStatic(usize),
    /// What all bands together do.
    All,
    /// What the dynamics of all bands do: the equalizer minus the same one with every band held.
    AllDynamics,
    /// What the equalizer would do without dynamics.
    AllStatic,
}

impl Audition {
    /// The band it is about, if it is about one.
    pub fn band(self) -> Option<usize> {
        match self {
            Self::Range(b)
            | Self::Detector(b)
            | Self::Band(b)
            | Self::BandDynamics(b)
            | Self::BandStatic(b) => Some(b),
            Self::All | Self::AllDynamics | Self::AllStatic => None,
        }
    }

    /// Whether it needs a band with dynamics.
    pub fn needs_dynamics(self) -> bool {
        matches!(self, Self::Detector(_) | Self::BandDynamics(_))
    }

    /// A number other than 0 for it, to pass it between threads and programs.
    pub fn code(self) -> u16 {
        let kind = match self {
            Self::Range(_) => 1,
            Self::Detector(_) => 2,
            Self::Band(_) => 3,
            Self::BandDynamics(_) => 4,
            Self::BandStatic(_) => 5,
            Self::All => 6,
            Self::AllDynamics => 7,
            Self::AllStatic => 8,
        };
        kind << 8 | self.band().unwrap_or(0) as u16
    }

    /// What a [`code`](Self::code) stands for.
    pub fn from_code(code: u16) -> Option<Self> {
        let band = usize::from(code & 0xFF);
        if band >= crate::BAND_COUNT {
            return None;
        }
        Some(match code >> 8 {
            1 => Self::Range(band),
            2 => Self::Detector(band),
            3 => Self::Band(band),
            4 => Self::BandDynamics(band),
            5 => Self::BandStatic(band),
            6 => Self::All,
            7 => Self::AllDynamics,
            8 => Self::AllStatic,
            _ => return None,
        })
    }

    /// Whether bands that are held at their own gain have to run along.
    pub(crate) fn needs_held(self) -> bool {
        !matches!(
            self,
            Self::Range(_) | Self::Detector(_) | Self::Band(_) | Self::All
        )
    }
}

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
        strength: 1.0,
        ..spec
    }
}

/// What to hear, with the filter of the band and the channels it is about.
pub(crate) type Choice = (Audition, FilterSpec, ChannelMode);

/// Fades between the equalizer and the soloed part of its input. To another band or other
/// channels it goes through silence, since no state carries over.
pub(crate) struct Solo<R> {
    wanted: Option<Choice>,
    /// What is heard, or was last.
    heard: (Audition, ChannelMode),
    /// Whether `heard` has just begun.
    is_fresh: bool,
    /// For [`Audition::Range`].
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
            heard: (Audition::All, ChannelMode::Stereo),
            is_fresh: false,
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

    /// What is audible at the moment, also while it fades.
    pub(crate) fn heard(&self) -> Option<Audition> {
        (!self.is_silent()).then_some(self.heard.0)
    }

    /// Whether something else is heard since the last call, for whoever provides it.
    pub(crate) fn take_fresh(&mut self) -> bool {
        std::mem::take(&mut self.is_fresh)
    }

    /// Hears something, or only the equalizer. Repeating the same changes nothing.
    pub(crate) fn go(&mut self, to: Option<Choice>) {
        self.wanted = to;
        let Some((what, spec, mode)) = to else {
            return self.presence.go_over(0.0, self.fade_samples);
        };
        if self.is_silent() {
            self.take((what, spec, mode));
            self.level = Ramp::at(1.0);
        } else if self.heard == (what, mode) {
            self.filter.set_spec(audition(spec));
            self.level.go_over(1.0, self.fade_samples);
        } else if self.is_between() && self.level.remaining() == 0 {
            self.take((what, spec, mode));
            self.level.go_over(1.0, self.fade_samples);
        } else {
            self.level.go_over(0.0, self.fade_samples);
        }
        self.presence.go_over(1.0, self.fade_samples);
    }

    fn take(&mut self, (what, spec, mode): Choice) {
        self.heard = (what, mode);
        self.is_fresh = true;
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

    /// What is soloed of `n` samples, or `None` while only the equalizer is heard. `tap` is what
    /// the equalizer has provided; the range of a band is filtered from `input` here.
    pub(crate) fn render<const C: usize>(
        &mut self,
        input: &[[f64; CHUNK]; C],
        tap: &[[f64; CHUNK]; 2],
        n: usize,
    ) -> Option<[[f64; CHUNK]; C]> {
        if self.is_silent() {
            return None;
        }
        let mut out = *input;
        let is_range = matches!(self.heard.0, Audition::Range(_));
        if !is_range {
            out.copy_from_slice(&tap[..C]);
        }
        let mut io = out.each_mut().map(|c| &mut c[..n]);
        match &mut io[..] {
            _ if !is_range => {}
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
