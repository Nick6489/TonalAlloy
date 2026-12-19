// SPDX-License-Identifier: AGPL-3.0-only
// The order of the channel groups follows Controller::processDynamic of ZL Equalizer 2 at
// abc6de9d (Copyright (C) 2026 zsliu98, AGPL-3.0).
//! All bands together: routing, overall gain, polarity and bypass.

use crate::band::{Band, BandState, fade_curve};
use crate::delay::Delay;
use crate::dynamics::{Detector, Dynamics, DynamicsState};
use crate::filter::CHUNK;
use crate::linear::{LinearPhase, Part, Role, Setting};
use crate::loudness::{Estimate, Heard, Meter};
use crate::smooth::{Glide, Ramp, Smoothing};
use crate::solo::{self, Audition, Solo};
use crate::spots;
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

    /// What is left of a stereo signal when only this is let through: how much of the left and
    /// right input is in the left output, and the same for the right output.
    const fn matrix(self) -> [f64; 4] {
        match self {
            Self::Stereo => [1.0, 0.0, 0.0, 1.0],
            Self::Left => [1.0, 0.0, 0.0, 0.0],
            Self::Right => [0.0, 0.0, 0.0, 1.0],
            Self::Mid => [0.5, 0.5, 0.5, 0.5],
            Self::Side => [0.5, -0.5, -0.5, 0.5],
        }
    }
}

/// Where in the signal path a band works.
#[derive(Clone, Copy, PartialEq)]
struct Place {
    mode: ChannelMode,
    form: Form,
}

#[derive(Clone, Copy, PartialEq)]
enum Form {
    /// After the other bands.
    Series,
    /// Beside them.
    Parallel,
    /// In the common filter for linear phase, after all others. The band itself is off.
    Linear,
}

struct Slot<R> {
    band: Band<R>,
    /// The same band, held at its own gain. Runs only for a solo that needs it.
    held: Band<R>,
    is_held: bool,
    detector: Detector<R>,
    /// Where the gain is between the band's own and its target, for the samples at hand. `None`
    /// while the band is static.
    positions: Option<[f64; CHUNK]>,
    /// What spectral dynamics hear of the samples at hand, and how many channels that has.
    sound: Option<([[f64; CHUNK]; 2], usize)>,
    /// The last of them.
    position: f64,
    dynamics: Dynamics,
    /// The filter asked for, before gain scaling.
    spec: FilterSpec,
    state: BandState,
    place: Place,
    /// Differs from `place` while the band fades out to move.
    wanted: Place,
}

/// The equalizer. Bands run one after the other: first all stereo ones, then left, right, mid
/// and side. The groups matter because left or right bands and mid or side bands do not give
/// the same result in another order. Within a group, and on a mono signal, they run by number.
///
/// In linear phase, all bands without dynamics follow after those with dynamics, as one filter.
/// If that is asked for, those with dynamics are part of it, too. There is no parallel form then.
///
/// In parallel form, gentle bells and shelves come before all that. Each of them works on the
/// input, and what they add is summed.
///
/// Memory is allocated when it is created and never again.
pub struct Equalizer<R> {
    slots: Vec<Slot<R>>,
    /// Holds back what the bands work on, but not what the detectors hear.
    lookahead: Delay,
    linear: Option<Box<LinearPhase>>,
    /// Whether more than spectral dynamics use it.
    is_phase_linear: bool,
    /// Whether dynamic bands are in linear phase, too.
    moves_linear: bool,
    /// What comes instead of `linear` as soon as the output is silent.
    next_linear: Option<Option<Box<LinearPhase>>>,
    /// What it replaced, until somebody takes it away.
    old_linear: Option<Box<LinearPhase>>,
    /// 0 while that happens, else 1.
    level: Ramp,
    /// How long the output stays silent, until there is sound again.
    silence: usize,
    /// What to hear instead.
    soloed: Option<Audition>,
    solo: Solo<R>,
    gain_scale: f64,
    is_parallel: bool,
    output_db: Glide,
    /// The output gain that was asked for, without the compensation.
    output_gain: f64,
    estimate: Estimate,
    is_compensated: bool,
    compensation: f64,
    /// Whether the compensation has to be calculated again, and for how many channels it was.
    is_louder: bool,
    channels: usize,
    meter: Meter<R>,
    is_measuring: bool,
    /// From 1 to -1 when the polarity is inverted.
    polarity: Ramp,
    output_channels: ChannelMode,
    /// Its matrix, or the way there.
    matrix: [Ramp; 4],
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
        let place = Place {
            mode: ChannelMode::Stereo,
            form: Form::Series,
        };
        Self {
            slots: (0..BAND_COUNT)
                .map(|_| Slot {
                    band: Band::new(spec, sample_rate, smoothing),
                    held: Band::new(spec, sample_rate, smoothing),
                    is_held: false,
                    positions: None,
                    sound: None,
                    position: 0.0,
                    detector: Detector::new(sample_rate, smoothing),
                    dynamics: Dynamics::default(),
                    spec,
                    state: BandState::Off,
                    place,
                    wanted: place,
                })
                .collect(),
            lookahead: Delay::new(0, 0, 1.0),
            linear: None,
            is_phase_linear: true,
            moves_linear: false,
            next_linear: None,
            old_linear: None,
            level: Ramp::at(1.0),
            silence: 0,
            soloed: None,
            solo: Solo::new(sample_rate, smoothing),
            gain_scale: 1.0,
            is_parallel: false,
            output_db: Glide::at(0.0, smoothing.path),
            output_gain: 0.0,
            estimate: Estimate::new(sample_rate),
            is_compensated: false,
            compensation: 0.0,
            is_louder: false,
            channels: crate::MAX_CHANNELS,
            meter: Meter::new(sample_rate),
            is_measuring: false,
            polarity: Ramp::at(1.0),
            output_channels: ChannelMode::Stereo,
            matrix: ChannelMode::Stereo.matrix().map(Ramp::at),
            presence: Ramp::at(1.0),
            sample_rate,
            smoothing,
        }
    }

    /// Lets the detectors hear everything this many samples before the bands work on it. The output
    /// comes later by as much, also when the equalizer is bypassed. It can be changed later, up to
    /// `most`. This allocates memory.
    #[must_use]
    pub fn with_lookahead(mut self, samples: usize, most: usize) -> Self {
        let fade = self.smoothing.fade * self.sample_rate;
        self.lookahead = Delay::new(samples, most, fade);
        self
    }

    /// Changes the lookahead, with a crossfade.
    pub fn set_lookahead(&mut self, samples: usize) {
        self.lookahead.go(samples);
    }

    /// How many samples the output comes after the input, once every change has arrived.
    pub fn latency(&self) -> usize {
        let linear = self.next_linear.as_ref().unwrap_or(&self.linear);
        self.lookahead.samples() + linear.as_ref().map_or(0, |l| l.latency())
    }

    /// Starts with the bands without dynamics in linear phase, or with minimum phase.
    #[must_use]
    pub fn with_linear_phase(mut self, linear: Option<Box<LinearPhase>>) -> Self {
        self.linear = linear;
        (0..BAND_COUNT).for_each(|index| self.move_band(index));
        self
    }

    /// Changes to linear phase, to another length, or to minimum phase. The output fades out, is
    /// silent until the new latency has passed, and fades in. What is no longer needed has to be
    /// [taken away](Self::take_old_linear_phase), since freeing it is nothing for an audio thread.
    ///
    /// # Panics
    /// If the last change is [not over](Self::can_change_phase).
    pub fn set_linear_phase(&mut self, linear: Option<Box<LinearPhase>>) {
        assert!(self.can_change_phase(), "the last change is not over");
        self.next_linear = Some(linear);
        self.level
            .go_over(0.0, self.smoothing.fade * self.sample_rate);
    }

    /// Whether the bands are in linear phase as soon as there is what that needs, which they are at
    /// first. If not, only spectral dynamics use it.
    pub fn set_phase_linear(&mut self, is_linear: bool) {
        if std::mem::replace(&mut self.is_phase_linear, is_linear) != is_linear {
            (0..BAND_COUNT).for_each(|index| self.move_band(index));
        }
    }

    /// While there is linear phase, uses it for bands with dynamics, too. Their gain then changes
    /// from segment to segment instead of with every sample, so fast movements become rounder.
    pub fn set_linear_dynamics(&mut self, is_linear: bool) {
        if std::mem::replace(&mut self.moves_linear, is_linear) != is_linear {
            (0..BAND_COUNT).for_each(|index| self.move_band(index));
        }
    }

    /// Whether [`set_linear_phase`](Self::set_linear_phase) can be called.
    pub fn can_change_phase(&self) -> bool {
        self.next_linear.is_none() && self.old_linear.is_none()
    }

    /// What a change has replaced.
    pub fn take_old_linear_phase(&mut self) -> Option<Box<LinearPhase>> {
        self.old_linear.take()
    }

    /// Changes the phase now, while nothing is heard.
    fn change_phase(&mut self) {
        let Some(next) = self.next_linear.take() else {
            return;
        };
        self.old_linear = std::mem::replace(&mut self.linear, next);
        self.is_louder = true;
        for index in 0..BAND_COUNT {
            self.find_form(index);
            let slot = &mut self.slots[index];
            slot.settle(self.gain_scale);
            slot.each(Band::settle);
        }
        self.silence = self.linear.as_ref().map_or(0, |l| l.latency());
    }

    /// Sets everything about one band. A band that changes channels, or goes from parallel form
    /// to series, fades out, moves, and fades in again.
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
        slot.wanted.mode = mode;
        self.move_band(index);
        self.follow_solo(index);
    }

    /// Lets gentle bells and shelves work beside each other, or all bands one after the other.
    pub fn set_parallel(&mut self, is_parallel: bool) {
        if std::mem::replace(&mut self.is_parallel, is_parallel) != is_parallel {
            (0..BAND_COUNT).for_each(|index| self.move_band(index));
        }
    }

    fn find_form(&mut self, index: usize) {
        let slot = &mut self.slots[index];
        let is_there = self.linear.is_some();
        slot.wanted.form = if is_there && slot.is_spectral() {
            Form::Linear
        } else if is_there && self.is_phase_linear {
            if slot.is_dynamic() && !self.moves_linear {
                Form::Series
            } else {
                Form::Linear
            }
        } else if self.is_parallel && slot.spec.has_parallel_form() {
            Form::Parallel
        } else {
            Form::Series
        };
    }

    /// Brings a band to where it belongs, with everything asked for.
    fn move_band(&mut self, index: usize) {
        self.is_louder = true;
        self.find_form(index);
        let slot = &mut self.slots[index];
        if slot.wanted != slot.place && !slot.band.is_idle() {
            slot.each(|b| b.set_state(BandState::Off));
        } else {
            slot.settle(self.gain_scale);
        }
    }

    /// Sets everything about the dynamics of one band. They need a type that has a gain.
    ///
    /// # Panics
    /// If there is no such band.
    pub fn set_dynamics(&mut self, index: usize, dynamics: Dynamics) {
        let slot = &mut self.slots[index];
        slot.dynamics = dynamics;
        slot.settle_dynamics(self.gain_scale);
        if self.linear.is_some() {
            // only bands without dynamics are in linear phase
            self.move_band(index);
        }
        self.follow_solo(index);
    }

    /// Hears something else instead of the equalizer, without the output gain. A band that is off
    /// cannot be heard; a bypassed one can. `None` ends it.
    pub fn set_solo(&mut self, what: Option<Audition>) {
        self.soloed = what.filter(|w| w.band().is_none_or(|b| b < BAND_COUNT));
        self.solo.go(self.choice());
    }

    /// Looks after the solo when a band has changed.
    fn follow_solo(&mut self, index: usize) {
        if self.soloed.is_some_and(|w| w.band() == Some(index)) {
            self.solo.go(self.choice());
        }
    }

    fn choice(&self) -> Option<solo::Choice> {
        let what = self.soloed?;
        let Some(index) = what.band() else {
            return Some((what, FilterSpec::default(), ChannelMode::Stereo));
        };
        let slot = &self.slots[index];
        let is_there =
            slot.state != BandState::Off && (!what.needs_dynamics() || slot.is_dynamic());
        let mode = if matches!(what, Audition::Detector(_)) {
            slot.dynamics.channels
        } else {
            slot.wanted.mode
        };
        is_there.then_some((what, slot.spec, mode))
    }

    /// How far the dynamics of a band have moved its gain at the end of the last block, in dB.
    ///
    /// # Panics
    /// If there is no such band.
    pub fn movement(&self, index: usize) -> f64 {
        let slot = &self.slots[index];
        if slot.is_spectral() {
            let linear = self.linear.as_ref().filter(|_| !slot.is_unused());
            return linear.map_or(0.0, |l| l.spots.movement(index));
        }
        if slot.is_unused() || slot.positions.is_none() {
            return 0.0;
        }
        let range = GAIN_RANGE_DB;
        let target = (slot.dynamics.target_db * self.gain_scale).clamp(range.0, range.1);
        slot.position * (target - slot.scaled(self.gain_scale).gain_db)
    }

    /// Multiplies the gain in dB of every band. 1 changes nothing, 0 flattens, -1 inverts.
    pub fn set_gain_scale(&mut self, scale: f64) {
        if scale.is_finite() && scale != self.gain_scale {
            self.gain_scale = scale;
            self.is_louder = true;
            for slot in &mut self.slots {
                if slot.place != slot.wanted {
                    // it gets its new filter where that belongs, with this scale
                    continue;
                }
                let spec = slot.scaled(scale);
                slot.each(|b| b.set_spec(spec));
                slot.settle_dynamics(scale);
            }
        }
    }

    /// Sets the gain after all bands.
    pub fn set_output_gain(&mut self, db: f64) {
        if db.is_finite() {
            self.output_gain = db;
            self.aim_output();
        }
    }

    fn aim_output(&mut self) {
        let samples = self.smoothing.gain * self.sample_rate;
        self.output_db
            .go(self.output_gain + self.compensation, samples);
    }

    /// Makes the output about as loud as the input, with one more gain. It comes from the curves of
    /// the bands, for sound with the same power in every octave, and only changes with them. Of
    /// dynamic bands it knows the gain that they have while the sound is quiet.
    pub fn set_compensated(&mut self, is_compensated: bool) {
        if std::mem::replace(&mut self.is_compensated, is_compensated) != is_compensated {
            self.is_louder = true;
        }
    }

    /// The gain that [`set_compensated`](Self::set_compensated) adds, in dB.
    pub fn compensation(&self) -> f64 {
        self.compensation
    }

    /// Calculates the compensation if something has changed.
    fn compensate(&mut self) {
        if !std::mem::take(&mut self.is_louder) {
            return;
        }
        self.compensation = if self.is_compensated {
            let bands = std::array::from_fn(|i| {
                let slot = &self.slots[i];
                (slot.state == BandState::On).then(|| Heard {
                    spec: slot.scaled(self.gain_scale),
                    mode: slot.wanted.mode,
                    is_parallel: slot.wanted.form == Form::Parallel,
                })
            });
            -self.estimate.of(&bands, self.channels == 1)
        } else {
            0.0
        };
        self.aim_output();
    }

    /// Measures from here on how much louder the bands make the sound, or stops and forgets it.
    pub fn set_measuring(&mut self, is_measuring: bool) {
        self.is_measuring = is_measuring;
        self.meter.reset();
    }

    /// How much louder the sound is after the bands, in dB, without the output gain and the
    /// compensation, and how many seconds of sound say so. Silence does not count.
    pub fn measured(&self) -> (f64, f64) {
        self.meter.result()
    }

    /// Inverts the output, or not.
    pub fn set_inverted(&mut self, inverted: bool) {
        let to = if inverted { -1.0 } else { 1.0 };
        self.polarity
            .go_over(to, self.smoothing.fade * self.sample_rate);
    }

    /// Lets only a part of a stereo output through, also of a solo: one channel, what both share on
    /// both, or their difference. A mono signal stays as it is.
    pub fn set_output_channels(&mut self, channels: ChannelMode) {
        self.output_channels = channels;
        let fade = self.smoothing.fade * self.sample_rate;
        for (ramp, to) in self.matrix.iter_mut().zip(channels.matrix()) {
            ramp.go_over(to, fade);
        }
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
        self.change_phase();
        self.level = Ramp::at(1.0);
        self.silence = 0;
        if let Some(linear) = &mut self.linear {
            linear.settle();
        }
        for slot in &mut self.slots {
            slot.settle(self.gain_scale);
            slot.each(Band::settle);
            slot.detector.settle();
        }
        self.lookahead.settle();
        self.solo.settle();
        self.compensate();
        self.output_db = Glide::at(self.output_db.target(), self.smoothing.path);
        self.polarity = Ramp::at(self.polarity.target());
        self.matrix = self.output_channels.matrix().map(Ramp::at);
        self.presence = Ramp::at(self.presence.target());
    }

    /// Processes one or two channels of equal length in place. Nothing is clipped.
    ///
    /// # Panics
    /// If there are more than two channels or their lengths differ.
    pub fn process(&mut self, channels: &mut [&mut [f64]]) {
        self.process_with_side(channels, &[]);
    }

    /// The same with an external side signal for the detectors that want one: none, one or two
    /// channels. Without one they hear silence.
    ///
    /// # Panics
    /// If there are more than two channels or the lengths of any differ.
    pub fn process_with_side(&mut self, channels: &mut [&mut [f64]], side: &[&[f64]]) {
        assert!(side.len() <= crate::MAX_CHANNELS, "too many side channels");
        match channels {
            [] => {}
            [a] => self.run([a], side),
            [a, b] => self.run([a, b], side),
            _ => panic!("at most {} channels", crate::MAX_CHANNELS),
        }
    }

    fn run<const C: usize>(&mut self, mut io: [&mut [f64]; C], side: &[&[f64]]) {
        let len = io[0].len();
        let is_even = io.iter().all(|c| c.len() == len) && side.iter().all(|c| c.len() == len);
        assert!(is_even, "channel lengths differ");
        if std::mem::replace(&mut self.channels, C) != C {
            self.is_louder = true;
        }
        self.compensate();
        let mut start = 0;
        while start < len {
            // a piece ends where a band moves, so that it does so on time
            let n = self
                .slots
                .iter()
                .filter(|s| s.place != s.wanted)
                .map(|s| s.band.fade_remaining())
                .chain(self.solo.until_change())
                .chain(self.next_linear.as_ref().map(|_| self.level.remaining()))
                .chain((self.silence > 0).then_some(self.silence))
                .fold(CHUNK.min(len - start), usize::min)
                .max(1);
            let mut piece = io.each_mut().map(|c| &mut c[start..start + n]);
            let is_heard = self
                .slots
                .iter()
                .any(|s| !s.detector.is_idle() || s.hears_spectrum());
            let mut external = None;
            if is_heard {
                // without an external signal it is silent. Falling back to the input would let
                // every band react to the music, and nobody would know why
                let mut sound = [[0.0; CHUNK]; 2];
                for (sound, side) in sound.iter_mut().zip(side) {
                    sound[..n].copy_from_slice(&side[start..start + n]);
                }
                external = Some(Side::new(sound, side.len().max(1), n));
            }
            let inner = is_heard.then(|| {
                let mut sound = [[0.0; CHUNK]; 2];
                for (sound, io) in sound.iter_mut().zip(&piece) {
                    sound[..n].copy_from_slice(io);
                }
                Side::new(sound, C, n)
            });
            self.lookahead.run(&mut piece);
            let mut dry = [[0.0; CHUNK]; C];
            for (dry, wet) in dry.iter_mut().zip(&piece) {
                dry[..n].copy_from_slice(wet);
            }
            let heard = self.solo.heard();
            if self.solo.take_fresh() {
                let needs_held = heard.is_some_and(Audition::needs_held);
                self.slots.iter_mut().for_each(|slot| slot.hold(needs_held));
            }
            let mut tap = [[0.0; CHUNK]; 2];
            for (index, slot) in self.slots.iter_mut().enumerate() {
                let sound = slot.listen(external.as_ref(), inner.as_ref(), n);
                if heard == Some(Audition::Detector(index))
                    && let Some((sound, channels)) = sound
                {
                    spread(&sound, channels, slot.dynamics.channels, C, &mut tap);
                }
            }
            let band = heard.filter(|h| h.band().is_some());
            run_chain(&mut self.slots, &mut piece, Which::Live, band, &mut tap);
            // in linear phase this is not yet the end
            if let Some(what) = heard.filter(|h| h.band().is_none() && self.linear.is_none()) {
                let mut held = dry;
                if what.needs_held() {
                    let mut held = held.each_mut().map(|c| &mut c[..n]);
                    run_chain(&mut self.slots, &mut held, Which::Held, None, &mut tap);
                }
                for c in 0..C {
                    for i in 0..n {
                        tap[c][i] = match what {
                            Audition::AllDynamics => piece[c][i] - held[c][i],
                            Audition::AllStatic => held[c][i] - dry[c][i],
                            _ => piece[c][i] - dry[c][i],
                        };
                    }
                }
            }
            let solo = match self.linear.take() {
                None => self.solo.render(&dry, &tap, n),
                Some(mut linear) => {
                    let solo = self.run_linear(&mut linear, &mut dry, &mut piece, &mut tap);
                    self.linear = Some(linear);
                    solo
                }
            };
            if self.is_measuring {
                self.meter.hear(&dry, &piece);
            }
            self.finish(&dry, solo.as_ref(), &mut piece);
            self.fade_phase(&mut piece);
            for slot in &mut self.slots {
                if slot.place != slot.wanted && slot.band.is_idle() {
                    slot.settle(self.gain_scale);
                }
            }
            start += n;
        }
    }

    /// Runs the bands in linear phase after the others. `dry` becomes as late as the output, and so
    /// does what is soloed, which is returned.
    fn run_linear<const C: usize>(
        &mut self,
        linear: &mut LinearPhase,
        dry: &mut [[f64; CHUNK]; C],
        io: &mut [&mut [f64]; C],
        tap: &mut [[f64; CHUNK]; 2],
    ) -> Option<[[f64; CHUNK]; C]> {
        let n = io[0].len();
        for (index, slot) in self.slots.iter().enumerate() {
            let is_here = slot.place.form == Form::Linear && slot.state == BandState::On;
            let range = GAIN_RANGE_DB;
            let target = (slot.dynamics.target_db * self.gain_scale).clamp(range.0, range.1);
            let setting = is_here.then(|| Setting {
                spec: slot.scaled(self.gain_scale),
                mode: slot.place.mode,
                target_db: (slot.is_dynamic() && !slot.is_spectral()).then_some(target),
                is_spectral: slot.is_spectral(),
            });
            linear.ask(index, setting);
            let d = &slot.dynamics;
            let spectral = d.spectral.filter(|_| is_here && slot.is_spectral());
            let spectral = spectral.map(|s| spots::Setting {
                spec: slot.scaled(self.gain_scale),
                target_db: target,
                threshold_db: s.threshold_db,
                width_octaves: s.width_octaves,
                attack_ms: d.attack_ms,
                release_ms: d.release_ms,
                link: d.link,
                is_on: d.state == DynamicsState::On,
            });
            linear.spots.ask(index, spectral);
        }
        let heard = self.solo.heard();
        let role = heard.and_then(|heard| match heard {
            Audition::AllDynamics | Audition::AllStatic => Some(Role::Held),
            _ => {
                let band = heard.band()?;
                let part = match heard {
                    Audition::Band(_) => Part::Whole,
                    Audition::BandDynamics(_) => Part::Moving,
                    Audition::BandStatic(_) => Part::Fixed,
                    _ => return None,
                };
                let is_linear = self.slots[band].place.form == Form::Linear;
                is_linear.then_some(Role::Delta(band, part))
            }
        });
        linear.prepare_aside(role);
        let mut aside = *dry;
        match role {
            Some(Role::Delta(..)) => {
                for (aside, io) in aside.iter_mut().zip(&*io) {
                    aside[..n].copy_from_slice(io);
                }
            }
            Some(_) => {
                let mut held = aside.each_mut().map(|c| &mut c[..n]);
                let mut unused = [[0.0; CHUNK]; 2];
                run_chain(&mut self.slots, &mut held, Which::Held, None, &mut unused);
            }
            None => {}
        }
        let positions = |band: usize| self.slots[band].positions.as_ref().map(|p| &p[..n]);
        linear.spots.run(n, C, |band| {
            let sound = self.slots[band].sound.as_ref();
            sound.map(|(sound, channels)| (sound, *channels))
        });
        linear.run_main(io, positions);
        if role.is_some() {
            linear.run_aside(&mut aside.each_mut().map(|c| &mut c[..n]), positions);
        }
        let early = *dry;
        linear.dry.run(&mut dry.each_mut().map(|c| &mut c[..n]));
        let is_late = role.is_some() || heard == Some(Audition::All);
        if is_late {
            for c in 0..C {
                for i in 0..n {
                    tap[c][i] = match heard {
                        Some(Audition::All) => io[c][i] - dry[c][i],
                        Some(Audition::AllDynamics) => io[c][i] - aside[c][i],
                        Some(Audition::AllStatic) => aside[c][i] - dry[c][i],
                        _ => aside[c][i],
                    };
                }
            }
        }
        let solo = self.solo.render(&early, tap, n);
        // this delay always runs, so that nothing old is left in it
        let mut delayed = solo.filter(|_| !is_late).unwrap_or([[0.0; CHUNK]; C]);
        linear
            .solo
            .run(&mut delayed.each_mut().map(|c| &mut c[..n]));
        solo.map(|late| {
            if is_late {
                for (to, from) in delayed.iter_mut().zip(&late) {
                    to.iter_mut().zip(from).for_each(|(t, f)| *t += f);
                }
            }
            delayed
        })
    }

    /// Fades the output out and in around a change of the phase, and makes that change.
    fn fade_phase(&mut self, io: &mut [&mut [f64]]) {
        if self.level.remaining() == 0 && self.level.target() == 1.0 {
            return;
        }
        let n = io[0].len();
        for i in 0..n {
            let k = fade_curve(self.level.next());
            io.iter_mut().for_each(|c| c[i] *= k);
        }
        self.silence = self.silence.saturating_sub(n);
        if self.level.remaining() == 0 && self.level.target() == 0.0 {
            self.change_phase();
            if self.silence == 0 {
                let fade = self.smoothing.fade * self.sample_rate;
                self.level.go_over(1.0, fade);
            }
        }
    }

    /// Output gain and polarity, then solo, then the channels that are let through, then bypass.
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
        let is_part = C == 2
            && (self.output_channels != ChannelMode::Stereo
                || self.matrix.iter().any(|m| m.remaining() > 0));
        if !moving && !is_part && solo.is_none() {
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
            let mut out: [f64; C] = std::array::from_fn(|c| {
                let x = io[c][i] * gain;
                solo.map_or(x, |solo| mix(x, solo[c][i], alone))
            });
            if is_part && let [left, right] = &mut out[..] {
                let [a, b, c, d] = self.matrix.each_mut().map(Ramp::next);
                (*left, *right) = (a * *left + b * *right, c * *left + d * *right);
            }
            for (c, io) in io.iter_mut().enumerate() {
                io[i] = mix(dry[c][i], out[c], k);
            }
        }
    }
}

/// The bands that are heard, or those that are held at their own gain.
#[derive(Clone, Copy, PartialEq)]
enum Which {
    Live,
    Held,
}

/// Runs all bands over one or two channels. For a solo of what one band does, that goes to `tap`.
fn run_chain<R: Realization>(
    slots: &mut [Slot<R>],
    io: &mut [&mut [f64]],
    which: Which,
    solo: Option<Audition>,
    tap: &mut [[f64; CHUNK]; 2],
) {
    if slots
        .iter()
        .any(|s| s.place.form == Form::Parallel && !s.band.is_idle())
    {
        let mut input = [[0.0; CHUNK]; 2];
        for (input, io) in input.iter_mut().zip(&*io) {
            input[..io.len()].copy_from_slice(io);
        }
        run_groups(slots, io, Some(&mut input), which, solo, tap);
    }
    run_groups(slots, io, None, which, solo, tap);
}

/// Runs the bands that work on `input` and adds what they give, or without it those that work one
/// after the other.
fn run_groups<R: Realization>(
    slots: &mut [Slot<R>],
    io: &mut [&mut [f64]],
    mut input: Option<&mut [[f64; CHUNK]; 2]>,
    which: Which,
    solo: Option<Audition>,
    tap: &mut [[f64; CHUNK]; 2],
) {
    let (outputs, n) = (io.len(), io[0].len());
    for mode in ChannelMode::ALL {
        // on a mono signal every band works on all of it, so there are no groups. The order of
        // the bands matters as soon as gains move
        if outputs == 1 && mode != ChannelMode::Stereo {
            break;
        }
        let mut is_mid_side = false;
        for (index, slot) in slots.iter_mut().enumerate() {
            let is_here = outputs == 1 || slot.place.mode == mode;
            let is_parallel = slot.place.form == Form::Parallel;
            if !is_here || is_parallel != input.is_some() || slot.band.is_idle() {
                continue;
            }
            if matches!(mode, ChannelMode::Mid | ChannelMode::Side)
                && !is_mid_side
                && let [left, right] = io
            {
                is_mid_side = true;
                to_mid_side(left, right);
                if let Some([left, right]) = input.as_deref_mut() {
                    to_mid_side(&mut left[..n], &mut right[..n]);
                }
            }
            let channels = match mode {
                ChannelMode::Stereo => 0..outputs,
                ChannelMode::Left | ChannelMode::Mid => 0..1,
                ChannelMode::Right | ChannelMode::Side => 1..2,
            };
            let solo = solo.filter(|s| s.band() == Some(index));
            let io = &mut io[channels.clone()];
            match input.as_deref() {
                Some(input) => slot.run_beside(&input[channels], io, which, solo, outputs, tap),
                None => slot.run(io, which, solo, outputs, tap),
            }
        }
        if is_mid_side && let [left, right] = io {
            to_left_right(left, right);
            if let Some([left, right]) = input.as_deref_mut() {
                to_left_right(&mut left[..n], &mut right[..n]);
            }
        }
    }
}

/// Puts what was taken from some channels back where they are heard: `channels` of `sound`, which
/// are the part `mode` of a signal, onto an output with `outputs` channels.
fn spread(
    sound: &[[f64; CHUNK]; 2],
    channels: usize,
    mode: ChannelMode,
    outputs: usize,
    to: &mut [[f64; CHUNK]; 2],
) {
    *to = [[0.0; CHUNK]; 2];
    let one = &sound[0];
    match (outputs, channels, mode) {
        (1, 1, _) => to[0] = *one,
        (1, ..) => {
            for i in 0..CHUNK {
                to[0][i] = 0.5 * (sound[0][i] + sound[1][i]);
            }
        }
        (_, 2, _) => *to = *sound,
        (_, _, ChannelMode::Left) => to[0] = *one,
        (_, _, ChannelMode::Right) => to[1] = *one,
        (_, _, ChannelMode::Side) => *to = [*one, one.map(|x| -x)],
        // the middle, or a mono signal that every mode hears alike
        _ => *to = [*one, *one],
    }
}

/// What detectors can listen to: a signal as it is, and as middle and side.
struct Side {
    sound: [[f64; CHUNK]; 2],
    mid_side: [[f64; CHUNK]; 2],
    channels: usize,
}

impl Side {
    fn new(sound: [[f64; CHUNK]; 2], channels: usize, n: usize) -> Self {
        let mut mid_side = sound;
        if channels == 2 {
            let [left, right] = &mut mid_side;
            to_mid_side(&mut left[..n], &mut right[..n]);
        }
        Self {
            sound,
            mid_side,
            channels,
        }
    }

    /// The part of it for a mode, how many channels that has, and how much its power counts.
    /// Everything that is mono is the same for every mode, and counts like the same sound in
    /// both channels of a stereo track.
    fn part(&self, mode: ChannelMode) -> ([[f64; CHUNK]; 2], usize, f64) {
        let one = |x: &[f64; CHUNK]| ([*x, [0.0; CHUNK]], 1, 1.0);
        match mode {
            _ if self.channels == 1 => (self.sound, 1, 2.0),
            ChannelMode::Stereo => (self.sound, 2, 1.0),
            ChannelMode::Left => one(&self.sound[0]),
            ChannelMode::Right => one(&self.sound[1]),
            ChannelMode::Mid => one(&self.mid_side[0]),
            ChannelMode::Side => one(&self.mid_side[1]),
        }
    }
}

impl<R: Realization> Slot<R> {
    /// Changes the band, and the one that is held beside it.
    fn each(&mut self, change: impl Fn(&mut Band<R>)) {
        change(&mut self.band);
        if self.is_held {
            change(&mut self.held);
        }
    }

    /// Lets a copy of the band run along from here, or not.
    fn hold(&mut self, is_held: bool) {
        self.is_held = is_held;
        if is_held {
            self.held.clone_from(&self.band);
        }
    }

    fn is_dynamic(&self) -> bool {
        self.dynamics.state != DynamicsState::Off && self.spec.kind.has_gain()
    }

    fn is_spectral(&self) -> bool {
        self.is_dynamic() && self.dynamics.spectral.is_some()
    }

    /// Whether spectral dynamics need to hear something.
    fn hears_spectrum(&self) -> bool {
        self.is_spectral() && self.place.form == Form::Linear && !self.is_unused()
    }

    /// Whether nothing works for this band.
    fn is_unused(&self) -> bool {
        let is_linear = self.place.form == Form::Linear && self.state != BandState::Off;
        self.band.is_idle() && !is_linear
    }

    /// Lets the detector hear the next samples, which sets the positions. Returns what it hears
    /// after its filter, and how many channels that has.
    fn listen(
        &mut self,
        external: Option<&Side>,
        inner: Option<&Side>,
        n: usize,
    ) -> Option<([[f64; CHUNK]; 2], usize)> {
        (self.positions, self.sound) = (None, None);
        if self.hears_spectrum() {
            let side = external.filter(|_| self.dynamics.is_external).or(inner)?;
            let (sound, channels, _) = side.part(self.dynamics.channels);
            self.sound = Some((sound, channels));
            return self.sound;
        }
        if self.is_unused() || self.detector.is_idle() {
            return None;
        }
        let settings = self.detector.settings();
        let side = external.filter(|_| settings.is_external).or(inner)?;
        let (sound, channels, weight) = side.part(settings.channels);
        let (positions, heard) = self.detector.run(&sound, channels, weight, n);
        self.positions = Some(positions);
        self.position = positions[n - 1];
        Some((heard, channels))
    }

    /// Lets the band work on `input`, and adds what it gives to `io`.
    fn run_beside(
        &mut self,
        input: &[[f64; CHUNK]],
        io: &mut [&mut [f64]],
        which: Which,
        solo: Option<Audition>,
        outputs: usize,
        tap: &mut [[f64; CHUNK]; 2],
    ) {
        let n = io[0].len();
        let mut added = [[0.0; CHUNK]; 2];
        added[..input.len()].copy_from_slice(input);
        let mut parts = added.each_mut().map(|c| &mut c[..n]);
        self.run(&mut parts[..io.len()], which, solo, outputs, tap);
        for (io, added) in io.iter_mut().zip(&added) {
            io.iter_mut().zip(added).for_each(|(x, a)| *x += a);
        }
    }

    /// Runs the band over the channels it works on. `outputs` is how many the equalizer has.
    fn run(
        &mut self,
        io: &mut [&mut [f64]],
        which: Which,
        solo: Option<Audition>,
        outputs: usize,
        tap: &mut [[f64; CHUNK]; 2],
    ) {
        if self.band.is_idle() {
            return;
        }
        let n = io[0].len();
        // where the detector is, the held band goes the same way through the code, so that it
        // differs by nothing but the gain
        let rest = [0.0; CHUNK];
        let live = self.positions.as_ref().map(|p| &p[..n]);
        let held = live.map(|_| &rest[..n]);
        let solo = solo.filter(|s| !matches!(s, Audition::Range(_) | Audition::Detector(_)));
        let (Some(solo), Which::Live) = (solo, which) else {
            return match which {
                Which::Live => self.band.process_at(io, live),
                Which::Held => self.held.process_at(io, held),
            };
        };
        let mut before = [[0.0; CHUNK]; 2];
        for (before, io) in before.iter_mut().zip(&*io) {
            before[..n].copy_from_slice(io);
        }
        self.band.process_at(io, live);
        let mut static_ = before;
        if solo.needs_held() {
            let mut all = static_.each_mut().map(|c| &mut c[..n]);
            self.held.process_at(&mut all[..io.len()], held);
        }
        if self.place.form == Form::Parallel {
            // its output is already what it adds
            before = [[0.0; CHUNK]; 2];
        }
        let mut delta = [[0.0; CHUNK]; 2];
        for (c, io) in io.iter().enumerate() {
            for i in 0..n {
                delta[c][i] = match solo {
                    Audition::BandDynamics(_) => io[i] - static_[c][i],
                    Audition::BandStatic(_) => static_[c][i] - before[c][i],
                    _ => io[i] - before[c][i],
                };
            }
        }
        spread(&delta, io.len(), self.place.mode, outputs, tap);
    }

    fn settle_dynamics(&mut self, scale: f64) {
        let range = GAIN_RANGE_DB;
        let target = (self.dynamics.target_db * scale).clamp(range.0, range.1);
        self.each(|b| b.set_target(target));
        let mut dynamics = self.dynamics;
        if !self.is_dynamic() || self.is_spectral() {
            dynamics.state = DynamicsState::Off;
        }
        self.detector.set(dynamics);
    }

    fn scaled(&self, scale: f64) -> FilterSpec {
        let gain_db = (self.spec.gain_db * scale).clamp(GAIN_RANGE_DB.0, GAIN_RANGE_DB.1);
        FilterSpec {
            gain_db,
            ..self.spec
        }
    }

    /// Brings the band to everything asked for. It is idle or already in the right place.
    fn settle(&mut self, scale: f64) {
        self.place = self.wanted;
        let (spec, form) = (self.scaled(scale), self.place.form);
        let state = match form {
            Form::Linear => BandState::Off,
            _ => self.state,
        };
        self.each(|b| {
            b.set_parallel(form == Form::Parallel);
            b.set_spec(spec);
            b.set_state(state);
        });
        self.settle_dynamics(scale);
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
