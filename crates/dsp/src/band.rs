// SPDX-License-Identifier: AGPL-3.0-only
//! One band of the equalizer: a filter whose every change is free of clicks.

use crate::filter::{CHUNK, ParametricFilter};
use crate::smooth::{Ramp, Smoothing};
use tonal_alloy_design::{FilterSpec, Realization};

/// Whether a band is heard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BandState {
    /// Not in use: no processing at all.
    Off,
    /// Not heard, but its filter follows the signal, so switching it on has no onset.
    Bypassed,
    /// Heard.
    On,
}

/// A band. Values move as [`ParametricFilter`] moves them. A new type or slope needs other
/// sections, between which no state carries over, so the old and the new filter run together
/// for the length of one crossfade. Bypass fades between the input and the output.
///
/// A band costs two filters at most: a type that changes during a crossfade waits for its end.
#[derive(Clone, Debug)]
pub struct Band<R> {
    current: ParametricFilter<R>,
    incoming: ParametricFilter<R>,
    /// 0 to 1 while `incoming` takes over, at rest at 0 otherwise.
    takeover: Ramp,
    waiting: Option<FilterSpec>,
    /// How much of the band is heard, before the fade curve.
    presence: Ramp,
    state: BandState,
    fade_samples: f64,
    /// The gain at position 1 of a detector, in dB.
    target_db: f64,
    /// Whether the last sample followed a detector.
    was_dynamic: bool,
}

impl<R: Realization> Band<R> {
    /// A band that is off.
    ///
    /// # Panics
    /// If the sample rate is not a positive number.
    pub fn new(spec: FilterSpec, sample_rate: f64, smoothing: Smoothing) -> Self {
        let filter = ParametricFilter::new(spec, sample_rate, smoothing);
        Self {
            incoming: filter.clone(),
            current: filter,
            takeover: Ramp::at(0.0),
            waiting: None,
            presence: Ramp::at(0.0),
            state: BandState::Off,
            fade_samples: smoothing.fade * sample_rate,
            target_db: 0.0,
            was_dynamic: false,
        }
    }

    /// Sets the gain that a detector moves the band towards.
    pub(crate) fn set_target(&mut self, db: f64) {
        self.target_db = db;
        if self.is_idle() {
            self.current.jump_target(db);
        } else {
            self.current.set_target(db);
        }
        self.incoming.set_target(db);
    }

    /// Gives only what the band adds to its input, or the whole output. The band must be idle or
    /// about to [settle](Self::settle), and then get a filter that has a parallel form.
    pub(crate) fn set_parallel(&mut self, is_parallel: bool) {
        self.current.set_parallel(is_parallel);
        self.incoming.set_parallel(is_parallel);
    }

    /// The filter asked for last.
    pub fn spec(&self) -> FilterSpec {
        self.waiting.unwrap_or(if self.is_crossfading() {
            *self.incoming.spec()
        } else {
            *self.current.spec()
        })
    }

    /// The state asked for last.
    pub fn state(&self) -> BandState {
        self.state
    }

    fn is_crossfading(&self) -> bool {
        self.takeover.remaining() > 0
    }

    /// Samples until the band has finished fading in or out.
    pub(crate) fn fade_remaining(&self) -> usize {
        self.presence.remaining()
    }

    /// Off, and no longer fading out.
    pub(crate) fn is_idle(&self) -> bool {
        self.state == BandState::Off && self.presence.remaining() == 0
    }

    /// Switches the band on, off or to bypass.
    pub fn set_state(&mut self, state: BandState) {
        if self.is_idle() && state != BandState::Off {
            self.restart(self.spec());
        }
        self.state = state;
        let presence = if state == BandState::On { 1.0 } else { 0.0 };
        self.presence.go_over(presence, self.fade_samples);
    }

    /// Changes the filter.
    pub fn set_spec(&mut self, spec: FilterSpec) {
        let spec = spec.sanitized();
        if self.is_idle() {
            self.restart(spec);
        } else if self.is_crossfading() {
            if self.incoming.spec().layout_differs(&spec) {
                self.waiting = Some(spec);
            } else {
                self.waiting = None;
                self.incoming.move_to(spec);
            }
        } else if self.current.spec().layout_differs(&spec) {
            self.begin_takeover(spec);
        } else {
            self.current.move_to(spec);
        }
    }

    /// Ends every fade and movement at once and forgets the signal: for the start of playback.
    pub fn settle(&mut self) {
        self.restart(self.spec());
        let presence = if self.state == BandState::On {
            1.0
        } else {
            0.0
        };
        self.presence = Ramp::at(presence);
    }

    fn restart(&mut self, spec: FilterSpec) {
        self.current.jump(spec);
        self.current.jump_target(self.target_db);
        self.current.invalidate();
        self.takeover = Ramp::at(0.0);
        self.waiting = None;
    }

    fn begin_takeover(&mut self, spec: FilterSpec) {
        self.incoming.jump(spec);
        self.incoming.jump_target(self.target_db);
        self.incoming.invalidate();
        self.takeover = Ramp::at(0.0);
        self.takeover.go_over(1.0, self.fade_samples);
    }

    /// Processes one or two channels of equal length in place.
    ///
    /// # Panics
    /// If there are more than [`MAX_CHANNELS`](crate::MAX_CHANNELS) channels or their lengths
    /// differ.
    pub fn process(&mut self, channels: &mut [&mut [f64]]) {
        self.process_at(channels, None);
    }

    /// Processes with a gain at a position between the band's own and its target for every
    /// sample, if there are positions.
    pub(crate) fn process_at(&mut self, channels: &mut [&mut [f64]], positions: Option<&[f64]>) {
        match channels {
            [] => {}
            [a] => self.run([a], positions),
            [a, b] => self.run([a, b], positions),
            _ => panic!("at most {} channels", crate::MAX_CHANNELS),
        }
    }

    fn run<const C: usize>(&mut self, io: [&mut [f64]; C], positions: Option<&[f64]>) {
        let len = io[0].len();
        assert!(io.iter().all(|c| c.len() == len), "channel lengths differ");
        if positions.is_some() != self.was_dynamic {
            self.was_dynamic = positions.is_some();
            for filter in [&mut self.current, &mut self.incoming] {
                if self.was_dynamic {
                    filter.invalidate();
                } else {
                    filter.redesign();
                }
            }
        }
        let run =
            |filter: &mut ParametricFilter<R>, io: [&mut [f64]; C], from: usize| match positions {
                Some(all) => {
                    let n = io[0].len();
                    filter.run_between(io, &all[from..from + n]);
                }
                None => filter.run(io),
            };
        // what is heard where the band is not: the input goes past it, or beside it
        let input = if self.current.is_parallel() { 0.0 } else { 1.0 };
        let mut start = 0;
        while start < len && !self.is_idle() {
            let fading = self.presence.remaining() > 0;
            let steady = !fading && !self.is_crossfading();
            if steady && self.state == BandState::On {
                // nothing to mix
                return run(&mut self.current, io.map(|c| &mut c[start..]), start);
            }
            // a piece never runs past the end of a fade, so what follows it starts on time
            let mut n = CHUNK.min(len - start);
            for ramp in [&self.presence, &self.takeover] {
                if ramp.remaining() > 0 {
                    n = n.min(ramp.remaining());
                }
            }
            let end = start + n;
            let mut wet = [[0.0; CHUNK]; C];
            for c in 0..C {
                wet[c][..n].copy_from_slice(&io[c][start..end]);
            }
            let mut next = wet;
            run(
                &mut self.current,
                wet.each_mut().map(|c| &mut c[..n]),
                start,
            );
            if self.is_crossfading() {
                run(
                    &mut self.incoming,
                    next.each_mut().map(|c| &mut c[..n]),
                    start,
                );
                for i in 0..n {
                    let k = fade_curve(self.takeover.next());
                    for c in 0..C {
                        wet[c][i] += k * (next[c][i] - wet[c][i]);
                    }
                }
                if !self.is_crossfading() {
                    std::mem::swap(&mut self.current, &mut self.incoming);
                    if let Some(spec) = self.waiting.take() {
                        self.begin_takeover(spec);
                    }
                }
            }
            for i in 0..n {
                let k = fade_curve(self.presence.next());
                for c in 0..C {
                    let dry = io[c][start + i] * input;
                    // exact at both ends: a bypassed band returns its input bit for bit
                    io[c][start + i] = if k == 1.0 {
                        wet[c][i]
                    } else {
                        dry + k * (wet[c][i] - dry)
                    };
                }
            }
            start = end;
        }
        if self.current.is_parallel() {
            io.into_iter().for_each(|c| c[start..].fill(0.0));
        }
    }
}

/// Smoothstep: no corner at either end of a fade.
pub(crate) fn fade_curve(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}
