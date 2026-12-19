// SPDX-License-Identifier: AGPL-3.0-only
//! Many bands, channel routing and the controls after them.

use std::f64::consts::{FRAC_1_SQRT_2, TAU};
use tonal_alloy_design::{
    Cascade, Complex, DirectForm, FilterSpec, FilterType, Response, Slope, design, design_parallel,
};
use tonal_alloy_dsp::{BAND_COUNT, BandState, ChannelMode, Equalizer, ParametricFilter, Smoothing};

const FS: f64 = 48_000.0;
type Eq = Equalizer<DirectForm>;

fn new() -> Eq {
    Eq::new(FS, Smoothing::default())
}

fn bell(frequency_hz: f64, gain_db: f64) -> FilterSpec {
    FilterSpec {
        frequency_hz,
        gain_db,
        q: 1.0,
        ..FilterSpec::default()
    }
}

/// Lets every fade end.
fn warm_up(eq: &mut Eq) {
    eq.process(&mut [&mut [0.0; 9600], &mut [0.0; 9600]]);
}

fn noise(seed: u64, n: usize) -> Vec<f64> {
    let mut s = seed;
    (0..n)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s >> 11) as f64 / (1u64 << 52) as f64 - 1.0
        })
        .collect()
}

fn response(of: &FilterSpec, w: f64) -> Complex {
    let cascade: Cascade<DirectForm> = design(of, FS);
    cascade.response(w)
}

/// The spectrum at `w` of what comes out on each side for an impulse at the given levels.
fn measure(eq: &mut Eq, left: f64, right: f64, w: f64) -> [Complex; 2] {
    let (mut l, mut r) = (vec![0.0; 1 << 15], vec![0.0; 1 << 15]);
    (l[0], r[0]) = (left, right);
    eq.process(&mut [&mut l, &mut r]);
    [l, r].map(|x| {
        x.iter().enumerate().fold(Complex::default(), |a, (n, &x)| {
            a + Complex::from_angle(-w * n as f64) * x
        })
    })
}

fn near(a: Complex, b: Complex) {
    assert!((a - b).norm_sqr().sqrt() < 1e-9, "{a:?} {b:?}");
}

#[test]
fn all_bands_multiply_up() {
    let mut eq = new();
    let specs: Vec<_> = (0..BAND_COUNT)
        .map(|i| {
            bell(
                60.0 * 1.25f64.powi(i as i32),
                if i % 2 == 0 { 4.0 } else { -3.0 },
            )
        })
        .collect();
    for (i, s) in specs.iter().enumerate() {
        eq.set_band(i, *s, BandState::On, ChannelMode::Stereo);
    }
    warm_up(&mut eq);
    let w = TAU * 900.0 / FS;
    let want = specs
        .iter()
        .fold(Complex::real(1.0), |h, s| h * response(s, w));
    let [l, r] = measure(&mut eq, 1.0, 0.5, w);
    near(l, want);
    near(r, want * 0.5);
}

#[test]
fn every_channel_mode_hears_its_own_part() {
    let spec = bell(1000.0, 9.0);
    let w = TAU * 1300.0 / FS;
    let h = response(&spec, w);
    let one = Complex::real(1.0);
    let (a, b) = (0.8, -0.3);
    let (m, s) = ((a + b) / 2.0, (a - b) / 2.0);
    for (mode, want) in [
        (ChannelMode::Stereo, [h * a, h * b]),
        (ChannelMode::Left, [h * a, one * b]),
        (ChannelMode::Right, [one * a, h * b]),
        (ChannelMode::Mid, [h * m + one * s, h * m - one * s]),
        (ChannelMode::Side, [one * m + h * s, one * m - h * s]),
    ] {
        let mut eq = new();
        eq.set_band(5, spec, BandState::On, mode);
        warm_up(&mut eq);
        let got = measure(&mut eq, a, b, w);
        near(got[0], want[0]);
        near(got[1], want[1]);
    }
}

/// What a filter in parallel form adds to its input.
fn added(of: &FilterSpec, w: f64) -> Complex {
    let cascade: Cascade<DirectForm> = design_parallel(of, FS);
    cascade.response(w) * (10f64.powf(of.gain_db / 20.0) - 1.0)
}

#[test]
fn gentle_bands_add_up_in_parallel_form_and_the_others_follow() {
    let shelf = |kind, hz, db| FilterSpec {
        kind,
        ..bell(hz, db)
    };
    let gentle = [
        bell(400.0, 9.0),
        FilterSpec {
            slope: Slope::Db24,
            ..bell(900.0, -12.0)
        },
        shelf(FilterType::LowShelf, 200.0, 6.0),
        FilterSpec {
            slope: Slope::Db6,
            ..shelf(FilterType::HighShelf, 3000.0, -5.0)
        },
    ];
    let others = [
        FilterSpec {
            slope: Slope::Db36,
            ..bell(700.0, 8.0)
        },
        shelf(FilterType::HighPass, 300.0, 0.0),
    ];
    let mut eq = new();
    eq.set_parallel(true);
    // the band numbers must not decide
    for (i, spec) in others.iter().chain(&gentle).enumerate() {
        eq.set_band(i, *spec, BandState::On, ChannelMode::Stereo);
    }
    warm_up(&mut eq);
    for hz in [100.0, 500.0, 800.0, 5000.0] {
        let w = TAU * hz / FS;
        let sum = gentle
            .iter()
            .fold(Complex::real(1.0), |h, s| h + added(s, w));
        let want = others.iter().fold(sum, |h, s| h * response(s, w));
        let [l, r] = measure(&mut eq, 1.0, 0.5, w);
        near(l, want);
        near(r, want * 0.5);
        warm_up(&mut eq);
    }
}

#[test]
fn every_channel_mode_hears_its_own_part_in_parallel_form() {
    let w = TAU * 1300.0 / FS;
    // every band hears the input and not what the one before it made of it
    let specs = [300.0, 1000.0, 1200.0, 1500.0, 4000.0].map(|hz| bell(hz, 9.0));
    let [stereo, left, right, mid, side] = specs.map(|s| added(&s, w));
    let mut eq = new();
    eq.set_parallel(true);
    for (i, (spec, mode)) in specs.into_iter().zip(ChannelMode::ALL).enumerate() {
        eq.set_band(i, spec, BandState::On, mode);
    }
    warm_up(&mut eq);
    let (a, b) = (0.8, -0.3);
    let (m, s) = ((a + b) / 2.0, (a - b) / 2.0);
    let one = Complex::real(1.0);
    let [l, r] = measure(&mut eq, a, b, w);
    near(l, (one + stereo + left) * a + mid * m + side * s);
    near(r, (one + stereo + right) * b + mid * m - side * s);
}

#[test]
fn bands_that_are_bypassed_or_flat_add_nothing_in_parallel_form() {
    let input = [noise(1, 5000), noise(2, 5000)];
    for (state, gain_db) in [
        (BandState::Bypassed, 9.0),
        (BandState::Off, 9.0),
        (BandState::On, 0.0),
    ] {
        let mut eq = new();
        eq.set_parallel(true);
        eq.set_band(0, bell(300.0, gain_db), state, ChannelMode::Stereo);
        eq.set_band(1, bell(700.0, gain_db), state, ChannelMode::Left);
        warm_up(&mut eq);
        let [mut l, mut r] = input.clone();
        eq.process(&mut [&mut l, &mut r]);
        assert_eq!([l, r], input, "{state:?}");
    }
}

#[test]
fn left_and_right_come_before_mid_and_side() {
    let (x, y) = (bell(500.0, 12.0), bell(700.0, -9.0));
    let w = TAU * 600.0 / FS;
    let (hx, hy) = (response(&x, w), response(&y, w));
    let mut eq = new();
    // the band numbers must not decide
    eq.set_band(0, y, BandState::On, ChannelMode::Mid);
    eq.set_band(1, x, BandState::On, ChannelMode::Left);
    warm_up(&mut eq);
    let [l, r] = measure(&mut eq, 1.0, 0.0, w);
    near(l, (hx * hy + hx) * 0.5);
    near(r, (hx * hy - hx) * 0.5);
}

#[test]
fn the_same_filter_on_both_halves_is_the_stereo_filter() {
    let spec = FilterSpec {
        kind: FilterType::HighPass,
        slope: Slope::Db48,
        q: FRAC_1_SQRT_2,
        ..bell(200.0, 0.0)
    };
    let input = [noise(3, 8000), noise(4, 8000)];
    let render = |modes: &[ChannelMode]| {
        let mut eq = new();
        for (i, mode) in modes.iter().enumerate() {
            eq.set_band(i, spec, BandState::On, *mode);
        }
        warm_up(&mut eq);
        let [mut l, mut r] = input.clone();
        eq.process(&mut [&mut l, &mut r]);
        [l, r].concat()
    };
    let stereo = render(&[ChannelMode::Stereo]);
    for pair in [
        [ChannelMode::Left, ChannelMode::Right],
        [ChannelMode::Mid, ChannelMode::Side],
    ] {
        let split = render(&pair);
        let worst = stereo
            .iter()
            .zip(&split)
            .fold(0.0f64, |m, (a, b)| m.max((a - b).abs()));
        assert!(worst < 1e-12, "{pair:?}: {worst:e}");
    }
}

#[test]
fn gain_scale_output_gain_and_polarity_do_what_they_say() {
    let w = TAU * 1000.0 / FS;
    for (scale, effective) in [(0.5, 5.0), (0.0, 0.0), (-1.0, -10.0), (4.0, 30.0)] {
        let mut eq = new();
        eq.set_band(0, bell(1000.0, 10.0), BandState::On, ChannelMode::Stereo);
        eq.set_gain_scale(scale);
        eq.set_output_gain(-6.0);
        eq.set_inverted(true);
        warm_up(&mut eq);
        let want = response(&bell(1000.0, effective), w) * -(10f64.powf(-6.0 / 20.0));
        near(measure(&mut eq, 1.0, 0.0, w)[0], want);
    }
}

#[test]
fn only_the_chosen_channels_come_out() {
    let w = TAU * 1000.0 / FS;
    let (left, right) = (0.75, -0.25);
    for (mode, want) in [
        (ChannelMode::Stereo, [left, right]),
        (ChannelMode::Left, [left, 0.0]),
        (ChannelMode::Right, [0.0, right]),
        (ChannelMode::Mid, [0.25, 0.25]),
        (ChannelMode::Side, [0.5, -0.5]),
    ] {
        let mut eq = new();
        eq.set_band(0, bell(1000.0, 10.0), BandState::On, ChannelMode::Stereo);
        eq.set_output_channels(mode);
        warm_up(&mut eq);
        let got = measure(&mut eq, left, right, w);
        for (got, want) in got.into_iter().zip(want) {
            near(got, response(&bell(1000.0, 10.0), w) * want);
        }
        // the bypass lets everything through, and a mono signal has no parts
        let input = noise(5, 500);
        let mut mono = input.clone();
        let mut plain = new();
        plain.set_output_channels(mode);
        plain.settle();
        plain.process(&mut [&mut mono]);
        assert_eq!(mono, input);
        eq.set_bypassed(true);
        eq.settle();
        let (mut l, mut r) = (input.clone(), noise(6, 500));
        eq.process(&mut [&mut l, &mut r]);
        assert_eq!((l, r), (input, noise(6, 500)));
    }
}

#[test]
fn doing_nothing_changes_no_bit() {
    let input = [noise(1, 5000), noise(2, 5000)];
    for bypassed in [false, true] {
        let mut eq = new();
        if bypassed {
            eq.set_band(0, bell(300.0, 20.0), BandState::On, ChannelMode::Mid);
            eq.set_output_gain(12.0);
            eq.set_inverted(true);
            eq.set_bypassed(true);
        }
        warm_up(&mut eq);
        let [mut l, mut r] = input.clone();
        eq.process(&mut [&mut l, &mut r]);
        assert_eq!([l, r], input);
    }
}

#[test]
fn a_mono_signal_passes_every_band() {
    let spec = bell(1000.0, 6.0);
    let mut eq = new();
    eq.set_band(0, spec, BandState::On, ChannelMode::Side);
    eq.process(&mut [&mut [0.0; 9600]]);
    let mut x = vec![0.0; 1 << 15];
    x[0] = 1.0;
    eq.process(&mut [&mut x]);
    let w = TAU * 1000.0 / FS;
    let got = x.iter().enumerate().fold(Complex::default(), |a, (n, &x)| {
        a + Complex::from_angle(-w * n as f64) * x
    });
    near(got, response(&spec, w));
}

#[test]
fn a_settled_equalizer_is_right_from_the_first_sample() {
    let setup = |eq: &mut Eq| {
        eq.set_band(0, bell(700.0, 9.0), BandState::On, ChannelMode::Side);
        eq.set_gain_scale(0.5);
        eq.set_output_gain(-3.0);
        eq.set_inverted(true);
    };
    let input = [noise(5, 4000), noise(6, 4000)];
    let [mut waited, mut settled] = [new(), new()];
    setup(&mut waited);
    warm_up(&mut waited);
    setup(&mut settled);
    settled.settle();
    let [a, b] = [waited, settled].map(|mut eq| {
        let [mut l, mut r] = input.clone();
        eq.process(&mut [&mut l, &mut r]);
        [l, r]
    });
    assert!(a == b);
}

type Change = fn(&mut Eq);

const CHANGES: [(&str, Change); 10] = [
    ("channel mode", |eq| {
        eq.set_band(0, bell(100.0, 12.0), BandState::On, ChannelMode::Side);
    }),
    ("bypass", |eq| eq.set_bypassed(true)),
    ("polarity", |eq| eq.set_inverted(true)),
    ("output gain", |eq| eq.set_output_gain(-30.0)),
    ("gain scale", |eq| eq.set_gain_scale(-1.0)),
    ("band off", |eq| {
        eq.set_band(0, bell(100.0, 12.0), BandState::Off, ChannelMode::Stereo);
    }),
    ("only side", |eq| eq.set_output_channels(ChannelMode::Side)),
    ("parallel form", |eq| eq.set_parallel(true)),
    ("series", |eq| eq.set_parallel(false)),
    ("steeper", |eq| {
        let steep = FilterSpec {
            slope: Slope::Db48,
            ..bell(100.0, 12.0)
        };
        eq.set_band(0, steep, BandState::On, ChannelMode::Stereo);
    }),
];

#[test]
fn changes_do_not_click() {
    for (is_parallel, (name, change)) in [false, true]
        .into_iter()
        .flat_map(|p| CHANGES.map(|c| (p, c)))
    {
        let mut eq = new();
        eq.set_parallel(is_parallel);
        eq.set_band(0, bell(100.0, 12.0), BandState::On, ChannelMode::Stereo);
        let mut l: Vec<f64> = (0..19_200)
            .map(|i| 0.5 * (TAU * 100.0 * f64::from(i) / FS).sin())
            .collect();
        let mut r: Vec<f64> = l.iter().map(|x| 0.3 * x).collect();
        let (la, lb) = l.split_at_mut(9600);
        let (ra, rb) = r.split_at_mut(9600);
        eq.process(&mut [la, ra]);
        change(&mut eq);
        eq.process(&mut [lb, rb]);
        let high = FilterSpec {
            kind: FilterType::HighPass,
            slope: Slope::Db96,
            frequency_hz: 4000.0,
            ..FilterSpec::default()
        };
        ParametricFilter::<DirectForm>::new(high, FS, Smoothing::default())
            .process(&mut [&mut l, &mut r]);
        let peak = l[9500..]
            .iter()
            .chain(&r[9500..])
            .fold(1e-20f64, |m, v| m.max(v.abs()));
        let db = 20.0 * peak.log10();
        println!("{name:14} {is_parallel:5} {db:7.1} dBFS");
        assert!(db < -80.0, "{name}, parallel {is_parallel}: {db} dBFS");
    }
}

#[test]
fn the_block_size_does_not_show() {
    let render = |block: usize, is_parallel: bool| {
        let mut eq = new();
        eq.set_parallel(is_parallel);
        eq.set_band(0, bell(100.0, 12.0), BandState::On, ChannelMode::Stereo);
        eq.set_band(1, bell(3000.0, -6.0), BandState::On, ChannelMode::Mid);
        let (mut l, mut r) = (noise(8, 15_000), noise(9, 15_000));
        for (i, start) in (0..15_000).step_by(1500).enumerate() {
            if let Some((_, change)) = CHANGES.get(i) {
                change(&mut eq);
            }
            let (l, r) = (&mut l[start..start + 1500], &mut r[start..start + 1500]);
            for (l, r) in l.chunks_mut(block).zip(r.chunks_mut(block)) {
                eq.process(&mut [l, r]);
            }
        }
        [l, r].concat()
    };
    for is_parallel in [false, true] {
        let whole = render(1500, is_parallel);
        for block in [1, 7, 64, 481] {
            assert!(render(block, is_parallel) == whole, "block size {block}");
        }
    }
}
