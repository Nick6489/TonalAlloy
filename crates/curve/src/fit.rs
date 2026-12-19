// SPDX-License-Identifier: AGPL-3.0-only
//! The bands that come closest to a curve.
//!
//! Bands run one after the other, so their gains in dB add up. That makes this an ordinary
//! problem of least squares. Bands are added one by one where they help most, and after each the
//! values of all are improved together, with the method of Levenberg and Marquardt.

use crate::read::{Curve, Source};
use std::f64::consts::{FRAC_1_SQRT_2, TAU};
use tonal_alloy_design::{DirectForm, FilterSpec, FilterType, Response, Slope, design};

/// The bands for a curve, and how well they do.
#[derive(Clone, Debug)]
pub struct Fit {
    /// From low to high frequency. A band for the overall gain, if one is needed, comes first.
    pub bands: Vec<FilterSpec>,
    /// The largest difference from the curve, in dB.
    pub largest_db: f64,
    /// Where that is, in Hz.
    pub largest_at_hz: f64,
    /// The typical difference: the root of the mean square, in dB.
    pub typical_db: f64,
}

/// A difference that nobody hears in a smooth curve. Fewer bands are worth more than less.
const GOOD_ENOUGH_DB: f64 = 0.25;
/// The range that is compared.
const RANGE_HZ: (f64, f64) = (20.0, 20_000.0);
/// Points per octave that are compared.
const PER_OCTAVE: f64 = 24.0;
/// For curves that are meant for every sample rate.
const USUAL_RATE: f64 = 48_000.0;
/// An overall gain below this is left to the other bands.
const LEAST_FLAT_DB: f64 = 0.25;
/// A curve that never leaves 0 dB by more than this does nothing.
const FLAT_DB: f64 = 0.05;
/// What a dB of gain in a band counts against a dB of difference at one frequency, so that no
/// two bands work hard against each other.
const EFFORT: f64 = 0.15;

/// Finds bands for a curve: with one band, with two, and so on up to `most`, as long as more
/// bands come closer. Empty if the curve does nothing.
pub fn fits(curve: &Curve, most: usize) -> Vec<Fit> {
    let problem = Problem::new(curve);
    if largest(&problem.target) < FLAT_DB {
        return Vec::new();
    }
    let mut all: Vec<Fit> = Vec::new();
    for bands in problem.solve(most) {
        let fit = finish(&problem, bands);
        if all
            .last()
            .is_none_or(|last| fit.typical_db < last.typical_db)
        {
            all.push(fit);
        }
    }
    all
}

/// A few of the [`fits`] to choose from, from few bands to many.
pub fn choices(all: Vec<Fit>) -> Vec<Fit> {
    let steps = [2, 4, 8, 12, 16, 20, usize::MAX];
    let mut some: Vec<Fit> = Vec::new();
    for step in steps {
        let best = all.iter().rev().find(|f| f.bands.len() <= step);
        if let Some(best) = best
            && some.last().is_none_or(|s| s.bands.len() < best.bands.len())
        {
            some.push(best.clone());
        }
    }
    some
}

fn finish(problem: &Problem, mut found: Vec<FilterSpec>) -> Fit {
    found.iter_mut().for_each(round);
    found.sort_by(|a, b| {
        let key = |s: &FilterSpec| (s.kind != FilterType::FlatGain, s.frequency_hz);
        key(a)
            .partial_cmp(&key(b))
            .expect("frequencies are numbers")
    });
    let rest = problem.rest(&found);
    let (at, largest) = rest
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
        .expect("there are points");
    let mut worst = (largest.abs(), problem.hz[at]);
    // and at the points of the curve itself: where it breaks off, the ones compared so far may lie on
    // both sides of the step
    let filters: Vec<_> = found
        .iter()
        .map(|b| design::<DirectForm>(&b.sanitized(), problem.rate))
        .collect();
    for (hz, want) in &problem.points {
        let w = TAU * hz / problem.rate;
        let got: f64 = filters.iter().map(|f| f.response(w).db()).sum();
        if (got - want).abs() > worst.0 {
            worst = ((got - want).abs(), *hz);
        }
    }
    Fit {
        largest_db: worst.0,
        largest_at_hz: worst.1,
        typical_db: (sum_of_squares(&rest) / rest.len() as f64).sqrt(),
        bands: found,
    }
}

/// To values that a user would also choose.
fn round(band: &mut FilterSpec) {
    let digits = 10f64.powf(band.frequency_hz.log10().floor() - 3.0);
    band.frequency_hz = (band.frequency_hz / digits).round() * digits;
    band.frequency_hz = (band.frequency_hz * 1e3).round() / 1e3;
    band.gain_db = (band.gain_db * 1e2).round() / 1e2;
    band.q = (band.q * 1e3).round() / 1e3;
}

struct Problem {
    rate: f64,
    hz: Vec<f64>,
    target: Vec<f64>,
    /// The points of the curve itself, where it is compared.
    points: Vec<(f64, f64)>,
}

fn sum_of_squares(x: &[f64]) -> f64 {
    x.iter().map(|x| x * x).sum()
}

fn largest(x: &[f64]) -> f64 {
    x.iter().fold(0.0, |a, x| a.max(x.abs()))
}

/// The values of a band that can change, each on a scale where equal steps do about equally much.
const VALUES: usize = 3;

fn values(band: &FilterSpec) -> [f64; VALUES] {
    [band.frequency_hz.ln(), band.gain_db, band.q.ln()]
}

fn with_values(kind: FilterType, [hz, db, q]: [f64; VALUES]) -> FilterSpec {
    let q_range: (f64, f64) = match kind {
        FilterType::Peak => (0.1, 16.0),
        // a shelf with a higher Q overshoots
        _ => (0.2, 1.5),
    };
    FilterSpec {
        kind,
        slope: Slope::Db12,
        frequency_hz: hz.exp().clamp(RANGE_HZ.0 * 0.75, RANGE_HZ.1 * 1.25),
        gain_db: db.clamp(-30.0, 30.0),
        q: q.exp().clamp(q_range.0, q_range.1),
        ..FilterSpec::default()
    }
}

impl Problem {
    fn new(curve: &Curve) -> Self {
        let rate = curve.sample_rate.unwrap_or(USUAL_RATE);
        let (first, last) = (curve.points[0].0, curve.points[curve.points.len() - 1].0);
        let (low, high) = match curve.source {
            // a model goes on with its first and last gain
            Source::Model => RANGE_HZ,
            Source::Finished | Source::ImpulseResponse => {
                (first.max(RANGE_HZ.0), last.min(RANGE_HZ.1))
            }
        };
        let high = high.min(0.45 * rate);
        let count = ((high / low).log2() * PER_OCTAVE).ceil();
        let hz: Vec<f64> = (0..=count as usize)
            .map(|i| low * (high / low).powf(i as f64 / count))
            .collect();
        let target = hz.iter().map(|hz| gain_at(&curve.points, *hz)).collect();
        let is_compared = |p: &&(f64, f64)| (low..=high).contains(&p.0);
        let points = curve.points.iter().filter(is_compared).copied().collect();
        Self {
            rate,
            hz,
            target,
            points,
        }
    }

    fn gains(&self, band: &FilterSpec) -> Vec<f64> {
        let filter = design::<DirectForm>(&band.sanitized(), self.rate);
        self.hz
            .iter()
            .map(|hz| filter.response(TAU * hz / self.rate).db())
            .collect()
    }

    /// The curve without what the bands do.
    fn rest(&self, bands: &[FilterSpec]) -> Vec<f64> {
        let mut rest = self.target.clone();
        for band in bands {
            rest.iter_mut()
                .zip(self.gains(band))
                .for_each(|(r, g)| *r -= g);
        }
        rest
    }

    /// One set of bands after each band that was added.
    fn solve(&self, most: usize) -> Vec<Vec<FilterSpec>> {
        // the overall gain is a band, too, and the only one that needs no search
        let mean = self.target.iter().sum::<f64>() / self.target.len() as f64;
        let mut bands = Vec::new();
        if mean.abs() >= LEAST_FLAT_DB && most > 0 {
            bands.push(FilterSpec {
                kind: FilterType::FlatGain,
                gain_db: mean.clamp(-30.0, 30.0),
                ..FilterSpec::default()
            });
        }
        let mut all = Vec::new();
        if !bands.is_empty() {
            all.push(bands.clone());
        }
        while bands.len() < most && largest(&self.rest(&bands)) > GOOD_ENOUGH_DB {
            let rest = self.rest(&bands);
            let before = sum_of_squares(&rest);
            let added = self
                .candidates(&rest)
                .into_iter()
                .map(|c| {
                    let mut one = vec![c];
                    self.improve(&mut one, &rest, 12);
                    let left = rest.iter().zip(self.gains(&one[0])).map(|(r, g)| r - g);
                    (left.map(|x| x * x).sum::<f64>(), one[0])
                })
                .min_by(|a, b| a.0.total_cmp(&b.0));
            let Some((left, band)) = added else { break };
            if left >= before {
                break;
            }
            bands.push(band);
            self.improve(&mut bands, &self.target, 40);
            let useful = bands.iter().filter(|b| b.gain_db.abs() >= 0.01);
            all.push(useful.copied().collect());
        }
        all
    }

    /// Bands worth trying: bells at the highest bumps and deepest dips, and a shelf at each end.
    fn candidates(&self, rest: &[f64]) -> Vec<FilterSpec> {
        let n = rest.len();
        let mut bumps: Vec<usize> = (0..n)
            .filter(|i| {
                let level = rest[*i].abs();
                (*i == 0 || rest[i - 1].abs() <= level)
                    && (*i + 1 == n || rest[i + 1].abs() < level)
            })
            .collect();
        bumps.sort_by(|a, b| rest[*b].abs().total_cmp(&rest[*a].abs()));
        bumps.truncate(6);
        let mut all = Vec::new();
        for i in bumps {
            // as wide as the bump is at half its height
            let is_high = |j: &usize| rest[*j] * rest[i].signum() > 0.5 * rest[i].abs();
            let below = (0..i).rev().take_while(is_high).count();
            let above = (i + 1..n).take_while(is_high).count();
            let octaves = ((below + above + 1) as f64 / PER_OCTAVE).clamp(0.1, 6.0);
            let ratio = (octaves * 0.5).exp2();
            all.push(FilterSpec {
                kind: FilterType::Peak,
                frequency_hz: self.hz[i],
                gain_db: rest[i],
                q: 1.0 / (ratio - 1.0 / ratio),
                ..FilterSpec::default()
            });
        }
        let some = n / 12;
        for (kind, range, at) in [
            (FilterType::LowShelf, 0..some, n / 5),
            (FilterType::HighShelf, n - some..n, n - n / 5),
        ] {
            all.push(FilterSpec {
                kind,
                frequency_hz: self.hz[at],
                gain_db: rest[range].iter().sum::<f64>() / some as f64,
                q: FRAC_1_SQRT_2,
                ..FilterSpec::default()
            });
        }
        all
    }

    /// Moves the values of the bands until their sum is as close to `target` as it gets.
    fn improve(&self, bands: &mut [FilterSpec], target: &[f64], rounds: usize) {
        let n = target.len();
        let mut gains: Vec<Vec<f64>> = bands.iter().map(|b| self.gains(b)).collect();
        let rest_of = |gains: &[Vec<f64>]| -> Vec<f64> {
            let at = |i: usize| target[i] - gains.iter().map(|g| g[i]).sum::<f64>();
            (0..n).map(at).collect()
        };
        let effort = |bands: &[FilterSpec]| -> f64 {
            let one = |b: &FilterSpec| (EFFORT * b.gain_db).powi(2);
            bands.iter().map(one).sum()
        };
        let mut rest = rest_of(&gains);
        let mut cost = sum_of_squares(&rest) + effort(bands);
        let mut damping = 1e-2;
        for _ in 0..rounds {
            let size = bands.len() * VALUES;
            // the slope of every gain against every value
            let mut slopes: Vec<Vec<f64>> = Vec::with_capacity(size);
            for (band, now) in bands.iter().zip(&gains) {
                for v in 0..VALUES {
                    if band.kind == FilterType::FlatGain {
                        slopes.push(vec![if v == 1 { 1.0 } else { 0.0 }; n]);
                        continue;
                    }
                    const STEP: f64 = 1e-4;
                    let mut moved = values(band);
                    moved[v] += STEP;
                    let moved = self.gains(&with_values(band.kind, moved));
                    slopes.push(moved.iter().zip(now).map(|(a, b)| (a - b) / STEP).collect());
                }
            }
            let dot = |a: &[f64], b: &[f64]| -> f64 { a.iter().zip(b).map(|(a, b)| a * b).sum() };
            let mut matrix = vec![vec![0.0; size]; size];
            let mut wish = vec![0.0; size];
            for i in 0..size {
                for j in 0..=i {
                    matrix[i][j] = dot(&slopes[i], &slopes[j]);
                    matrix[j][i] = matrix[i][j];
                }
                wish[i] = dot(&slopes[i], &rest);
                if i % VALUES == 1 {
                    matrix[i][i] += EFFORT * EFFORT;
                    wish[i] -= EFFORT * EFFORT * bands[i / VALUES].gain_db;
                }
            }
            let mut is_better = false;
            for _ in 0..6 {
                let mut damped = matrix.clone();
                for i in 0..size {
                    damped[i][i] += damping * matrix[i][i] + 1e-9;
                }
                let Some(step) = solve(damped, &wish) else {
                    damping *= 10.0;
                    continue;
                };
                let next: Vec<FilterSpec> = bands
                    .iter()
                    .enumerate()
                    .map(|(b, band)| {
                        let now = values(band);
                        let moved = std::array::from_fn(|v| {
                            // no leap of more than an octave, 6 dB or half of Q at once
                            let most = [0.7, 6.0, 0.7][v];
                            now[v] + step[b * VALUES + v].clamp(-most, most)
                        });
                        with_values(band.kind, moved)
                    })
                    .collect();
                let next_gains: Vec<_> = next.iter().map(|b| self.gains(b)).collect();
                let next_rest = rest_of(&next_gains);
                let next_cost = sum_of_squares(&next_rest) + effort(&next);
                if next_cost < cost {
                    is_better = cost - next_cost > 1e-5 * cost;
                    bands.copy_from_slice(&next);
                    (gains, rest, cost) = (next_gains, next_rest, next_cost);
                    damping = (damping * 0.2).max(1e-9);
                    break;
                }
                damping *= 5.0;
            }
            if !is_better {
                break;
            }
        }
    }
}

/// The gain between two points is on a straight line over the logarithm of the frequency.
fn gain_at(points: &[(f64, f64)], hz: f64) -> f64 {
    let next = points.partition_point(|p| p.0 < hz);
    if next == 0 {
        return points[0].1;
    }
    let Some(&(hz_1, db_1)) = points.get(next) else {
        return points[points.len() - 1].1;
    };
    let (hz_0, db_0) = points[next - 1];
    db_0 + (db_1 - db_0) * (hz / hz_0).ln() / (hz_1 / hz_0).ln()
}

/// Solves a symmetric, positive system of equations, by Cholesky's method.
fn solve(mut a: Vec<Vec<f64>>, b: &[f64]) -> Option<Vec<f64>> {
    let n = b.len();
    for i in 0..n {
        for j in 0..=i {
            let sum: f64 = (0..j).map(|k| a[i][k] * a[j][k]).sum();
            let x = a[i][j] - sum;
            if i == j {
                if x <= 0.0 || !x.is_finite() {
                    return None;
                }
                a[i][i] = x.sqrt();
            } else {
                a[i][j] = x / a[j][j];
            }
        }
    }
    let mut x = b.to_vec();
    for i in 0..n {
        let sum: f64 = (0..i).map(|k| a[i][k] * x[k]).sum();
        x[i] = (x[i] - sum) / a[i][i];
    }
    for i in (0..n).rev() {
        let sum: f64 = (i + 1..n).map(|k| a[k][i] * x[k]).sum();
        x[i] = (x[i] - sum) / a[i][i];
    }
    Some(x)
}
