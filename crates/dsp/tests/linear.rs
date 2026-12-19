// SPDX-License-Identifier: AGPL-3.0-only
//! Linear phase: the curve of minimum phase, no turned phase, and the latency it says.

use std::f64::consts::TAU;
use tonal_alloy_design::{
    Cascade, DirectForm, FilterSpec, FilterType, Response, Slope, StateVariable, design,
};
use tonal_alloy_dsp::{
    Audition, BandState, ChannelMode, Dynamics, DynamicsState, Equalizer, LinearPhase,
    ParametricFilter, Smoothing, Threshold,
};

const FS: f64 = 48_000.0;
const HALF: usize = 4096;
const LATENCY: usize = LinearPhase::latency_of(HALF, FS);
type Eq = Equalizer<DirectForm>;

fn linear(half: usize) -> Option<Box<LinearPhase>> {
    Some(Box::new(LinearPhase::new(half, FS)))
}

fn plain() -> Eq {
    Eq::new(FS, Smoothing::default())
}

fn new() -> Eq {
    plain().with_linear_phase(linear(HALF))
}

fn bell(frequency_hz: f64, gain_db: f64) -> FilterSpec {
    FilterSpec {
        frequency_hz,
        gain_db,
        q: 1.0,
        ..FilterSpec::default()
    }
}

fn dynamics() -> Dynamics {
    Dynamics {
        state: DynamicsState::On,
        target_db: -12.0,
        threshold: Threshold::Manual(-30.0),
        attack_ms: 5.0,
        release_ms: 50.0,
        ..Dynamics::default()
    }
}

fn noise(seed: u64, n: usize) -> Vec<f64> {
    let mut s = seed;
    (0..n)
        .map(|i| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            let x = (s >> 11) as f64 / (1u64 << 52) as f64 - 1.0;
            x * if (i / 3000) % 2 == 0 { 0.5 } else { 0.02 }
        })
        .collect()
}

fn play(eq: &mut Eq, sound: &[Vec<f64>; 2], block: usize) -> [Vec<f64>; 2] {
    let [mut l, mut r] = sound.clone();
    for (l, r) in l.chunks_mut(block).zip(r.chunks_mut(block)) {
        eq.process(&mut [l, r]);
    }
    [l, r]
}

fn worst(a: &[f64], b: &[f64]) -> f64 {
    let pairs = a.iter().zip(b);
    pairs.fold(0.0, |m, (a, b)| m.max((a - b).abs()))
}

fn late(x: &[f64], by: usize) -> Vec<f64> {
    [&vec![0.0; by][..], &x[..x.len() - by]].concat()
}

/// What comes out for an impulse at the given levels, from a kernel's length before the latency to
/// one after it.
fn kernel(eq: &mut Eq, half: usize, left: f64, right: f64) -> [Vec<f64>; 2] {
    eq.settle();
    let latency = LinearPhase::latency_of(half, FS);
    // the first kernel needs a moment to be made
    let start = 2 * half;
    let mut sound = [
        vec![0.0; start + latency + half],
        vec![0.0; start + latency + half],
    ];
    (sound[0][start], sound[1][start]) = (left, right);
    let out = play(eq, &sound, 512);
    out.map(|x| x[start + latency - half..].to_vec())
}

/// The response at `w` of a kernel around its middle: real, if it is symmetric.
fn at(kernel: &[f64], w: f64) -> f64 {
    let half = kernel.len() / 2;
    let pairs = kernel.iter().enumerate();
    pairs
        .map(|(i, x)| x * (w * (i as f64 - half as f64)).cos())
        .sum()
}

fn magnitude(spec: &FilterSpec, w: f64) -> f64 {
    let cascade: Cascade<StateVariable> = design(spec, FS);
    cascade.response(w).norm_sqr().sqrt()
}

#[test]
fn every_type_has_the_same_curve_and_no_phase() {
    for kind in FilterType::ALL {
        for slope in [Slope::Db12, Slope::Db48] {
            let spec = FilterSpec {
                kind,
                slope,
                ..bell(700.0, 9.0)
            };
            let mut eq = new();
            eq.set_band(3, spec, BandState::On, ChannelMode::Stereo);
            let [k, r] = kernel(&mut eq, HALF, 1.0, 0.5);
            assert!(worst(&k, &r.iter().map(|x| 2.0 * x).collect::<Vec<_>>()) < 1e-14);
            for i in 1..HALF {
                assert!((k[HALF - i] - k[HALF + i]).abs() < 1e-14, "{spec:?}");
            }
            for hz in [30.0, 200.0, 600.0, 700.0, 900.0, 3000.0, 12_000.0, 23_000.0] {
                let w = TAU * hz / FS;
                let (got, want) = (at(&k, w).abs(), magnitude(&spec, w));
                // a null has a corner, which no kernel of limited length reaches. Measured: 5.9e-3
                // there, and 2.9e-4 at worst elsewhere, for the flat tilt at 30 Hz
                let is_null = kind == FilterType::Notch && hz == 700.0;
                let most = if is_null { 7e-3 } else { 5e-4 };
                assert!((got - want).abs() < most, "{spec:?} {hz}: {got} {want}");
            }
        }
    }
}

/// What README.md says about how low each length reaches.
#[test]
fn longer_kernels_reach_lower() {
    let off = |half: usize, spec: FilterSpec| {
        let mut eq = plain().with_linear_phase(linear(half));
        eq.set_band(0, spec, BandState::On, ChannelMode::Stereo);
        let [k, _] = kernel(&mut eq, half, 1.0, 0.0);
        (0..120).fold(0.0f64, |most, i| {
            let w = TAU * 20.0 * 1.04f64.powi(i) / FS;
            let db = 20.0 * (at(&k, w).abs() / magnitude(&spec, w)).log10();
            most.max(db.abs())
        })
    };
    for hz in [30.0, 50.0, 100.0, 200.0] {
        for q in [1.0, 4.0] {
            let spec = FilterSpec { q, ..bell(hz, 6.0) };
            let all = [2048, 4096, 8192, 16_384].map(|half| off(half, spec));
            println!("{hz:5} Hz, Q {q}: {all:.2?} dB");
            // a little ripple may be larger in the longer one once both are exact
            assert!(all.windows(2).all(|w| w[1] < w[0].max(0.01)), "{all:?}");
        }
    }
    assert!(off(4096, bell(50.0, 6.0)) < 0.05);
}

#[test]
fn every_channel_mode_has_its_part() {
    let specs = [300.0, 1000.0, 1200.0, 1500.0, 4000.0].map(|hz| bell(hz, 9.0));
    let mut eq = new();
    for (i, (spec, mode)) in specs.iter().zip(ChannelMode::ALL).enumerate() {
        // the band numbers must not decide
        eq.set_band(9 - i, *spec, BandState::On, mode);
    }
    let (a, b) = (0.8, -0.3);
    let [l, r] = kernel(&mut eq, HALF, a, b);
    for hz in [250.0, 1100.0, 5000.0] {
        let w = TAU * hz / FS;
        let [stereo, left, right, mid, side] = specs.map(|s| magnitude(&s, w));
        let (x, y) = (a * stereo * left, b * stereo * right);
        let (m, s) = (0.5 * (x + y) * mid, 0.5 * (x - y) * side);
        assert!((at(&l, w) - (m + s)).abs() < 1e-4);
        assert!((at(&r, w) - (m - s)).abs() < 1e-4);
    }
}

#[test]
fn without_bands_and_in_bypass_the_input_comes_later() {
    let sound = [noise(1, 40_000), noise(2, 40_000)];
    let mut eq = new();
    assert_eq!(eq.latency(), LATENCY);
    let out = play(&mut eq, &sound, 512);
    for c in 0..2 {
        // the first kernel is made while the first segment is heard
        assert!(worst(&out[c], &late(&sound[c], LATENCY)) < 1e-14);
    }
    eq.set_band(0, bell(300.0, 9.0), BandState::On, ChannelMode::Mid);
    eq.set_bypassed(true);
    eq.settle();
    let out = play(&mut eq, &sound, 512);
    assert!((0..2).all(|c| out[c] == late(&sound[c], LATENCY)));
}

/// Bands with dynamics are the same as without linear phase, only later.
#[test]
fn dynamic_bands_stay_as_they_are() {
    let sound = [noise(3, 60_000), noise(4, 60_000)];
    let set = |mut eq: Eq| {
        eq.set_band(0, bell(900.0, 6.0), BandState::On, ChannelMode::Stereo);
        eq.set_dynamics(0, dynamics());
        eq.settle();
        eq
    };
    let there = play(&mut set(new()), &sound, 512);
    let here = play(&mut set(plain()), &sound, 512);
    for c in 0..2 {
        assert!(worst(&there[c], &late(&here[c], LATENCY)) < 1e-13);
    }
}

/// The same with dynamic bands in linear phase, too.
fn new_dynamic() -> Eq {
    let mut eq = new();
    eq.set_linear_dynamics(true);
    eq
}

/// When the sound is steady, a dynamic band is a static one at the gain it has reached. That is not
/// quite the target, in either phase: the detector follows the wave.
#[test]
fn a_dynamic_band_has_the_curve_of_its_gain() {
    let tones = |gain: f64| -> Vec<f64> {
        (0..120_000)
            .map(|i| {
                let w = TAU * f64::from(i) / FS;
                let tones = [300.0, 1000.0, 2500.0].map(|hz| (w * hz).sin());
                gain * tones.iter().sum::<f64>()
            })
            .collect()
    };
    let set = |mut eq: Eq, gain_db: f64, mode, dynamics: Dynamics| {
        eq.set_band(4, bell(1000.0, gain_db), BandState::On, mode);
        eq.set_dynamics(4, dynamics);
        eq.settle();
        eq
    };
    for (level, most) in [(0.2, -17.8), (1e-4, 0.0)] {
        for mode in [ChannelMode::Stereo, ChannelMode::Side] {
            let sound = [tones(level), tones(-level)];
            // where minimum phase goes, on average over the last half second
            let mut minimum = set(plain(), 6.0, mode, dynamics());
            let mut sum = 0.0;
            for i in 0..120_000 {
                minimum.process(&mut [&mut [sound[0][i]], &mut [sound[1][i]]]);
                if i >= 96_000 {
                    sum += minimum.movement(4);
                }
            }
            let moved_db = sum / 24_000.0;
            assert!(moved_db <= most && moved_db > most - 0.2, "{moved_db}");
            let moved = play(&mut set(new_dynamic(), 6.0, mode, dynamics()), &sound, 512);
            let fixed = set(new(), 6.0 + moved_db, mode, Dynamics::default());
            let fixed = play(&mut { fixed }, &sound, 512);
            let peak = fixed[0].iter().fold(0.0f64, |m, x| m.max(x.abs()));
            let far = worst(&moved[0][110_000..], &fixed[0][110_000..]);
            println!(
                "{level} {mode:?}: {moved_db:.4} dB, off by {:e}",
                far / peak
            );
            // measured: 1.9e-4, or 0.002 dB. The detector follows the wave, and a segment is too
            // short to smooth that out completely
            assert!(far < 3e-4 * peak, "{level} {mode:?}: {far:e} of {peak}");
        }
    }
}

/// The gain of a band follows a sudden sound, but does not run ahead of it, and the kernels do not
/// ring before it either. Where the hit falls among the segments matters, so this takes the worst of
/// eight places.
#[test]
fn nothing_moves_before_a_hit() {
    let peak = |x: &[f64]| x.iter().fold(1e-12f64, |m, x| m.max(x.abs()));
    let kick = |t: f64| {
        let sweep = 55.0 * t + 4.0 * (1.0 - (-t / 0.03).exp());
        0.8 * (TAU * sweep).sin() * (-t / 0.09).exp()
    };
    let flat = FilterSpec {
        kind: FilterType::FlatGain,
        ..FilterSpec::default()
    };
    let settings = |target_db, attack_ms| Dynamics {
        target_db,
        attack_ms,
        knee_db: 3.0,
        filter: flat,
        ..dynamics()
    };
    for half in [2048, 4096, 8192] {
        let latency = LinearPhase::latency_of(half, FS);
        let run = |spec, dynamics, quiet: f64, first: usize, hit: &dyn Fn(f64) -> f64| {
            let mut eq = plain().with_linear_phase(linear(half));
            eq.set_linear_dynamics(true);
            eq.set_band(0, spec, BandState::On, ChannelMode::Stereo);
            eq.set_dynamics(0, dynamics);
            eq.settle();
            let mut sound: Vec<f64> = (0..first + 12_000 + latency)
                .map(|i| match i.checked_sub(first) {
                    None => quiet,
                    Some(i) => hit(i as f64 / FS),
                })
                .collect();
            for block in sound.chunks_mut(512) {
                eq.process(&mut [block]);
            }
            sound.split_off(latency)
        };
        let places = (0..8).map(|i| 24_000 + 137 * i);
        for (hz, q, target_db) in [(100.0, 4.0, 9.0), (100.0, 1.0, 9.0), (60.0, 1.0, -12.0)] {
            let spec = FilterSpec { q, ..bell(hz, 0.0) };
            let before = places.clone().map(|first| {
                let out = run(spec, settings(target_db, 5.0), 0.0, first, &kick);
                20.0 * (peak(&out[..first - 48]) / peak(&out)).log10()
            });
            let before = before.fold(f64::NEG_INFINITY, f64::max);
            println!("{half}, {hz} Hz, Q {q}: {before:.1} dB before the hit");
            // measured: -51 at worst, with the longest kernel. A static band is at -18 to -23
            assert!(before < -48.0, "{half} {hz} {q}: {before}");
        }
        // a gain shows its own movement in a constant that jumps
        let mut most = (0.0f64, 0);
        for first in places {
            let out = run(flat, settings(-12.0, 1.0), 1e-3, first, &|_| 0.5);
            let moved = |i: usize| {
                let input = if i < first { 1e-3 } else { 0.5 };
                (out[i] / input).log10() * 20.0 / -12.0
            };
            let done = (first..).find(|i| moved(*i) > 0.9).unwrap() - first;
            most = (most.0.max(moved(first)), most.1.max(done));
        }
        let (at_hit, done) = most;
        println!("{half}: {at_hit:.3} at the hit, 90 % after {done} samples");
        // measured: 0.04 and 0.95 of a segment
        let segment = (half / 8).max(512);
        assert!(at_hit < 0.06 && done < segment, "{half}: {at_hit} {done}");
    }
}

#[test]
fn bypassed_dynamics_hold_a_band_at_its_own_gain() {
    let sound = [noise(3, 40_000), noise(4, 40_000)];
    let set = |state| {
        let mut eq = new_dynamic();
        eq.set_band(0, bell(900.0, 6.0), BandState::On, ChannelMode::Stereo);
        eq.set_dynamics(
            0,
            Dynamics {
                state,
                ..dynamics()
            },
        );
        eq.settle();
        play(&mut eq, &sound, 512)
    };
    assert!(set(DynamicsState::Bypassed) == set(DynamicsState::Off));
    assert!(set(DynamicsState::On) != set(DynamicsState::Off));
}

type Change = (&'static str, fn(&mut Eq));
const CHANGES: [Change; 13] = [
    ("frequency", |eq| {
        eq.set_band(0, bell(400.0, 12.0), BandState::On, ChannelMode::Stereo);
    }),
    ("type", |eq| {
        let spec = FilterSpec {
            kind: FilterType::LowShelf,
            slope: Slope::Db48,
            ..bell(300.0, 12.0)
        };
        eq.set_band(0, spec, BandState::On, ChannelMode::Stereo);
    }),
    ("channels", |eq| {
        eq.set_band(0, bell(100.0, 12.0), BandState::On, ChannelMode::Side);
    }),
    ("dynamics on", |eq| eq.set_dynamics(0, dynamics())),
    ("delta of the dynamics", |eq| {
        eq.set_solo(Some(Audition::AllDynamics));
    }),
    ("delta of a dynamic band", |eq| {
        eq.set_solo(Some(Audition::Band(0)));
    }),
    ("dynamics off", |eq| {
        eq.set_dynamics(0, Dynamics::default());
    }),
    ("range", |eq| eq.set_solo(Some(Audition::Range(0)))),
    ("no solo", |eq| eq.set_solo(None)),
    ("gain scale", |eq| eq.set_gain_scale(-0.5)),
    ("longer", |eq| eq.set_linear_phase(linear(8192))),
    ("minimum phase", |eq| {
        assert!(eq.take_old_linear_phase().is_some());
        eq.set_linear_phase(None);
    }),
    ("linear phase", |eq| {
        assert!(eq.take_old_linear_phase().is_some());
        assert_eq!(eq.latency(), 0);
        eq.set_linear_phase(linear(1024));
    }),
];

#[test]
fn no_change_clicks() {
    check_clicks(new());
    check_clicks(new_dynamic());
}

fn check_clicks(mut eq: Eq) {
    const STEP: usize = 38_400;
    eq.set_band(0, bell(100.0, 12.0), BandState::On, ChannelMode::Stereo);
    eq.settle();
    let n = STEP * (CHANGES.len() + 1);
    let sine: Vec<f64> = (0..n)
        .map(|i| 0.2 * (TAU * 100.0 * i as f64 / FS).sin())
        .collect();
    let mut sound = [sine.clone(), sine.iter().map(|x| 0.3 * x).collect()];
    let [l, r] = &mut sound;
    for (i, (l, r)) in l.chunks_mut(STEP).zip(r.chunks_mut(STEP)).enumerate() {
        if i > 0 {
            CHANGES[i - 1].1(&mut eq);
        }
        eq.process(&mut [l, r]);
    }
    let high = FilterSpec {
        kind: FilterType::HighPass,
        slope: Slope::Db96,
        frequency_hz: 4000.0,
        ..FilterSpec::default()
    };
    let [l, r] = &mut sound;
    ParametricFilter::<DirectForm>::new(high, FS, Smoothing::default()).process(&mut [l, r]);
    for (i, (name, _)) in CHANGES.iter().enumerate() {
        let range = STEP * (i + 1)..STEP * (i + 2);
        let all = sound[0][range.clone()].iter().chain(&sound[1][range]);
        let db = 20.0 * all.fold(1e-20f64, |m, x| m.max(x.abs())).log10();
        println!("{name:26} {db:7.1} dBFS");
        assert!(db < -80.0, "{name}: {db} dBFS");
    }
}

#[test]
fn the_block_size_does_not_show() {
    const STEP: usize = 20_000;
    let render = |block: usize, is_linear: bool| {
        let mut eq = new();
        eq.set_linear_dynamics(is_linear);
        eq.set_band(0, bell(100.0, 12.0), BandState::On, ChannelMode::Stereo);
        eq.set_band(1, bell(2000.0, -6.0), BandState::On, ChannelMode::Mid);
        let n = STEP * CHANGES.len();
        let (mut l, mut r) = (noise(8, n), noise(9, n));
        for (i, (l, r)) in l.chunks_mut(STEP).zip(r.chunks_mut(STEP)).enumerate() {
            CHANGES[i].1(&mut eq);
            if i == 5 {
                // while a band is dynamic
                eq.set_linear_dynamics(!is_linear);
            }
            for (l, r) in l.chunks_mut(block).zip(r.chunks_mut(block)) {
                eq.process(&mut [l, r]);
            }
        }
        [l, r].concat()
    };
    for is_linear in [false, true] {
        let whole = render(STEP, is_linear);
        for block in [1, 61, 64, 4801] {
            assert!(render(block, is_linear) == whole, "block size {block}");
        }
    }
}

#[test]
fn the_deltas_add_up() {
    let sound = [noise(3, 60_000), noise(4, 60_000)];
    let hear = |what: Option<Audition>| {
        let mut eq = new();
        for (index, mode) in ChannelMode::ALL.into_iter().enumerate() {
            let spec = bell(200.0 * (index + 1) as f64, 5.0);
            eq.set_band(index, spec, BandState::On, mode);
        }
        eq.set_dynamics(2, dynamics());
        eq.set_solo(what);
        eq.settle();
        play(&mut eq, &sound, 700).concat()
    };
    let sum = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a + b).collect::<Vec<_>>();
    let input = sound.each_ref().map(|x| late(x, LATENCY)).concat();
    let output = hear(None);
    let all = hear(Some(Audition::All));
    assert!(worst(&sum(&input, &all), &output) < 1e-12);
    let (moving, fixed) = (
        hear(Some(Audition::AllDynamics)),
        hear(Some(Audition::AllStatic)),
    );
    assert!(worst(&sum(&moving, &fixed), &all) < 1e-12);
    assert!(moving.iter().any(|x| x.abs() > 0.02));
    // each band where it is: the dynamic one first, then the others by their channels
    let bands = (0..5).map(|band| hear(Some(Audition::Band(band))));
    let bands = bands.collect::<Vec<_>>();
    assert!(bands.iter().all(|b| b.iter().any(|x| x.abs() > 0.02)));
    let linear = [0, 1, 3, 4]
        .iter()
        .fold(vec![0.0; output.len()], |a, b| sum(&a, &bands[*b as usize]));
    // what is left is the dynamic band before the others
    let rest: Vec<f64> = all.iter().zip(&linear).map(|(a, b)| a - b).collect();
    assert!(worst(&rest, &bands[2]) < 1e-12);
}

/// With dynamic bands in linear phase, every band is where its channels put it, and each has a part
/// that moves and one that does not.
#[test]
fn the_deltas_of_dynamic_bands_add_up() {
    let sound = [noise(3, 60_000), noise(4, 60_000)];
    let hear = |what: Option<Audition>| {
        let mut eq = new_dynamic();
        for (index, mode) in ChannelMode::ALL.into_iter().enumerate() {
            let spec = bell(200.0 * (index + 1) as f64, 5.0);
            eq.set_band(index, spec, BandState::On, mode);
            if index % 2 == 0 {
                eq.set_dynamics(index, dynamics());
            }
        }
        eq.set_solo(what);
        eq.settle();
        play(&mut eq, &sound, 700).concat()
    };
    let sum = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a + b).collect::<Vec<_>>();
    let input = sound.each_ref().map(|x| late(x, LATENCY)).concat();
    let (output, all) = (hear(None), hear(Some(Audition::All)));
    assert!(worst(&sum(&input, &all), &output) < 1e-12);
    let (moving, fixed) = (
        hear(Some(Audition::AllDynamics)),
        hear(Some(Audition::AllStatic)),
    );
    assert!(worst(&sum(&moving, &fixed), &all) < 1e-12);
    assert!(moving.iter().any(|x| x.abs() > 0.02));
    let mut bands = vec![0.0; output.len()];
    for band in 0..5 {
        let whole = hear(Some(Audition::Band(band)));
        bands = sum(&bands, &whole);
        let fixed = hear(Some(Audition::BandStatic(band)));
        if band % 2 == 0 {
            let moving = hear(Some(Audition::BandDynamics(band)));
            assert!(moving.iter().any(|x| x.abs() > 0.02), "{band}");
            assert!(worst(&sum(&moving, &fixed), &whole) < 1e-12, "{band}");
        } else {
            assert!(worst(&fixed, &whole) < 1e-12, "{band}");
        }
    }
    assert!(worst(&bands, &all) < 1e-12);
}

#[test]
fn the_movement_is_reported_in_linear_phase() {
    let mut eq = new_dynamic();
    eq.set_band(0, bell(1000.0, 6.0), BandState::On, ChannelMode::Stereo);
    eq.set_dynamics(0, dynamics());
    eq.settle();
    let tone: Vec<f64> = (0..48_000)
        .map(|i| (TAU * 1000.0 * f64::from(i) / FS).sin())
        .collect();
    play(&mut eq, &[tone.clone(), tone], 512);
    assert!((eq.movement(0) + 18.0).abs() < 0.05, "{}", eq.movement(0));
    eq.set_band(0, bell(1000.0, 6.0), BandState::Off, ChannelMode::Stereo);
    eq.process(&mut [&mut [0.0; 64], &mut [0.0; 64]]);
    assert_eq!(eq.movement(0), 0.0);
}

#[test]
fn broken_input_is_survived() {
    let mut eq = new_dynamic();
    eq.set_band(0, bell(300.0, 6.0), BandState::On, ChannelMode::Stereo);
    eq.set_dynamics(0, dynamics());
    eq.settle();
    let mut bad = [vec![f64::NAN; 700], vec![f64::INFINITY; 700]];
    let [l, r] = &mut bad;
    eq.process(&mut [l, r]);
    let sound = [noise(1, 60_000), noise(2, 60_000)];
    let out = play(&mut eq, &sound, 512);
    let all = out[0][20_000..].iter().chain(&out[1][20_000..]);
    let peak = all.fold(0.0f64, |m, x| m.max(x.abs()));
    assert!(peak > 0.1 && peak < 2.0, "{peak}");
    assert!(out.iter().flatten().all(|x| x.is_finite()));
}
