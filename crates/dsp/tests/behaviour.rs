// SPDX-License-Identifier: AGPL-3.0-only
//! What the processing promises while it runs: no clicks, no block size in the result, no
//! blow-up, no clipping, no damage from bad input.

use std::f64::consts::{FRAC_1_SQRT_2, PI, TAU};
use tonal_alloy_design::{
    Complex, DirectForm, FilterSpec, FilterType, Realization, Response, Slope, StateVariable,
    design,
};
use tonal_alloy_dsp::{Band, BandState, ParametricFilter, Smoothing};

const FS: f64 = 48_000.0;

/// A small deterministic generator, so that a failure repeats.
struct Noise(u64);

impl Noise {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 52) as f64 - 1.0
    }

    fn block(&mut self, n: usize) -> Vec<f64> {
        (0..n).map(|_| self.next()).collect()
    }

    fn between(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * 0.5 * (self.next() + 1.0)
    }
}

fn spec(kind: FilterType, slope: Slope, frequency_hz: f64, gain_db: f64, q: f64) -> FilterSpec {
    FilterSpec {
        kind,
        slope,
        frequency_hz,
        gain_db,
        q,
        ..FilterSpec::default()
    }
}

fn on<R: Realization>(s: FilterSpec) -> Band<R> {
    let mut band = Band::new(s, FS, Smoothing::default());
    band.set_state(BandState::On);
    band
}

fn sine(hz: f64, n: usize) -> Vec<f64> {
    (0..n)
        .map(|i| 0.5 * (TAU * hz * i as f64 / FS).sin())
        .collect()
}

/// Peak above 4 kHz, in dBFS: where a 100 Hz sine has nothing and a click has plenty.
fn click_db(signal: &[f64], from: usize) -> f64 {
    let s = spec(
        FilterType::HighPass,
        Slope::Db96,
        4000.0,
        0.0,
        FRAC_1_SQRT_2,
    );
    let mut x = signal.to_vec();
    ParametricFilter::<StateVariable>::new(s, FS, Smoothing::default()).process(&mut [&mut x]);
    20.0 * x[from..]
        .iter()
        .fold(1e-20f64, |m, v| m.max(v.abs()))
        .log10()
}

#[test]
fn the_impulse_response_has_the_designed_spectrum() {
    fn check<R: Realization>() {
        for kind in FilterType::ALL {
            for slope in [Slope::Db12, Slope::Db48, Slope::Db96] {
                let s = spec(kind, slope, 3000.0, 9.0, 1.2).sanitized();
                let mut h = vec![0.0; 1 << 15];
                h[0] = 1.0;
                // a tilt reaches down to 2.5 Hz and rings accordingly long
                ParametricFilter::<R>::new(s, FS, Smoothing::default()).process(&mut [&mut h]);
                let expected = design::<R>(&s, FS);
                for hz in [200.0, 1000.0, 3000.0, 7000.0, 20_000.0] {
                    let w = TAU * hz / FS;
                    let measured = h.iter().enumerate().fold(Complex::default(), |a, (n, &x)| {
                        a + Complex::from_angle(-w * n as f64) * x
                    });
                    let want = expected.response(w);
                    let error = (measured - want).norm_sqr().sqrt();
                    let by = if kind == FilterType::FlatTilt {
                        1e-4
                    } else {
                        1e-9
                    };
                    assert!(error < by, "{s:?} at {hz}: {error:e}");
                }
            }
        }
    }
    check::<DirectForm>();
    check::<StateVariable>();
}

#[test]
fn the_block_size_does_not_show() {
    fn render(blocks: &[usize]) -> Vec<f64> {
        // changes at fixed samples, whatever the blocks between them
        let changes = [
            (0, spec(FilterType::Peak, Slope::Db12, 300.0, 9.0, 1.0)),
            (1000, spec(FilterType::Peak, Slope::Db12, 2500.0, -9.0, 4.0)),
            (
                1100,
                spec(FilterType::HighShelf, Slope::Db24, 2500.0, -9.0, 1.0),
            ),
            (
                1200,
                spec(FilterType::LowPass, Slope::Db48, 900.0, 0.0, 1.0),
            ),
            (
                3000,
                spec(FilterType::LowPass, Slope::Db48, 1800.0, 0.0, 0.5),
            ),
            (
                4000,
                spec(FilterType::LowPass, Slope::Db48, 1800.0, 0.0, 0.5),
            ),
        ];
        let mut band = on::<StateVariable>(changes[0].1);
        let mut noise = Noise(7);
        let (mut l, mut r) = (noise.block(6000), noise.block(6000));
        let mut at = 0;
        let mut sizes = blocks.iter().cycle();
        while at < l.len() {
            if let Some((_, s)) = changes.iter().find(|(when, _)| *when == at) {
                band.set_spec(*s);
            }
            if at == 4000 {
                band.set_state(BandState::Bypassed);
            }
            let next = changes
                .iter()
                .map(|(w, _)| *w)
                .find(|w| *w > at)
                .unwrap_or(l.len());
            let end = (at + sizes.next().unwrap()).min(next);
            band.process(&mut [&mut l[at..end], &mut r[at..end]]);
            at = end;
        }
        l.extend(r);
        l
    }
    let whole = render(&[6000]);
    for blocks in [&[1][..], &[64], &[17, 480, 3], &[1024]] {
        assert_eq!(render(blocks), whole, "{blocks:?}");
    }
}

#[test]
fn changes_do_not_click() {
    fn check<R: Realization>(structure: &str) {
        let peak = spec(FilterType::Peak, Slope::Db12, 100.0, 12.0, 1.0);
        let shelf = spec(
            FilterType::LowShelf,
            Slope::Db12,
            200.0,
            12.0,
            FRAC_1_SQRT_2,
        );
        type Change<R> = fn(&mut Band<R>);
        let pass = spec(FilterType::HighPass, Slope::Db48, 150.0, 0.0, FRAC_1_SQRT_2);
        let half = FilterSpec {
            strength: 0.5,
            ..pass
        };
        let cases: [(&str, FilterSpec, Change<R>); 11] = [
            ("type", peak, |b| {
                b.set_spec(spec(FilterType::LowShelf, Slope::Db12, 100.0, 12.0, 1.0));
            }),
            ("slope", shelf, |b| {
                b.set_spec(FilterSpec {
                    slope: Slope::Db24,
                    ..b.spec()
                });
            }),
            (
                "gain",
                FilterSpec {
                    gain_db: 0.0,
                    ..peak
                },
                |b| {
                    b.set_spec(FilterSpec {
                        gain_db: 12.0,
                        ..b.spec()
                    });
                },
            ),
            ("frequency", peak, |b| {
                b.set_spec(FilterSpec {
                    frequency_hz: 1000.0,
                    ..b.spec()
                });
            }),
            (
                "q",
                FilterSpec {
                    frequency_hz: 150.0,
                    q: 0.5,
                    ..peak
                },
                |b| {
                    b.set_spec(FilterSpec { q: 8.0, ..b.spec() });
                },
            ),
            ("strength", half, |b| {
                b.set_spec(FilterSpec {
                    strength: 0.2,
                    ..b.spec()
                });
            }),
            ("to partial", pass, |b| {
                b.set_spec(FilterSpec {
                    strength: 0.9,
                    ..b.spec()
                });
            }),
            ("to full", half, |b| {
                b.set_spec(FilterSpec {
                    strength: 1.0,
                    ..b.spec()
                });
            }),
            ("partial f", half, |b| {
                b.set_spec(FilterSpec {
                    frequency_hz: 60.0,
                    ..b.spec()
                });
            }),
            ("bypass", peak, |b| b.set_state(BandState::Bypassed)),
            ("off", peak, |b| b.set_state(BandState::Off)),
        ];
        for (name, from, change) in cases {
            let mut band = on::<R>(from);
            let mut x = sine(100.0, 19_200);
            let (before, after) = x.split_at_mut(9600);
            band.process(&mut [before]);
            change(&mut band);
            band.process(&mut [after]);
            let db = click_db(&x, 9500);
            println!("{structure:15} {name:10} {db:7.1} dBFS");
            assert!(db < -80.0, "{structure} {name}: {db} dBFS");
        }
    }
    check::<StateVariable>("state variable");
    check::<DirectForm>("direct");
}

#[test]
fn bypass_returns_the_input_exactly() {
    let mut band = on::<StateVariable>(spec(FilterType::Peak, Slope::Db48, 1000.0, 20.0, 1.0));
    band.set_state(BandState::Bypassed);
    let mut noise = Noise(3);
    band.process(&mut [&mut noise.block(4800)]);
    let input = noise.block(1000);
    let mut x = input.clone();
    band.process(&mut [&mut x]);
    assert_eq!(x, input);
}

#[test]
fn leaving_bypass_has_no_onset() {
    // a 20 Hz high pass needs a long time to settle; bypassed, it already has
    let s = spec(FilterType::HighPass, Slope::Db24, 20.0, 0.0, FRAC_1_SQRT_2);
    let mut always = on::<StateVariable>(s);
    let mut toggled = on::<StateVariable>(s);
    let mut noise = Noise(11);
    for state in [BandState::On, BandState::Bypassed, BandState::On] {
        toggled.set_state(state);
        let (mut a, mut b) = (noise.block(4800), vec![0.0; 4800]);
        b.copy_from_slice(&a);
        always.process(&mut [&mut a]);
        toggled.process(&mut [&mut b]);
        if state == BandState::On {
            assert_eq!(a[4000..], b[4000..]);
        }
    }
}

#[test]
fn rapid_automation_stays_bounded() {
    fn check<R: Realization>(structure: &str) {
        for kind in FilterType::ALL {
            let mut noise = Noise(0x5EED);
            let mut band = on::<R>(spec(kind, Slope::Db24, 1000.0, 0.0, 1.0));
            let mut peak = 0.0f64;
            for _ in 0..3000 {
                let mut s = spec(
                    kind,
                    Slope::Db24,
                    noise.between(10f64.ln(), 24_000f64.ln()).exp(),
                    noise.between(-30.0, 30.0),
                    noise.between(0.1f64.ln(), 10f64.ln()).exp(),
                );
                if noise.next() > 0.9 {
                    s.slope = Slope::Db48;
                }
                // full strength now and then
                s.strength = noise.between(0.0, 1.3).min(1.0);
                band.set_spec(s);
                let mut x = noise.block(16);
                band.process(&mut [&mut x]);
                peak = x.iter().fold(peak, |m, v| m.max(v.abs()));
            }
            println!("{structure:15} {kind:?}: {:.1} dBFS", 20.0 * peak.log10());
            // full-scale noise at up to +30 dB and Q 10, changed every third of a millisecond
            assert!(
                peak.is_finite() && peak < 1000.0,
                "{structure} {kind:?}: {peak}"
            );
        }
    }
    check::<StateVariable>("state variable");
    check::<DirectForm>("direct");
}

#[test]
fn levels_above_full_scale_survive() {
    let mut up = on::<StateVariable>(spec(FilterType::FlatGain, Slope::Db12, 1000.0, 30.0, 1.0));
    let mut down = on::<StateVariable>(spec(FilterType::FlatGain, Slope::Db12, 1000.0, -30.0, 1.0));
    up.process(&mut [&mut vec![0.0; 1000]]);
    down.process(&mut [&mut vec![0.0; 1000]]);
    let input = sine(997.0, 4800);
    let mut x = input.clone();
    up.process(&mut [&mut x]);
    assert!(x.iter().any(|v| v.abs() > 15.0));
    down.process(&mut [&mut x]);
    assert!(x.iter().zip(&input).all(|(a, b)| (a - b).abs() < 1e-12));
}

#[test]
fn bad_input_does_not_outlive_itself() {
    fn check<R: Realization>() {
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, f64::MAX] {
            for kind in FilterType::ALL {
                let mut band = on::<R>(spec(kind, Slope::Db48, 500.0, 12.0, 2.0));
                let mut x = Noise(5).block(9600);
                x[4801] = bad;
                for block in x.chunks_mut(480) {
                    band.process(&mut [block]);
                }
                assert!(x[4864..].iter().all(|v| v.is_finite()), "{kind:?} {bad}");
                let after = x[5400..].iter().fold(0.0f64, |m, v| m.max(v.abs()));
                assert!(after < 1000.0, "{kind:?} {bad}: {after}");
            }
        }
    }
    check::<StateVariable>();
    check::<DirectForm>();
}

#[test]
fn silence_decays_to_zero_without_denormals() {
    let mut band = on::<DirectForm>(spec(FilterType::LowPass, Slope::Db48, 50.0, 0.0, 5.0));
    band.process(&mut [&mut Noise(9).block(4800)]);
    let mut x = vec![0.0; 48_000 * 20];
    band.process(&mut [&mut x]);
    assert!(x.iter().all(|v| *v == 0.0 || v.is_normal()));
    assert_eq!(x.last(), Some(&0.0));
}

#[test]
fn an_hour_of_noise_does_not_drift() {
    // the sharpest low filter there is, where rounding errors live longest
    let s = spec(FilterType::Peak, Slope::Db12, 10.0, 30.0, 25.0);
    let mut filter = ParametricFilter::<StateVariable>::new(s, FS, Smoothing::default());
    let mut noise = Noise(21);
    let mut peaks = Vec::new();
    for _ in 0..60 {
        let mut x = noise.block(48_000 * 60);
        filter.process(&mut [&mut x]);
        peaks.push(x.iter().fold(0.0f64, |m, v| m.max(v.abs())));
    }
    let (first, last) = (peaks[1], peaks[59]);
    assert!(
        last < 4.0 * first && peaks.iter().all(|p| p.is_finite()),
        "{peaks:?}"
    );
}

#[test]
fn stereo_channels_are_independent() {
    let s = spec(FilterType::Peak, Slope::Db24, PI * 300.0, 9.0, 2.0);
    let mut noise = Noise(2);
    let (l, r) = (noise.block(2000), noise.block(2000));
    let (mut a, mut b) = (l.clone(), r.clone());
    on::<DirectForm>(s).process(&mut [&mut a, &mut b]);
    for (mono, stereo) in [(l, a), (r, b)] {
        let mut x = mono;
        on::<DirectForm>(s).process(&mut [&mut x]);
        assert_eq!(x, stereo);
    }
}
