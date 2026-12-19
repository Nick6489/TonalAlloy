// SPDX-License-Identifier: AGPL-3.0-only
// Port of source/dsp/filter/iir_filter/coeff/ivantsov_{common,profiles,design}.hpp of
// ZL Equalizer 2 at abc6de9d, Copyright (C) 2026 zsliu98, AGPL-3.0.
//! The de-cramping frequency map and the spectral factors built on it.
//!
//! With `c = cot²(π f / fs)`, the squared magnitude of a digital biquad is a ratio of quadratics
//! in `c`. The analog prototype has the same form in `1 / f²`. The bilinear transform identifies
//! the two, which bends the response towards Nyquist. Here the cutoff is mapped to a pair
//! `(r, s)` instead: `r` places the cutoff and `s` stays above zero at Nyquist, where an analog
//! filter still passes energy. Ivantsov derives the pair in closed form (eqs. 2.10 and 2.11);
//! ZL Equalizer 2 adds small fitted corrections per filter type, its "profiles".

use crate::spec::{FREQUENCY_RANGE_HZ, FilterType};
use std::f64::consts::{FRAC_2_PI, LN_10, PI};

const INV_PI_SQ: f64 = 1.0 / (PI * PI);
const SIGMA: f64 = 2.00143;
/// Value of `s` for every map except the high pass one.
const S0: f64 = SIGMA * SIGMA * INV_PI_SQ;
const S0_HIGH_PASS_INF: f64 = 4.0 * INV_PI_SQ;
/// Where eq. (2.10) is bridged to the analog map, as frequency over sample rate.
const BRIDGE: (f64, f64) = (0.4996419767299294, 0.515);

/// A correction over frequency: a constant, a part odd around fs/2, and a part that follows
/// either the Q or the order.
#[derive(Clone, Copy)]
struct Field {
    k: f64,
    b: f64,
    c: f64,
}

impl Field {
    const ZERO: Self = Self::new(0.0, 0.0, 0.0);

    const fn new(k: f64, b: f64, c: f64) -> Self {
        Self { k, b, c }
    }

    fn at(self, u: f64, v: f64) -> f64 {
        let t = u * (1.0 - u);
        4.0 * t * t * (self.k + self.b * (2.0 * u - 1.0) + self.c * v)
    }
}

/// The fitted corrections of one filter type.
#[derive(Clone, Copy)]
pub(crate) struct Profile {
    warp: Field,
    interior: Field,
    nyquist: Field,
    high_pass_map: bool,
}

impl Profile {
    const NONE: Self = Self {
        warp: Field::ZERO,
        interior: Field::ZERO,
        nyquist: Field::ZERO,
        high_pass_map: false,
    };

    const fn warp(k: f64, b: f64, c: f64) -> Self {
        Self {
            warp: Field::new(k, b, c),
            ..Self::NONE
        }
    }

    /// The fit for `kind`. Digits as published in `ivantsov_profiles.hpp`.
    pub(crate) const fn of(kind: FilterType) -> Self {
        match kind {
            FilterType::Peak => Self {
                interior: Field::new(0.84755985543093415, -3.7018456021553767, 1.2416921313057789),
                nyquist: Field::new(
                    -3.4531281567939778,
                    -3.5828523276558308,
                    -0.015879117418596388,
                ),
                ..Self::NONE
            },
            FilterType::LowShelf => Self::warp(
                -1.4866294108110838,
                -4.8858974070593657,
                -1.6789073725787573,
            ),
            FilterType::LowPass => Self::warp(
                -1.2440544952049786,
                -4.1641776075177024,
                -1.5849875715162771,
            ),
            FilterType::HighShelf => Self::warp(
                -1.5016581327867062,
                -4.9609043331481679,
                -1.6336236593254145,
            ),
            FilterType::HighPass => Self {
                high_pass_map: true,
                ..Self::warp(
                    -0.52005893190015917,
                    -2.3802269384420738,
                    -1.4672755132236017,
                )
            },
            FilterType::BandPass => Self {
                interior: Field::new(
                    0.16195669563851325,
                    -0.068642938778814555,
                    0.20555013283775697,
                ),
                nyquist: Field::new(
                    -3.1870684650253769,
                    0.10154481811297178,
                    -0.071141606081821088,
                ),
                high_pass_map: true,
                ..Self::NONE
            },
            FilterType::TiltShelf => Self::warp(
                -1.5513108405194251,
                -5.0222564847197892,
                -1.5789430488808871,
            ),
            FilterType::FlatTilt => Self::warp(-0.62590931398955951, -4.9410939140049122, 0.0),
            FilterType::AllPass => Self {
                warp: Field::new(3.9765452855309955, 0.11071448628822762, 0.0),
                interior: Field::new(3.787612631063253, 2.2121530097172752, 3.3742243726535945),
                nyquist: Field::new(-3.484231314482324, 1.5774370844085515, 0.25490451718327289),
                high_pass_map: false,
            },
            FilterType::Notch | FilterType::FlatGain => Self::NONE,
        }
    }

    /// How many poles, `spacing` octaves apart, a [partial pass](crate::PartialPass) needs from
    /// its corner on, for an error of 0.005 dB between 10 Hz and Nyquist at every frequency.
    pub(crate) fn tail(&self, sample_rate: f64, order: usize, spacing: f64) -> usize {
        let is_high = self.high_pass_map;
        let (lowest, highest) = FREQUENCY_RANGE_HZ;
        let (edge, corner) = if is_high {
            (lowest, highest)
        } else {
            (0.5 * sample_rate, lowest)
        };
        // the squared cotangent at the edge of the range
        let c = if is_high {
            (PI * edge / sample_rate).tan().powi(2).recip()
        } else {
            0.0
        };
        let analog = (edge / corner).max(corner / edge);
        let tolerance = (0.005 * LN_10 / 10.0).exp_m1();
        let count = |distance: f64| {
            let octaves = (distance.max(analog) / tolerance.sqrt()).log2();
            (0.5 + octaves / spacing).ceil().max(1.0)
        };
        let squared = |r: f64, s: f64| {
            if is_high {
                (c + s) / r.max(1e-30)
            } else {
                r / (c + s).max(1e-30)
            }
        };
        let end = Map::base(corner / sample_rate, is_high);
        let without = squared(end.r, end.s);

        // the corrections move the corner. Bounds for that, in pieces of all corner frequencies
        const PIECES: i32 = 16;
        let n = order as f64;
        let k = self.warp.k + self.warp.c * (n - 2.0) / (n + 2.0);
        let (from, to) = (lowest / sample_rate, highest / sample_rate);
        let ratio = (to / from).powf(1.0 / f64::from(PIECES));
        let mut most = without;
        let mut x1 = from;
        for i in 1..=PIECES {
            let x2 = if i == PIECES { to } else { to.min(x1 * ratio) };
            let (b1, b2) = (Map::base(x1, is_high), Map::base(x2, is_high));
            let u = coordinate(0.5f64.clamp(x1, x2));
            let t = u * (1.0 - u);
            let term = 4.0 * t * t;
            let [e1, e2] = [x1, x2].map(|x| k + self.warp.b * (2.0 * coordinate(x) - 1.0));
            let least = (1.0 + term * e1.min(e2).min(0.0)).max(1e-6);
            let largest = 1.0 + term * e1.max(e2).max(0.0);
            // what is left of the larger one in a smooth difference of r and s
            let rest = |r: f64, s: f64, other: f64| {
                let (d, e) = (r - other, 1e-6 * r * s);
                let root = (d * d + e).sqrt();
                if d >= 0.0 {
                    0.5 * (d + root)
                } else {
                    0.5 * e / (root - d)
                }
            };
            let (low, high) = (rest(b2.r, b2.s, b1.s), rest(b1.r, b1.s, b2.s));
            for w in [least, largest] {
                let (r_low, r_high) = if w <= 1.0 {
                    (b2.r * w + low * (1.0 - w), b1.r * w + high * (1.0 - w))
                } else {
                    (b2.r, b1.r + b1.r.min(b1.s) * (w - 1.0))
                };
                let distance = if is_high {
                    squared(r_low, b1.s * w)
                } else {
                    squared(r_high, b2.s * w)
                };
                most = most.max(distance);
            }
            x1 = x2;
        }
        count(without.sqrt()).max(count(most.sqrt())) as usize
    }

    /// A second-order all pass uses the damping corrections only.
    pub(crate) const fn without_warp(self) -> Self {
        Self {
            warp: Field::ZERO,
            ..self
        }
    }
}

/// `cot²(π t / 2)` for `t = 2 f / fs` in (0, 1], by a rational fit that keeps the zero at
/// Nyquist and the pole at DC exact.
fn cot_squared(t: f64) -> f64 {
    let z = t * t;
    let p = FRAC_2_PI
        + z * (-0.1002190373987742
            + z * (0.003453818980786812 + z * (-1.930007112695314e-5 - 4.976543227203295e-8 * z)));
    let q =
        1.0 + z * (-0.33495666239680266 + z * (0.0226485337561221 - 0.00035234184242549947 * z));
    let cot = (1.0 - t) * (1.0 + t) * p / (t * q);
    cot * cot
}

/// `4 / (π t)² - cot²(π t / 2)`, fitted directly because the subtraction cancels near DC.
fn high_pass_s(t: f64) -> f64 {
    let z = t * t;
    let p = 2.0 / 3.0
        + z * (-0.5899951634304239
            + z * (0.1316087457738801
                + z * (-0.011007203190926138
                    + z * (0.0003080496268656112 - 1.4819948715436831e-8 * z))));
    let q = 1.0
        + z * (-0.6382526351184019
            + z * (0.13656659625645318 + z * (-0.011110962147011696 + 0.0003087767388308614 * z)));
    p / q
}

/// The cutoff in the coordinates of the digital magnitude response.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Map {
    pub(crate) r: f64,
    pub(crate) s: f64,
}

impl Map {
    /// The uncorrected map at `x = f / fs`, continued smoothly through Nyquist.
    fn base(x: f64, high_pass: bool) -> Self {
        let px = PI * x;
        let analog = 1.0 / (px * px);
        if high_pass {
            // eq. (2.11): the DC slope is exact, s carries the correction
            let s = if x <= 0.495 {
                high_pass_s(2.0 * x)
            } else if x >= 0.505 {
                S0_HIGH_PASS_INF
            } else {
                let t = (x - 0.495) * 100.0;
                0.41326687562750047
                    + t * (-0.015720337272803801
                        + t * (0.0074942513711594855 + t * 0.00024394484349494344))
            };
            return Self { r: analog, s };
        }
        // eq. (2.10)
        let r = if x <= BRIDGE.0 {
            S0 + cot_squared(2.0 * x)
        } else if x >= BRIDGE.1 {
            analog
        } else {
            let t = (x - BRIDGE.0) * 65.112546218677593;
            0.4058657640249656
                + t * (-0.00010853680918800215
                    + t * (-0.048536290048622796 + t * 0.024798795672275109))
        };
        Self { r, s: S0 }
    }

    /// The corrected map of a filter of `order` at `x = f / fs`.
    pub(crate) fn new(x: f64, profile: &Profile, order: usize) -> Self {
        Self::partial(x, profile, order, 1.0)
    }

    /// The same with only a part of the correction.
    pub(crate) fn partial(x: f64, profile: &Profile, order: usize, part: f64) -> Self {
        let base = Self::base(x, profile.high_pass_map);
        let n = order as f64;
        let sw = profile.warp.at(coordinate(x), (n - 2.0) / (n + 2.0));
        let d = base.r - base.s;
        // a smooth minimum of r and s
        let weight = 0.5 * (base.r + base.s - (d * d + 1e-6 * base.r * base.s).sqrt());
        Self {
            r: base.r + part * (weight * sw),
            s: base.s + part * (base.s * sw),
        }
    }

    /// The map with the damping terms of a section of quality `q`.
    pub(crate) fn damped(self, x: f64, profile: &Profile, q: f64) -> Shape {
        let u = coordinate(x);
        let v = (q - 1.0) / (q + 1.0);
        Shape {
            r: self.r,
            s: self.s,
            l: self.r * (1.0 + profile.interior.at(u, v)),
            n: self.r * self.s * (1.0 + profile.nyquist.at(u, v)),
        }
    }
}

fn coordinate(x: f64) -> f64 {
    let z = 4.0 * x * x;
    z / (1.0 + z)
}

/// A map with its damping: `(c + y)² + l c + n` for the squared response, before Q.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Shape {
    pub(crate) r: f64,
    pub(crate) s: f64,
    pub(crate) l: f64,
    pub(crate) n: f64,
}

impl Shape {
    /// Divides the damping by Q².
    pub(crate) fn over_q(self, q: f64) -> Self {
        let inv = 1.0 / (q * q);
        Self {
            l: self.l * inv,
            n: self.n * inv,
            ..self
        }
    }

    /// Keeps the damping of a bell above Nyquist large enough for its skirt to stay monotonic.
    pub(crate) fn with_bell_floor(mut self, x: f64) -> Self {
        const JOIN: f64 = 0.2;
        if x > 0.5 {
            let floor = 0.5 * self.l * (self.s - self.r);
            let inv = (0.25 / JOIN) / self.n;
            let delta = (JOIN * self.n - (floor - self.n).abs()).max(0.0);
            self.n = self.n.max(floor) + delta * delta * inv;
        }
        self
    }

    /// The factor of one side of a shelf, whose corner is moved by `gain`.
    pub(crate) fn shelf_factor(&self, gain: f64) -> Factor {
        Factor::damped(self.s - self.r * gain, self.l * gain, self.n * gain)
    }
}

/// What a bell in parallel form adds to its input at a gain of 1 more than unity: one minus a
/// notch, so that it is exactly 1 at the frequency. The numerator and the denominator.
pub(crate) fn parallel_bell(x: f64, q: f64) -> (Factor, Factor) {
    let profile = Profile::of(FilterType::Peak);
    let a = Map::new(x, &profile, 2).damped(x, &profile, q).over_q(q);
    let y = a.s - a.r;
    let denominator = Factor::damped(y, a.l, a.n);
    let mut notch_y = y;
    let mut nyquist = a.n / (denominator.nyquist + y.abs());
    if x > BRIDGE.0 && x < BRIDGE.1 {
        notch_y = if x <= 0.5 {
            -cot_squared(2.0 * x)
        } else {
            // meets the map in value and slope at the end of the bridge, and is level at Nyquist
            let t = (x - 0.5) / (BRIDGE.1 - 0.5);
            let blend = t * t * (3.0 - 2.0 * t);
            y * blend * blend
        };
        nyquist += y.abs() - notch_y.abs();
    }
    let notch_middle = 2.0 * notch_y.max(0.0).sqrt();
    let numerator = Factor::new(0.0, nyquist, denominator.middle - notch_middle);
    (numerator, denominator)
}

/// The notch has a fit of its own: its null must land on the frequency exactly.
#[derive(Clone, Copy, Debug)]
pub(crate) struct NotchShape {
    pub(crate) y: f64,
    pub(crate) l: f64,
    pub(crate) n: f64,
    pub(crate) middle: f64,
}

impl NotchShape {
    pub(crate) fn new(x: f64) -> Self {
        const L0: f64 = 0.53;
        const L1: f64 = 5.2;
        const L2: f64 = -17.886596237286017;
        const L3: f64 = 26.560935381892378;
        const N0: f64 = 0.6184638531441029;
        const N1: f64 = 0.1597910616408911;
        const N2: f64 = 1.825320260201514;
        // bounds the slowest pole to about 24 ms at 48 kHz with Q 1 at Nyquist
        const FLOOR: f64 = 1.0e-7;
        let t = 2.0 * x;
        if t < 1.0 {
            let a = cot_squared(t);
            let v = 1.0 - t;
            let l = a + S0 + t * t * (L0 - S0 + v * (L1 + v * (L2 + v * L3)));
            let n = FLOOR + a * (S0 + t * t * (N0 + v * (N1 + v * N2)));
            return Self {
                y: -a,
                l,
                n,
                middle: 0.0,
            };
        }
        const C: f64 = S0_HIGH_PASS_INF;
        const D: f64 = 4.0 * L0 - 2.0 * S0 - L1;
        const E: f64 = 12.0;
        const F: f64 = C - L0 - D - E;
        let u = 1.0 / t;
        let v = 1.0 - u;
        let w = (v * 262_144.0).min(1.0);
        let b = (2.0 / PI + 0.875 * u) * v * (w * (2.0 - w));
        let g = u * (3.0 - 2.0 * u);
        Self {
            y: b * b,
            l: u * u * (L0 + v * (D + v * (E + v * F))),
            n: u * u * (v * v * (C * C + 0.75 * u) + FLOOR * g * g),
            middle: 2.0 * b,
        }
    }
}

/// A minimum-phase second-order polynomial in `z⁻¹`. `dc` and `nyquist` are a quarter of its
/// values at z = 1 and z = -1, times the common scale of the section; `middle` separates the
/// outer taps. The taps are
/// `[dc + nyquist + middle, 2 (dc - nyquist), dc + nyquist - middle]`.
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(missing_docs)]
pub struct Factor {
    pub dc: f64,
    pub nyquist: f64,
    pub middle: f64,
}

impl Factor {
    pub(crate) const fn new(dc: f64, nyquist: f64, middle: f64) -> Self {
        Self {
            dc,
            nyquist,
            middle,
        }
    }

    /// The minimum-phase factor of `(c + y)² + l c + n`, scaled to unity at DC.
    pub(crate) fn damped(y: f64, l: f64, n: f64) -> Self {
        let v = (y * y + n).sqrt();
        Self::new(1.0, v, (2.0 * (v + y) + l).max(0.0).sqrt())
    }

    pub(crate) fn leading(&self) -> f64 {
        self.dc + self.nyquist + self.middle
    }
}

/// One digital section, independent of the structure that will run it.
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(missing_docs)]
pub enum Factors {
    /// `gain (zero_dc (1 + z⁻¹) + zero (1 - z⁻¹)) / ((1 + z⁻¹) + pole (1 - z⁻¹))`.
    First {
        gain: f64,
        zero_dc: f64,
        zero: f64,
        pole: f64,
    },
    /// `gain · numerator / denominator`, with the denominator's `dc` at 1.
    Second {
        gain: f64,
        numerator: Factor,
        denominator: Factor,
    },
}

impl Default for Factors {
    fn default() -> Self {
        Self::gain(1.0)
    }
}

impl Factors {
    /// A plain gain, with both poles at z = 0: the section has no memory.
    pub(crate) const fn gain(gain: f64) -> Self {
        let unit = Factor::new(1.0, 1.0, 2.0);
        Self::Second {
            gain,
            numerator: unit,
            denominator: unit,
        }
    }

    /// The squared magnitude at `w` radians per sample, for `sine = sin²(w / 2)`. In this form no
    /// digits are lost near DC, where the poles and zeros of a filter are close to each other.
    #[inline]
    pub fn power(&self, sine: f64) -> f64 {
        let cosine = 1.0 - sine;
        match *self {
            Self::First {
                gain,
                zero_dc,
                zero,
                pole,
            } => {
                let above = zero_dc * zero_dc * cosine + zero * zero * sine;
                gain * gain * above / (cosine + pole * pole * sine)
            }
            Self::Second {
                gain,
                numerator,
                denominator,
            } => {
                let of = |f: &Factor| {
                    let real = f.dc * cosine - f.nyquist * sine;
                    real * real + f.middle * f.middle * sine * cosine
                };
                gain * gain * of(&numerator) / of(&denominator)
            }
        }
    }

    pub(crate) fn scaled(mut self, by: f64) -> Self {
        match &mut self {
            Self::First { gain, .. } | Self::Second { gain, .. } => *gain *= by,
        }
        self
    }
}
