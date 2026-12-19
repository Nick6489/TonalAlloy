// SPDX-License-Identifier: AGPL-3.0-only
// Port of source/dsp/filter/filter_design/filter_design.hpp, helpers.hpp and
// ideal_filter/coeff/ideal_coeff.cpp of ZL Equalizer 2 at abc6de9d,
// Copyright (C) 2026 zsliu98, AGPL-3.0.
//! From a filter to its cascade of first- and second-order sections.

use crate::map::{Factor, Factors, Map, NotchShape, Profile, Shape, parallel_bell};
use crate::partial::PartialPass;
use crate::prototype::AnalogSection;
use crate::realize::Realization;
use crate::response::{Complex, Response};
use crate::spec::{FilterSpec, FilterType, db_to_gain};
use std::f64::consts::{FRAC_1_SQRT_2, LN_10, LOG10_2, PI, SQRT_2, TAU};

/// The most sections any filter needs: a [partial pass](crate::PartialPass) of 96 dB/octave has 8
/// for the filter itself, 13 bells, and 16 poles of first order.
pub const MAX_SECTIONS: usize = 37;
/// The same without partial passes: a 96 dB/octave bell, one shelf bank per edge. They are designed
/// for every sample while they move, so nothing larger is copied around for them.
const USUAL_SECTIONS: usize = 16;

/// A designed filter: up to [`MAX_SECTIONS`] sections in series, stored in place.
#[derive(Clone, Copy, Debug)]
pub struct Cascade<S, const N: usize = MAX_SECTIONS> {
    sections: [S; N],
    len: usize,
    /// How many of them are first order. They come first.
    first: usize,
}

impl<S: Copy + Default, const N: usize> Default for Cascade<S, N> {
    fn default() -> Self {
        Self {
            sections: [S::default(); N],
            len: 0,
            first: 0,
        }
    }
}

impl<S: Copy + Default, const N: usize> Cascade<S, N> {
    /// The sections, in processing order.
    pub fn sections(&self) -> &[S] {
        &self.sections[..self.len]
    }

    /// How many of the sections are first order. The second-order ones follow them.
    pub fn first_order(&self) -> usize {
        self.first
    }

    pub(crate) fn push(&mut self, section: S) {
        self.sections[self.len] = section;
        self.len += 1;
    }

    /// Adds a first-order section, before any other is there.
    pub(crate) fn push_first(&mut self, section: S) {
        debug_assert_eq!(self.len, self.first);
        self.push(section);
        self.first += 1;
    }

    /// Becomes `from` in another form. What is beyond its end is not touched.
    pub(crate) fn take<T: Copy + Default, const M: usize>(
        &mut self,
        from: &Cascade<T, M>,
        f: impl Fn(T) -> S,
    ) {
        (self.len, self.first) = (0, from.first);
        from.sections().iter().for_each(|&s| self.push(f(s)));
    }

    pub(crate) fn map<T: Copy + Default, const M: usize>(
        &self,
        f: impl Fn(S) -> T,
    ) -> Cascade<T, M> {
        let mut out = Cascade::default();
        out.take(self, f);
        out
    }
}

impl<S: Response + Copy + Default, const N: usize> Response for Cascade<S, N> {
    fn response(&self, w: f64) -> Complex {
        self.sections()
            .iter()
            .fold(Complex::real(1.0), |h, s| h * s.response(w))
    }
}

/// Designs the digital filter. Bounded and without allocation, so it may run on the audio
/// thread. `spec` must be [sanitized](FilterSpec::sanitized).
pub fn design<R: Realization>(spec: &FilterSpec, sample_rate: f64) -> Cascade<R> {
    let mut out = Cascade::default();
    design_into(spec, sample_rate, &mut out);
    out
}

/// The same in the place of another filter, which is faster.
pub fn design_into<R: Realization>(spec: &FilterSpec, sample_rate: f64, out: &mut Cascade<R>) {
    if spec.is_partial() {
        PartialPass::new(spec, sample_rate).design_into(spec, out);
    } else {
        out.take(&build::<Digital>(spec, sample_rate), R::realize);
    }
}

/// Designs the same sections without a structure, to look at their response.
pub fn design_factors(spec: &FilterSpec, sample_rate: f64) -> Cascade<Factors> {
    if spec.is_partial() {
        return PartialPass::new(spec, sample_rate).factors(spec);
    }
    build::<Digital>(spec, sample_rate).map(|s| s)
}

/// Designs what a filter in parallel form adds to its input, for an added gain of 1: the output
/// is the input plus `gain - 1` times this. `spec` must have a
/// [parallel form](FilterSpec::has_parallel_form). Its gain does not matter.
pub fn design_parallel<R: Realization>(spec: &FilterSpec, sample_rate: f64) -> Cascade<R> {
    let kind = match spec.kind {
        FilterType::LowShelf => FilterType::LowPass,
        FilterType::HighShelf => FilterType::HighPass,
        _ => {
            let order = spec.slope.max(spec.kind.min_slope()).order();
            let q = spec.q * bandwidth_scale(order);
            let (numerator, denominator) = parallel_bell(spec.frequency_hz / sample_rate, q);
            let section = R::realize(Factors::Second {
                gain: 1.0,
                numerator,
                denominator,
            });
            let mut out = Cascade::default();
            for _ in 0..order / 2 {
                out.push(section);
            }
            return out;
        }
    };
    design(&FilterSpec { kind, ..*spec }, sample_rate)
}

/// Designs the analog prototype the digital filter approximates, at full strength.
pub fn design_prototype(spec: &FilterSpec, sample_rate: f64) -> Cascade<AnalogSection> {
    build::<Analog>(spec, sample_rate).map(|s| s)
}

/// The side a shelf's gain is on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shelf {
    Low,
    High,
    Tilt,
}

impl Shelf {
    const fn kind(self) -> FilterType {
        match self {
            Self::Low => FilterType::LowShelf,
            Self::High => FilterType::HighShelf,
            Self::Tilt => FilterType::TiltShelf,
        }
    }
}

/// A domain in which sections can be designed; the arrangement of sections is shared.
/// `x` is frequency over sample rate and `g` the square root of a linear gain.
trait Domain {
    type Section: Copy + Default;
    /// What the sections of one bank have in common.
    type Bank: Copy;
    fn gain(gain: f64) -> Self::Section;
    fn scale(section: Self::Section, by: f64) -> Self::Section;
    fn first_pass(kind: FilterType, x: f64) -> Self::Section;
    fn first_shelf(shelf: Shelf, owner: FilterType, x: f64, g: f64) -> Self::Section;
    fn bank(kind: FilterType, x: f64, order: usize) -> Self::Bank;
    fn pass(bank: Self::Bank, kind: FilterType, q: f64) -> Self::Section;
    fn shelf(bank: Self::Bank, shelf: Shelf, g: f64, q: f64) -> Self::Section;
    fn bell(x: f64, gain: f64, q: f64) -> Self::Section;
}

type Sections<D> = Cascade<<D as Domain>::Section, USUAL_SECTIONS>;

fn build<D: Domain>(spec: &FilterSpec, sample_rate: f64) -> Sections<D> {
    let mut out = Cascade::default();
    let FilterSpec {
        kind,
        slope,
        frequency_hz: f,
        gain_db: db,
        q,
        strength: _,
    } = *spec;
    let order = slope.max(kind.min_slope()).order();
    let x = f / sample_rate;
    match kind {
        FilterType::FlatGain => out.push(D::gain(db_to_gain(db))),
        FilterType::FlatTilt => flat_tilt::<D>(&mut out, f, db, sample_rate),
        FilterType::LowPass | FilterType::HighPass | FilterType::AllPass => {
            if order == 1 {
                out.first = 1;
                out.push(D::first_pass(kind, x));
            } else {
                let bank = D::bank(kind, x, order);
                for_each_q(order, q, |q| out.push(D::pass(bank, kind, q)));
            }
        }
        FilterType::BandPass | FilterType::Notch => {
            let scale = bandwidth_scale(order);
            let q = if kind == FilterType::BandPass {
                q * scale
            } else {
                q / scale
            };
            let section = D::pass(D::bank(kind, x, 2), kind, q);
            for _ in 0..order / 2 {
                out.push(section);
            }
        }
        FilterType::LowShelf => shelf::<D>(&mut out, Shelf::Low, x, db, order, shelf_q(q)),
        FilterType::HighShelf => shelf::<D>(&mut out, Shelf::High, x, db, order, shelf_q(q)),
        FilterType::TiltShelf => shelf::<D>(&mut out, Shelf::Tilt, x, db, order, shelf_q(q)),
        FilterType::Peak if order == 2 => out.push(D::bell(x, db_to_gain(db), q)),
        FilterType::Peak => steep_bell::<D>(&mut out, x, sample_rate, db, order, q),
    }
    out
}

/// What sharpens or widens identical sections so that their cascade keeps its width.
fn bandwidth_scale(order: usize) -> f64 {
    (0.6 * LN_10 / order as f64).exp_m1().sqrt()
}

/// Q 0.7071 stays 0.7071; on either side a shelf's Q acts at half strength.
fn shelf_q(q: f64) -> f64 {
    (q * FRAC_1_SQRT_2).sqrt()
}

fn shelf_gain(db: f64, sections: usize) -> f64 {
    db_to_gain(0.5 * db / sections as f64)
}

fn shelf<D: Domain>(out: &mut Sections<D>, side: Shelf, x: f64, db: f64, order: usize, q: f64) {
    if order == 1 {
        out.first = 1;
        out.push(D::first_shelf(side, side.kind(), x, db_to_gain(0.5 * db)));
    } else {
        let g = shelf_gain(db, order / 2);
        let bank = D::bank(side.kind(), x, order);
        for_each_q(order, q, |q| out.push(D::shelf(bank, side, g, q)));
    }
}

/// A flat-topped bell: a shelf up at one edge and the opposite shelf at the other. An edge far
/// outside the spectrum needs no shelf.
fn bell_edges(x: f64, fs: f64, q: f64) -> (Option<f64>, Option<f64>) {
    const MIN_EDGE_HZ: f64 = 0.05;
    const MAX_EDGE: f64 = 16.0;
    let h = 0.5 / q;
    let scale = h + (h * h + 1.0).sqrt();
    let (low, high) = (x / scale, x * scale);
    (
        (low * fs > MIN_EDGE_HZ).then_some(low),
        (high < MAX_EDGE).then_some(high),
    )
}

fn steep_bell<D: Domain>(out: &mut Sections<D>, x: f64, fs: f64, db: f64, order: usize, q: f64) {
    let edges = bell_edges(x, fs, q);
    let q = FRAC_1_SQRT_2;
    match edges {
        (Some(low), Some(high)) => {
            shelf::<D>(out, Shelf::Low, low, -db, order, q);
            shelf::<D>(out, Shelf::Low, high, db, order, q);
        }
        (Some(low), None) => shelf::<D>(out, Shelf::High, low, db, order, q),
        (None, Some(high)) => shelf::<D>(out, Shelf::Low, high, db, order, q),
        (None, None) => out.push(D::gain(db_to_gain(db))),
    }
}

/// First-order shelves two octaves apart, which add up to a straight line.
fn flat_tilt<D: Domain>(out: &mut Sections<D>, pivot: f64, db: f64, fs: f64) {
    let count = match fs {
        _ if fs < 12_500.0 => 7,
        _ if fs < 50_000.0 => 8,
        _ if fs < 200_000.0 => 9,
        _ if fs < 800_000.0 => 10,
        _ => 11,
    };
    let g = db_to_gain(0.25 * db);
    let gain = g * g;
    // the analog cascade's power at the pivot, to bring it to 0 dB there
    let mut power = 1.0;
    let mut corner = 2.5;
    out.first = count;
    for _ in 0..count {
        let ratio = (pivot / corner) * (pivot / corner);
        power *= (gain * gain * ratio + gain) / (ratio + gain);
        let section = D::first_shelf(Shelf::High, FilterType::FlatTilt, corner / fs, g);
        out.push(section);
        corner *= 4.0;
    }
    let last = &mut out.sections[count - 1];
    *last = D::scale(*last, 1.0 / power.sqrt());
}

/// Calls `section` with the Q of each section: Butterworth at 0.7071, then spread so that the
/// response at the cutoff follows `q` while the sharpest sections take the larger share.
pub(crate) fn for_each_q(order: usize, q: f64, mut section: impl FnMut(f64)) {
    let count = order / 2;
    if count == 1 {
        return section(q);
    }
    let (n, m) = (order as f64, count as f64);
    let log_rq = (SQRT_2 * q).log2();
    let step = log_rq * (12.0 * LOG10_2) / (n * n.sqrt());
    for i in 0..count {
        let butterworth = 0.5 / (PI / (4.0 * m) * (2 * i + 1) as f64).cos();
        section(butterworth * (log_rq / m + (i as f64 + 0.5 - 0.5 * m) * step).exp2());
    }
}

struct Digital;

#[derive(Clone, Copy)]
struct DigitalBank {
    x: f64,
    profile: Profile,
    map: Map,
}

impl DigitalBank {
    fn shape(self, q: f64) -> Shape {
        self.map.damped(self.x, &self.profile, q).over_q(q)
    }
}

impl Domain for Digital {
    type Section = Factors;
    type Bank = DigitalBank;

    fn gain(gain: f64) -> Factors {
        Factors::gain(gain)
    }

    fn scale(section: Factors, by: f64) -> Factors {
        section.scaled(by)
    }

    fn first_pass(kind: FilterType, x: f64) -> Factors {
        let Map { r, s } = Map::new(x, &Profile::of(kind), 1);
        let pole = (r + s).sqrt();
        let (zero_dc, zero) = match kind {
            FilterType::HighPass => (0.0, r.sqrt()),
            FilterType::AllPass => (1.0, -pole),
            _ => (1.0, s.sqrt()),
        };
        Factors::First {
            gain: 1.0,
            zero_dc,
            zero,
            pole,
        }
    }

    fn first_shelf(shelf: Shelf, owner: FilterType, x: f64, g: f64) -> Factors {
        let Map { r, s } = Map::new(x, &Profile::of(owner), 1);
        let high = (s + r * g * g).sqrt();
        let low = (r + s * g * g).sqrt();
        let (gain, zero_dc, zero, pole) = match shelf {
            Shelf::Low => (g, g, low, high),
            Shelf::High => (1.0, 1.0, high, low / g),
            Shelf::Tilt => (1.0 / g, 1.0, high, low / g),
        };
        Factors::First {
            gain,
            zero_dc,
            zero,
            pole,
        }
    }

    fn bank(kind: FilterType, x: f64, order: usize) -> DigitalBank {
        let profile = match kind {
            FilterType::AllPass => Profile::of(kind).without_warp(),
            _ => Profile::of(kind),
        };
        let map = Map::new(x, &profile, order);
        DigitalBank { x, profile, map }
    }

    fn pass(DigitalBank { x, profile, map }: DigitalBank, kind: FilterType, q: f64) -> Factors {
        let (numerator, denominator) = if kind == FilterType::Notch {
            let a = NotchShape::new(x);
            let inv = 1.0 / (q * q);
            (
                Factor::new(1.0, a.y.abs(), a.middle),
                Factor::damped(a.y, a.l * inv, a.n * inv),
            )
        } else {
            let a = map.damped(x, &profile, q).over_q(q);
            let denominator = Factor::damped(a.s - a.r, a.l, a.n);
            let numerator = match kind {
                FilterType::LowPass => Factor::new(1.0, a.s, 2.0 * a.s.sqrt()),
                FilterType::HighPass => Factor::new(0.0, a.r, 0.0),
                FilterType::BandPass => Factor::new(0.0, a.n.sqrt(), a.l.sqrt()),
                _ => Factor::new(1.0, denominator.nyquist, -denominator.middle),
            };
            (numerator, denominator)
        };
        Factors::Second {
            gain: 1.0,
            numerator,
            denominator,
        }
    }

    fn shelf(bank: DigitalBank, shelf: Shelf, g: f64, q: f64) -> Factors {
        shelf_factors(bank.shape(q), shelf, g)
    }

    fn bell(x: f64, gain: f64, q: f64) -> Factors {
        bell_factors(bell_shape(x, q), gain)
    }
}

fn shelf_factors(a: Shape, shelf: Shelf, g: f64) -> Factors {
    let inv = 1.0 / g;
    let (high, low) = (a.shelf_factor(g), a.shelf_factor(inv));
    let (gain, numerator, denominator) = match shelf {
        Shelf::Low => (g * g, low, high),
        Shelf::High => (1.0, high, low),
        Shelf::Tilt => (inv, high, low),
    };
    Factors::Second {
        gain,
        numerator,
        denominator,
    }
}

fn bell_shape(x: f64, q: f64) -> Shape {
    let profile = Profile::of(FilterType::Peak);
    Map::new(x, &profile, 2)
        .damped(x, &profile, q)
        .with_bell_floor(x)
        .over_q(q)
}

pub(crate) fn bell_factors(a: Shape, gain: f64) -> Factors {
    let y = a.s - a.r;
    Factors::Second {
        gain: 1.0,
        numerator: Factor::damped(y, a.l * gain, a.n * gain),
        denominator: Factor::damped(y, a.l / gain, a.n / gain),
    }
}

/// The part of a bell or shelf design that stays fixed while only gain changes.
#[derive(Clone, Debug)]
pub struct GainDesign {
    shapes: [Shape; USUAL_SECTIONS],
    kind: GainKind,
}

#[derive(Clone, Copy, Debug)]
enum GainKind {
    Bell,
    Shelf(Shelf, usize),
    TwoEdges(usize),
    Full(FilterSpec, f64),
}

impl GainDesign {
    /// Prepare a sanitized filter. Rebuild when anything except gain changes.
    pub fn new(spec: &FilterSpec, sample_rate: f64) -> Self {
        let x = spec.frequency_hz / sample_rate;
        let order = spec.slope.max(spec.kind.min_slope()).order();
        let count = order / 2;
        let mut shapes = [Shape::default(); USUAL_SECTIONS];
        let mut bank = |side: Shelf, x, q, start: usize| {
            let bank = Digital::bank(side.kind(), x, order);
            let mut i = start;
            for_each_q(order, q, |q| {
                shapes[i] = bank.shape(q);
                i += 1;
            });
        };
        let full = GainKind::Full(*spec, sample_rate);
        let kind = match spec.kind {
            FilterType::Peak if order == 2 => {
                shapes[0] = bell_shape(x, spec.q);
                GainKind::Bell
            }
            FilterType::Peak => match bell_edges(x, sample_rate, spec.q) {
                (Some(low), Some(high)) => {
                    bank(Shelf::Low, low, FRAC_1_SQRT_2, 0);
                    bank(Shelf::Low, high, FRAC_1_SQRT_2, count);
                    GainKind::TwoEdges(count)
                }
                // A missing edge needs a different arrangement. Keep the full design there.
                _ => full,
            },
            FilterType::LowShelf | FilterType::HighShelf | FilterType::TiltShelf if order > 1 => {
                let side = match spec.kind {
                    FilterType::LowShelf => Shelf::Low,
                    FilterType::HighShelf => Shelf::High,
                    _ => Shelf::Tilt,
                };
                bank(side, x, shelf_q(spec.q), 0);
                GainKind::Shelf(side, count)
            }
            _ => full,
        };
        Self { shapes, kind }
    }

    /// Realize the same sections as [`design`] at this gain, in the place of another filter.
    pub fn design_into<R: Realization>(&self, gain_db: f64, out: &mut Cascade<R>) {
        if let GainKind::Full(spec, fs) = self.kind {
            return design_into(&FilterSpec { gain_db, ..spec }, fs, out);
        }
        (out.len, out.first) = (0, 0);
        let mut shelf = |shapes: &[Shape], side, db| {
            let g = shelf_gain(db, shapes.len());
            for &shape in shapes {
                out.push(R::realize(shelf_factors(shape, side, g)));
            }
        };
        match self.kind {
            GainKind::Bell => out.push(R::realize(bell_factors(
                self.shapes[0],
                db_to_gain(gain_db),
            ))),
            GainKind::Shelf(side, n) => shelf(&self.shapes[..n], side, gain_db),
            GainKind::TwoEdges(n) => {
                shelf(&self.shapes[..n], Shelf::Low, -gain_db);
                shelf(&self.shapes[n..2 * n], Shelf::Low, gain_db);
            }
            GainKind::Full(..) => {}
        }
    }
}

struct Analog;

impl Domain for Analog {
    type Section = AnalogSection;
    /// The cutoff in radians per sample.
    type Bank = f64;

    fn gain(gain: f64) -> AnalogSection {
        AnalogSection::gain(gain)
    }

    fn scale(section: AnalogSection, by: f64) -> AnalogSection {
        section.scaled(by)
    }

    fn first_pass(kind: FilterType, x: f64) -> AnalogSection {
        let w = TAU * x;
        let (b1, b0) = match kind {
            FilterType::HighPass => (1.0, 0.0),
            FilterType::AllPass => (-1.0, w),
            _ => (0.0, w),
        };
        AnalogSection::First { a0: w, b1, b0 }
    }

    fn first_shelf(shelf: Shelf, _: FilterType, x: f64, g: f64) -> AnalogSection {
        let w = TAU * x;
        let (a0, b1, b0) = match shelf {
            Shelf::Low => (w / g, 1.0, w * g),
            Shelf::High => (w * g, g * g, w * g),
            Shelf::Tilt => (w * g, g, w),
        };
        AnalogSection::First { a0, b1, b0 }
    }

    fn bank(_: FilterType, x: f64, _: usize) -> f64 {
        TAU * x
    }

    fn pass(w: f64, kind: FilterType, q: f64) -> AnalogSection {
        let (d, w2) = (w / q, w * w);
        let (b2, b1, b0) = match kind {
            FilterType::LowPass => (0.0, 0.0, w2),
            FilterType::HighPass => (1.0, 0.0, 0.0),
            FilterType::BandPass => (0.0, d, 0.0),
            FilterType::Notch => (1.0, 0.0, w2),
            _ => (1.0, -d, w2),
        };
        AnalogSection::Second {
            a1: d,
            a0: w2,
            b2,
            b1,
            b0,
        }
    }

    fn shelf(w: f64, shelf: Shelf, g: f64, q: f64) -> AnalogSection {
        let (d, w2) = (g.sqrt() * w / q, w * w);
        let (a1, a0, b2, b1, b0) = match shelf {
            Shelf::Low => (d / g, w2 / g, 1.0, d, g * w2),
            Shelf::High => (d, g * w2, g * g, g * d, g * w2),
            Shelf::Tilt => (d, g * w2, g, d, w2),
        };
        AnalogSection::Second { a1, a0, b2, b1, b0 }
    }

    fn bell(x: f64, gain: f64, q: f64) -> AnalogSection {
        let (w, a) = (TAU * x, gain.sqrt());
        AnalogSection::Second {
            a1: w / (a * q),
            a0: w * w,
            b2: 1.0,
            b1: w * a / q,
            b0: w * w,
        }
    }
}
