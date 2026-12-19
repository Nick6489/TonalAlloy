// SPDX-License-Identifier: AGPL-3.0-only
//! Spectral dynamics: they find what stands out, move it by what it is too loud, stay inside the
//! range of the band, and leave everything else alone.

use std::f64::consts::TAU;
use tonal_alloy_design::{DirectForm, FilterSpec, FilterType, Slope};
use tonal_alloy_dsp::{
    Audition, BandState, ChannelMode, Dynamics, DynamicsState, Equalizer, LinearPhase, Link,
    ParametricFilter, Smoothing, Spectral,
};

const FS: f64 = 48_000.0;
type Eq = Equalizer<DirectForm>;

fn new(half: usize) -> Eq {
    let mut eq = Eq::new(FS, Smoothing::default())
        .with_linear_phase(Some(Box::new(LinearPhase::new(half, FS))));
    eq.set_phase_linear(false);
    eq
}

fn spec(kind: FilterType, frequency_hz: f64, gain_db: f64, q: f64) -> FilterSpec {
    FilterSpec {
        kind,
        slope: Slope::Db12,
        frequency_hz,
        gain_db,
        q,
        strength: 1.0,
    }
}

fn spectral(target_db: f64, threshold_db: f64) -> Dynamics {
    Dynamics {
        state: DynamicsState::On,
        target_db,
        attack_ms: 100.0,
        release_ms: 300.0,
        spectral: Some(Spectral {
            threshold_db,
            width_octaves: 0.2,
        }),
        ..Dynamics::default()
    }
}

fn filtered(mut sound: Vec<f64>, by: FilterSpec) -> Vec<f64> {
    ParametricFilter::<DirectForm>::new(by, FS, Smoothing::default()).process(&mut [&mut sound]);
    sound
}

fn pink(seed: u64, n: usize) -> Vec<f64> {
    let mut s = seed;
    let white = (0..n)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            ((s >> 11) as f64 / (1u64 << 52) as f64 - 1.0) * 0.1
        })
        .collect();
    filtered(white, spec(FilterType::FlatTilt, 1000.0, -12.0, 1.0))
}

/// The sound after the equalizer, without its latency.
fn play(eq: &mut Eq, sound: &[f64]) -> Vec<f64> {
    let latency = eq.latency();
    let mut all = [sound, &vec![0.0; latency]].concat();
    all.chunks_mut(512).for_each(|b| eq.process(&mut [b]));
    all.split_off(latency)
}

/// The level in a sixth of an octave around a frequency, in dB, after the first second.
fn level(sound: &[f64], hz: f64) -> f64 {
    let mut band = spec(FilterType::BandPass, hz, 0.0, 8.65);
    band.slope = Slope::Db48;
    let heard = filtered(sound.to_vec(), band);
    let power: f64 = heard[48_000..].iter().map(|x| x * x).sum();
    10.0 * power.log10()
}

fn one(half: usize, band: FilterSpec, dynamics: Dynamics) -> Eq {
    let mut eq = new(half);
    eq.set_band(0, band, BandState::On, ChannelMode::Stereo);
    eq.set_dynamics(0, dynamics);
    eq.settle();
    eq
}

#[test]
fn a_resonance_is_turned_down_by_what_it_is_too_loud() {
    let clean = pink(3, 480_000);
    let everything = spec(FilterType::FlatGain, 1000.0, 0.0, 1.0);
    let mut failed = false;
    for half in [2048, 4096, 8192] {
        for (hz, db) in [
            (60.0, 12.0),
            (150.0, 12.0),
            (400.0, 12.0),
            (1000.0, 8.0),
            (6000.0, 15.0),
        ] {
            let sound = filtered(clean.clone(), spec(FilterType::Peak, hz, db, 6.0));
            let out = play(&mut one(half, everything, spectral(-18.0, 3.0)), &sound);
            let louder = level(&sound, hz) - level(&clean, hz);
            let cut = level(&out, hz) - level(&sound, hz);
            let aside = [hz / 3.0, hz * 2.5].map(|f| level(&out, f) - level(&sound, f));
            println!(
                "{half}, {hz} Hz {louder:.1} dB louder: {cut:.1} dB, beside it {aside:.2?} dB"
            );
            // all but the threshold would be ideal
            let part = -cut / (louder - 3.0);
            let least = if hz < 100.0 { LOW } else { HIGH };
            failed |= part < least || part > 1.0 || aside.iter().any(|x| x.abs() > 0.5);
        }
    }
    assert!(!failed);
}

/// How much of it has to be gone at 60 Hz, and above 100 Hz. Measured: 0.46 and 0.59 at least. A
/// resonance is narrower than what can be told apart in the bass, and its slopes count as sound
/// that does not stand out.
const LOW: f64 = 0.4;
const HIGH: f64 = 0.55;

#[test]
fn sound_without_resonances_is_hardly_touched() {
    let clean = pink(5, 480_000);
    let everything = spec(FilterType::FlatGain, 1000.0, 0.0, 1.0);
    for (threshold, most) in [(4.0, 0.5), (8.0, 0.02)] {
        let out = play(
            &mut one(4096, everything, spectral(-18.0, threshold)),
            &clean,
        );
        let hz = [
            60.0, 120.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 15_000.0,
        ];
        let changes = hz.map(|f| level(&out, f) - level(&clean, f));
        println!("threshold {threshold}: {changes:.3?} dB");
        assert!(changes.iter().all(|x| x.abs() < most), "{changes:?}");
    }
}

#[test]
fn only_the_range_of_the_band_moves_and_no_farther_than_the_target() {
    let tones = |n: usize| -> Vec<f64> {
        let noise = pink(7, n);
        (0..n)
            .map(|i| {
                let t = i as f64 / FS;
                noise[i] + 0.3 * ((TAU * 500.0 * t).sin() + (TAU * 4000.0 * t).sin())
            })
            .collect()
    };
    let sound = tones(240_000);
    let bell = spec(FilterType::Peak, 4000.0, 0.0, 2.0);
    for target in [-6.0, 4.0] {
        let mut eq = one(4096, bell, spectral(target, 3.0));
        let out = play(&mut eq, &sound);
        let moved = level(&out, 4000.0) - level(&sound, 4000.0);
        let other = level(&out, 500.0) - level(&sound, 500.0);
        println!("target {target}: {moved:.2} dB, the tone outside {other:.3} dB");
        assert!((moved - target).abs() < 0.1, "{moved}");
        // what the bell itself does there
        assert!(other.abs() < 0.15, "{other}");
        assert!((eq.movement(0) - target).abs() < 0.1, "{}", eq.movement(0));
    }
}

/// Bypassed dynamics, and other bands in minimum phase, are what they were, only later.
#[test]
fn everything_else_stays_as_it_is() {
    let sound = pink(9, 96_000);
    let bell = spec(FilterType::Peak, 300.0, 5.0, 1.0);
    let flat = spec(FilterType::FlatGain, 1000.0, 0.0, 1.0);
    let mut plain = Eq::new(FS, Smoothing::default());
    plain.set_band(1, bell, BandState::On, ChannelMode::Stereo);
    plain.settle();
    let expected = play(&mut plain, &sound);
    let held = Dynamics {
        state: DynamicsState::Bypassed,
        ..spectral(-12.0, 0.0)
    };
    let mut eq = one(4096, flat, held);
    eq.set_band(1, bell, BandState::On, ChannelMode::Stereo);
    eq.settle();
    assert!(eq.latency() > 4096);
    let out = play(&mut eq, &sound);
    let far = expected.iter().zip(&out);
    let far = far.fold(0.0f64, |m, (a, b)| m.max((a - b).abs()));
    assert!(far < 1e-12, "{far:e}");
    assert_eq!(eq.movement(0), 0.0);
}

fn lively(half: usize) -> Eq {
    let mut eq = new(half);
    for (i, mode) in ChannelMode::ALL.into_iter().enumerate() {
        let hz = 300.0 * (i + 1) as f64;
        eq.set_band(i, spec(FilterType::Peak, hz, 3.0, 0.7), BandState::On, mode);
        if i != 1 {
            let dynamics = Dynamics {
                channels: mode,
                link: Link::ALL[i % 3],
                ..spectral(-12.0, 1.0)
            };
            eq.set_dynamics(i, dynamics);
        }
    }
    eq
}

fn stereo(eq: &mut Eq, sound: &[Vec<f64>; 2], block: usize) -> Vec<f64> {
    let [mut l, mut r] = sound.clone();
    for (l, r) in l.chunks_mut(block).zip(r.chunks_mut(block)) {
        eq.process(&mut [l, r]);
    }
    [l, r].concat()
}

fn worst(a: &[f64], b: &[f64]) -> f64 {
    let pairs = a.iter().zip(b);
    pairs.fold(0.0, |m, (a, b)| m.max((a - b).abs()))
}

#[test]
fn the_deltas_add_up() {
    let sound = [pink(11, 96_000), pink(13, 96_000)];
    for is_linear in [false, true] {
        let hear = |what| {
            let mut eq = lively(4096);
            eq.set_phase_linear(is_linear);
            eq.set_solo(what);
            eq.settle();
            stereo(&mut eq, &sound, 700)
        };
        let sum = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a + b).collect::<Vec<_>>();
        let all = hear(Some(Audition::All));
        let parts = sum(
            &hear(Some(Audition::AllDynamics)),
            &hear(Some(Audition::AllStatic)),
        );
        assert!(worst(&parts, &all) < 1e-12, "{is_linear}");
        for band in [0, 3, 4] {
            let whole = hear(Some(Audition::Band(band)));
            let moving = hear(Some(Audition::BandDynamics(band)));
            assert!(moving.iter().any(|x| x.abs() > 1e-3), "{band}");
            let parts = sum(&moving, &hear(Some(Audition::BandStatic(band))));
            assert!(worst(&parts, &whole) < 1e-12, "{band}");
        }
    }
}

type Change = (&'static str, fn(&mut Eq));
const CHANGES: [Change; 8] = [
    ("width", |eq| {
        let mut d = spectral(-12.0, 1.0);
        d.spectral = Some(Spectral {
            threshold_db: 2.0,
            width_octaves: 0.7,
        });
        eq.set_dynamics(0, d);
    }),
    ("broadband", |eq| {
        let d = Dynamics {
            spectral: None,
            ..spectral(-12.0, 1.0)
        };
        eq.set_dynamics(0, d);
    }),
    ("spectral", |eq| {
        eq.set_dynamics(0, spectral(-12.0, 0.0));
    }),
    ("linear phase", |eq| eq.set_phase_linear(true)),
    ("held", |eq| {
        let d = Dynamics {
            state: DynamicsState::Bypassed,
            ..spectral(-12.0, 0.0)
        };
        eq.set_dynamics(0, d);
    }),
    ("another frequency", |eq| {
        let bell = spec(FilterType::Peak, 120.0, 6.0, 0.5);
        eq.set_band(0, bell, BandState::On, ChannelMode::Stereo);
        eq.set_dynamics(0, spectral(-12.0, 0.0));
    }),
    ("off", |eq| eq.set_dynamics(0, Dynamics::default())),
    ("minimum phase", |eq| eq.set_phase_linear(false)),
];

#[test]
fn no_change_clicks() {
    const STEP: usize = 48_000;
    let bell = spec(FilterType::Peak, 100.0, 6.0, 0.7);
    let mut eq = one(4096, bell, spectral(-12.0, 0.0));
    let mut sound: Vec<f64> = (0..STEP * (CHANGES.len() + 1))
        .map(|i| 0.2 * (TAU * 100.0 * i as f64 / FS).sin())
        .collect();
    for (i, block) in sound.chunks_mut(STEP).enumerate() {
        if i > 0 {
            CHANGES[i - 1].1(&mut eq);
        }
        eq.process(&mut [block]);
    }
    let mut high = spec(FilterType::HighPass, 4000.0, 0.0, 0.7);
    high.slope = Slope::Db96;
    let rest = filtered(sound, high);
    for (i, (name, _)) in CHANGES.iter().enumerate() {
        let peak = rest[STEP * (i + 1)..STEP * (i + 2)]
            .iter()
            .fold(1e-20f64, |m, x| m.max(x.abs()));
        let db = 20.0 * peak.log10();
        println!("{name:20} {db:7.1} dBFS");
        assert!(db < -80.0, "{name}: {db}");
    }
}

#[test]
fn the_block_size_does_not_show() {
    const STEP: usize = 20_000;
    let render = |block: usize| {
        let mut eq = lively(2048);
        let n = STEP * CHANGES.len();
        let (mut l, mut r) = (pink(17, n), pink(19, n));
        for (i, (l, r)) in l.chunks_mut(STEP).zip(r.chunks_mut(STEP)).enumerate() {
            CHANGES[i].1(&mut eq);
            for (l, r) in l.chunks_mut(block).zip(r.chunks_mut(block)) {
                eq.process(&mut [l, r]);
            }
        }
        [l, r].concat()
    };
    let whole = render(STEP);
    for block in [1, 61, 64, 4801] {
        assert!(render(block) == whole, "block size {block}");
    }
}

#[test]
fn silence_and_broken_input_are_survived() {
    let flat = spec(FilterType::FlatGain, 1000.0, 0.0, 1.0);
    let mut eq = one(2048, flat, spectral(-18.0, 0.0));
    let silent = play(&mut eq, &vec![0.0; 48_000]);
    assert!(silent.iter().all(|x| *x == 0.0));
    assert_eq!(eq.movement(0), 0.0);
    eq.process(&mut [&mut [f64::NAN; 900]]);
    eq.process(&mut [&mut [f64::INFINITY; 900]]);
    let out = play(&mut eq, &pink(21, 96_000));
    assert!(out.iter().all(|x| x.is_finite()));
    assert!(out[20_000..].iter().any(|x| x.abs() > 1e-3));
}
