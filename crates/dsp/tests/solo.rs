// SPDX-License-Identifier: AGPL-3.0-only
//! Hearing one band alone.

use std::f64::consts::{FRAC_1_SQRT_2, TAU};
use tonal_alloy_design::{
    Cascade, Complex, DirectForm, FilterSpec, FilterType, Response, Slope, design,
};
use tonal_alloy_dsp::{
    Audition, BandState, ChannelMode, Dynamics, DynamicsState, Equalizer, ParametricFilter,
    Smoothing, Threshold,
};

const FS: f64 = 48_000.0;
type Eq = Equalizer<DirectForm>;

fn spec(kind: FilterType, slope: Slope, frequency_hz: f64, gain_db: f64, q: f64) -> FilterSpec {
    FilterSpec {
        kind,
        slope,
        frequency_hz,
        gain_db,
        q,
        strength: 1.0,
    }
}

/// Two bands, gain scale and output gain, none of which may be heard in a solo.
fn busy() -> Eq {
    let mut eq = Eq::new(FS, Smoothing::default());
    let cut = spec(FilterType::Peak, Slope::Db12, 2000.0, -9.0, 1.5);
    let shelf = spec(FilterType::LowShelf, Slope::Db24, 150.0, 8.0, 0.9);
    eq.set_band(0, cut, BandState::On, ChannelMode::Stereo);
    eq.set_band(1, shelf, BandState::On, ChannelMode::Side);
    eq.set_output_gain(-7.0);
    eq.set_gain_scale(1.3);
    eq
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

/// Both sides of the output at `w` for an impulse of 1 on the left and 0.5 on the right.
fn measure(eq: &mut Eq, w: f64) -> [Complex; 2] {
    let (mut l, mut r) = (vec![0.0; 1 << 15], vec![0.0; 1 << 15]);
    (l[0], r[0]) = (1.0, 0.5);
    eq.process(&mut [&mut l, &mut r]);
    [l, r].map(|x| {
        x.iter().enumerate().fold(Complex::default(), |a, (n, &x)| {
            a + Complex::from_angle(-w * n as f64) * x
        })
    })
}

#[test]
fn a_solo_is_the_input_where_the_band_works() {
    use FilterType::*;
    use Slope::*;
    let butterworth = FRAC_1_SQRT_2;
    // what the band is, and the kind, slope and Q that are heard
    let cases = [
        (Peak, Db12, (BandPass, Db12, 2.0)),
        (Peak, Db48, (BandPass, Db48, 2.0)),
        (Notch, Db24, (BandPass, Db24, 2.0)),
        (BandPass, Db12, (BandPass, Db12, 2.0)),
        (AllPass, Db6, (BandPass, Db12, butterworth)),
        (AllPass, Db24, (BandPass, Db12, 2.0)),
        (LowShelf, Db6, (LowPass, Db6, butterworth)),
        (HighPass, Db48, (LowPass, Db48, butterworth)),
        (HighShelf, Db12, (HighPass, Db12, butterworth)),
        (LowPass, Db24, (HighPass, Db24, butterworth)),
        (TiltShelf, Db12, (FlatGain, Db12, butterworth)),
        (FlatTilt, Db12, (FlatGain, Db12, butterworth)),
        (FlatGain, Db12, (FlatGain, Db12, butterworth)),
    ];
    for (kind, slope, (heard, heard_slope, q)) in cases {
        for state in [BandState::On, BandState::Bypassed] {
            let mut eq = busy();
            let band = spec(kind, slope, 700.0, 12.0, 2.0);
            eq.set_band(5, band, state, ChannelMode::Stereo);
            eq.set_solo(Some(Audition::Range(5)));
            eq.settle();
            for hz in [90.0, 700.0, 3000.0] {
                let w = TAU * hz / FS;
                let cascade: Cascade<DirectForm> =
                    design(&spec(heard, heard_slope, 700.0, 0.0, q), FS);
                let want = cascade.response(w);
                let [l, r] = measure(&mut eq, w);
                eq.settle();
                for (got, want) in [(l, want), (r, want * 0.5)] {
                    let off = (got - want).norm_sqr().sqrt();
                    assert!(off < 1e-9, "{kind:?} {slope:?} at {hz}: {off:e}");
                }
            }
        }
    }
}

#[test]
fn a_solo_keeps_to_the_channels_of_the_band() {
    use ChannelMode::*;
    let (l, r) = (noise(1, 4800), noise(2, 4800));
    let part = |mode: ChannelMode, l: f64, r: f64| match mode {
        Stereo => (l, r),
        Left => (l, 0.0),
        Right => (0.0, r),
        Mid => (0.5 * (l + r), 0.5 * (l + r)),
        Side => (0.5 * (l - r), 0.5 * (r - l)),
    };
    // a flat gain lets everything through, so only the routing is left
    let flat = spec(FilterType::FlatGain, Slope::Db12, 1000.0, 6.0, 1.0);
    for mode in ChannelMode::ALL {
        let mut eq = busy();
        eq.set_band(3, flat, BandState::On, mode);
        eq.set_solo(Some(Audition::Range(3)));
        eq.settle();
        let (mut a, mut b) = (l.clone(), r.clone());
        eq.process(&mut [&mut a, &mut b]);
        for i in 0..l.len() {
            let (x, y) = part(mode, l[i], r[i]);
            assert!(
                (a[i] - x).abs() < 1e-14 && (b[i] - y).abs() < 1e-14,
                "{mode:?}"
            );
        }
        // a mono track has only one channel, which every band works on
        let mut eq = busy();
        eq.set_band(3, flat, BandState::On, mode);
        eq.set_solo(Some(Audition::Range(3)));
        eq.settle();
        let mut mono = l.clone();
        eq.process(&mut [&mut mono]);
        assert_eq!(mono, l, "{mode:?}");
    }
}

#[test]
fn without_a_band_to_hear_no_bit_changes() {
    let (l, r) = (noise(3, 24_000), noise(4, 24_000));
    let run = |solo: &dyn Fn(&mut Eq, usize)| {
        let mut eq = busy();
        eq.settle();
        let (mut a, mut b) = (l.clone(), r.clone());
        for (i, (a, b)) in a.chunks_mut(2400).zip(b.chunks_mut(2400)).enumerate() {
            solo(&mut eq, i);
            eq.process(&mut [a, b]);
        }
        [a, b]
    };
    let plain = run(&|_, _| {});
    // off, and no such band
    assert!(run(&|eq, _| eq.set_solo(Some(Audition::Range(7)))) == plain);
    assert!(run(&|eq, _| eq.set_solo(Some(Audition::Range(99)))) == plain);
    // after a solo the equalizer is where it would have been
    let after = run(&|eq, i| match i {
        1 => eq.set_solo(Some(Audition::Range(0))),
        3 => eq.set_solo(Some(Audition::Range(1))),
        5 => eq.set_solo(None),
        _ => {}
    });
    for (after, plain) in after.iter().zip(&plain) {
        assert!(after[..2400] == plain[..2400]);
        assert!(after[2400..12_000] != plain[2400..12_000]);
        assert!(after[14_400..] == plain[14_400..]);
    }
}

#[test]
fn a_bypassed_equalizer_returns_its_input_even_soloed() {
    let mut eq = busy();
    eq.set_solo(Some(Audition::Range(0)));
    eq.set_bypassed(true);
    eq.settle();
    let (l, r) = (noise(5, 1000), noise(6, 1000));
    let (mut a, mut b) = (l.clone(), r.clone());
    eq.process(&mut [&mut a, &mut b]);
    assert!(a == l && b == r);
}

type Change = (&'static str, fn(&mut Eq));
/// Made one after the other, from the state of `bass`.
const CHANGES: [Change; 9] = [
    ("solo", |eq| eq.set_solo(Some(Audition::Range(0)))),
    ("another frequency", |eq| {
        let s = spec(FilterType::Peak, Slope::Db12, 90.0, 6.0, 1.0);
        eq.set_band(0, s, BandState::On, ChannelMode::Stereo);
    }),
    ("another type", |eq| {
        let s = spec(FilterType::HighPass, Slope::Db24, 90.0, 6.0, 1.0);
        eq.set_band(0, s, BandState::On, ChannelMode::Stereo);
    }),
    ("other channels", |eq| {
        let s = spec(FilterType::HighPass, Slope::Db24, 90.0, 6.0, 1.0);
        eq.set_band(0, s, BandState::On, ChannelMode::Mid);
    }),
    ("another band", |eq| eq.set_solo(Some(Audition::Range(1)))),
    ("there and back", |eq| {
        eq.set_solo(Some(Audition::Range(0)));
        eq.process(&mut [&mut [0.0; 0], &mut [0.0; 0]]);
        eq.set_solo(Some(Audition::Range(1)));
    }),
    ("the band switched off", |eq| {
        let s = spec(FilterType::Peak, Slope::Db12, 100.0, 12.0, 0.7);
        eq.set_band(1, s, BandState::Off, ChannelMode::Stereo);
    }),
    ("solo again", |eq| eq.set_solo(Some(Audition::Range(0)))),
    ("solo ends", |eq| eq.set_solo(None)),
];

fn bass() -> Eq {
    let mut eq = Eq::new(FS, Smoothing::default());
    for (band, hz) in [(0, 110.0), (1, 100.0)] {
        let s = spec(FilterType::Peak, Slope::Db12, hz, 12.0, 0.7);
        eq.set_band(band, s, BandState::On, ChannelMode::Stereo);
    }
    eq.settle();
    eq
}

#[test]
fn solo_does_not_click() {
    const STEP: usize = 9600;
    let mut eq = bass();
    let mut l: Vec<f64> = (0..STEP * (CHANGES.len() + 1))
        .map(|i| 0.25 * (TAU * 100.0 * i as f64 / FS).sin())
        .collect();
    let mut r: Vec<f64> = l.iter().map(|x| 0.3 * x).collect();
    for (i, (l, r)) in l.chunks_mut(STEP).zip(r.chunks_mut(STEP)).enumerate() {
        if let Some((_, change)) = i.checked_sub(1).and_then(|i| CHANGES.get(i)) {
            change(&mut eq);
        }
        eq.process(&mut [l, r]);
    }
    let high = spec(
        FilterType::HighPass,
        Slope::Db96,
        4000.0,
        0.0,
        FRAC_1_SQRT_2,
    );
    ParametricFilter::<DirectForm>::new(high, FS, Smoothing::default())
        .process(&mut [&mut l, &mut r]);
    for (i, (name, _)) in CHANGES.iter().enumerate() {
        let at = STEP * (i + 1)..STEP * (i + 2);
        let peak = l[at.clone()]
            .iter()
            .chain(&r[at])
            .fold(1e-20f64, |m, v| m.max(v.abs()));
        let db = 20.0 * peak.log10();
        println!("{name:22} {db:7.1} dBFS");
        assert!(db < -80.0, "{name}: {db} dBFS");
    }
}

#[test]
fn the_block_size_does_not_show_in_a_solo() {
    const STEP: usize = 700;
    let render = |block: usize| {
        let mut eq = bass();
        let n = STEP * CHANGES.len();
        let (mut l, mut r) = (noise(8, n), noise(9, n));
        for (i, (l, r)) in l.chunks_mut(STEP).zip(r.chunks_mut(STEP)).enumerate() {
            CHANGES[i].1(&mut eq);
            for (l, r) in l.chunks_mut(block).zip(r.chunks_mut(block)) {
                eq.process(&mut [l, r]);
            }
        }
        [l, r].concat()
    };
    let whole = render(STEP);
    for block in [1, 7, 64, 481] {
        assert!(render(block) == whole, "block size {block}");
    }
}

/// Bands in every channel mode, some dynamic, with everything after them that a delta leaves out.
fn lively() -> Eq {
    let mut eq = Eq::new(FS, Smoothing::default());
    let dynamics = Dynamics {
        state: DynamicsState::On,
        target_db: -15.0,
        threshold: Threshold::Manual(-20.0),
        attack_ms: 3.0,
        release_ms: 30.0,
        ..Dynamics::default()
    };
    for (index, mode) in ChannelMode::ALL.into_iter().enumerate() {
        let hz = 200.0 * (index + 1) as f64;
        let bell = spec(FilterType::Peak, Slope::Db12, hz, 5.0, 0.8);
        eq.set_band(index, bell, BandState::On, mode);
        // every other one
        if index % 2 == 0 {
            let dynamics = Dynamics {
                channels: mode,
                ..dynamics
            };
            eq.set_dynamics(index, dynamics);
        }
    }
    eq
}

fn bursts(seed: u64, n: usize) -> Vec<f64> {
    let mut sound = noise(seed, n);
    for (i, x) in sound.iter_mut().enumerate() {
        *x *= if (i / 2500) % 2 == 0 { 0.5 } else { 0.02 };
    }
    sound
}

/// The output for the same sound every time, with something soloed or not.
fn hear(mut eq: Eq, what: Option<Audition>, channels: usize) -> [Vec<f64>; 2] {
    eq.set_solo(what);
    eq.settle();
    let (mut l, mut r) = (bursts(3, 30_000), bursts(8, 30_000));
    for (l, r) in l.chunks_mut(700).zip(r.chunks_mut(700)) {
        if channels == 2 {
            eq.process(&mut [l, r]);
        } else {
            eq.process(&mut [l]);
        }
    }
    [l, r]
}

fn worst(a: &[Vec<f64>; 2], b: &[Vec<f64>; 2], channels: usize) -> f64 {
    let pairs = a[..channels]
        .iter()
        .zip(b)
        .flat_map(|(a, b)| a.iter().zip(b));
    pairs.fold(0.0, |m, (a, b)| m.max((a - b).abs()))
}

fn sum(a: &[Vec<f64>; 2], b: &[Vec<f64>; 2]) -> [Vec<f64>; 2] {
    std::array::from_fn(|c| a[c].iter().zip(&b[c]).map(|(a, b)| a + b).collect())
}

fn level(a: &[Vec<f64>; 2], channels: usize) -> f64 {
    let all = a[..channels].iter().flatten();
    all.fold(0.0, |m, x| m.max(x.abs()))
}

#[test]
fn the_deltas_add_up() {
    for (is_parallel, channels) in [(false, 1), (false, 2), (true, 1), (true, 2)] {
        let lively = || {
            let mut eq = lively();
            eq.set_parallel(is_parallel);
            eq
        };
        let input = [bursts(3, 30_000), bursts(8, 30_000)];
        let output = hear(lively(), None, channels);
        let [all, dynamics, fixed] = [Audition::All, Audition::AllDynamics, Audition::AllStatic]
            .map(|a| {
                let heard = hear(lively(), Some(a), channels);
                assert!(level(&heard, channels) > 0.05, "{a:?} is silent");
                heard
            });
        // what goes in and what is changed make what comes out
        assert!(worst(&sum(&input, &all), &output, channels) < 1e-12);
        assert!(worst(&sum(&fixed, &dynamics), &all, channels) < 1e-12);

        for band in 0..5 {
            let of = |a| hear(lively(), Some(a), channels);
            let (whole, moving) = (of(Audition::Band(band)), of(Audition::BandDynamics(band)));
            let fixed = of(Audition::BandStatic(band));
            assert!(level(&whole, channels) > 0.02, "band {band}");
            if band % 2 == 0 {
                assert!(worst(&sum(&fixed, &moving), &whole, channels) < 1e-12);
                assert!(level(&moving, channels) > 0.02, "dynamics of band {band}");
            } else {
                // without dynamics there is nothing to solo, so the equalizer goes on
                assert!(worst(&moving, &output, channels) == 0.0);
                assert!(worst(&fixed, &whole, channels) < 1e-12);
            }
        }
    }
}

/// In parallel form every band works on the input, so the deltas of all bands make the whole one.
#[test]
fn in_parallel_form_the_bands_add_up() {
    let of = |what| {
        let mut eq = lively();
        eq.set_parallel(true);
        hear(eq, Some(what), 2)
    };
    let bands = (0..5).map(|band| of(Audition::Band(band)));
    let all = bands.reduce(|a, b| sum(&a, &b)).unwrap();
    assert!(worst(&all, &of(Audition::All), 2) < 1e-12);
}

/// A delta comes from where the band is: the first band alone makes the same one.
#[test]
fn the_delta_of_a_band_is_its_own() {
    let mut alone = Eq::new(FS, Smoothing::default());
    let bell = spec(FilterType::Peak, Slope::Db12, 200.0, 5.0, 0.8);
    alone.set_band(0, bell, BandState::On, ChannelMode::Stereo);
    let mut first = lively();
    first.set_dynamics(0, Dynamics::default());
    let delta = hear(first, Some(Audition::Band(0)), 2);
    assert!(worst(&delta, &hear(alone, Some(Audition::All), 2), 2) < 1e-12);
}

#[test]
fn a_delta_keeps_to_the_channels_of_the_band() {
    let of = |band| hear(lively(), Some(Audition::Band(band)), 2);
    let is_silent = |x: &[f64]| x.iter().all(|x| *x == 0.0);
    let [l, r] = of(1);
    assert!(!is_silent(&l) && is_silent(&r));
    let [l, r] = of(2);
    assert!(is_silent(&l) && !is_silent(&r));
    let [l, r] = of(3);
    assert!(!is_silent(&l) && l == r);
    let [l, r] = of(4);
    assert!(!is_silent(&l) && l.iter().zip(&r).all(|(l, r)| *l == -*r));
}

#[test]
fn the_detector_is_heard_as_it_hears() {
    let heard = hear(lively(), Some(Audition::Detector(0)), 2);
    // its filter alone, on the input
    let filter = Dynamics::default().filter;
    for (channel, seed) in [(0, 3), (1, 8)] {
        let mut expected = bursts(seed, 30_000);
        ParametricFilter::<DirectForm>::new(filter, FS, Smoothing::default())
            .process(&mut [&mut expected]);
        let far = heard[channel].iter().zip(&expected);
        assert!(far.fold(0.0f64, |m, (a, b)| m.max((a - b).abs())) < 1e-12);
    }
    // without dynamics there is no detector
    let output = hear(lively(), None, 2);
    assert!(hear(lively(), Some(Audition::Detector(1)), 2) == output);
}

/// Listening must not change what is listened to.
#[test]
fn after_any_solo_the_equalizer_goes_on_as_if_nothing_had_been() {
    let sound = [bursts(3, 60_000), bursts(8, 60_000)];
    let play = |solo: Option<Audition>| {
        let mut eq = lively();
        eq.settle();
        let mut sound = sound.clone();
        let [l, r] = &mut sound;
        for (i, (l, r)) in l.chunks_mut(500).zip(r.chunks_mut(500)).enumerate() {
            if i == 20 {
                eq.set_solo(solo);
            }
            if i == 60 {
                eq.set_solo(None);
            }
            eq.process(&mut [l, r]);
        }
        sound
    };
    let plain = play(None);
    for what in [
        Audition::Range(0),
        Audition::Detector(2),
        Audition::Band(3),
        Audition::BandDynamics(4),
        Audition::BandStatic(0),
        Audition::All,
        Audition::AllDynamics,
        Audition::AllStatic,
    ] {
        let heard = play(Some(what));
        assert!(
            heard[0][20_000..30_000] != plain[0][20_000..30_000],
            "{what:?}"
        );
        for c in 0..2 {
            assert!(heard[c][31_000..] == plain[c][31_000..], "{what:?}");
        }
        assert_eq!(Audition::from_code(what.code()), Some(what));
    }
    for code in [0, 5, 0x0900, 0x0118, u16::MAX] {
        assert_eq!(Audition::from_code(code), None);
    }
}

/// Changes while a delta is heard reach the band that is held, too.
#[test]
fn a_delta_follows_changes() {
    for what in [Audition::BandStatic(0), Audition::AllStatic] {
        let change = |eq: &mut Eq| {
            let bell = spec(FilterType::HighShelf, Slope::Db24, 900.0, -7.0, 0.7);
            eq.set_band(0, bell, BandState::On, ChannelMode::Stereo);
            eq.set_gain_scale(0.5);
        };
        let late = {
            let mut eq = lively();
            eq.set_solo(Some(what));
            eq.settle();
            let mut sound = [bursts(1, 48_000), bursts(2, 48_000)];
            let [l, r] = &mut sound;
            eq.process(&mut [l, r]);
            change(&mut eq);
            eq
        };
        let mut early = lively();
        change(&mut early);
        early.set_solo(Some(what));
        early.settle();
        let tail = |mut eq: Eq| {
            let mut sound = [bursts(3, 96_000), bursts(4, 96_000)];
            let [l, r] = &mut sound;
            eq.process(&mut [l, r]);
            [l[72_000..].to_vec(), r[72_000..].to_vec()]
        };
        let far = worst(&tail(late), &tail(early), 2);
        assert!(far < 1e-9, "{what:?}: {far:e}");
    }
}

#[test]
fn the_movement_of_the_gain_is_reported() {
    let mut eq = lively();
    eq.settle();
    let mut loud = [vec![0.0; 48_000], vec![0.0; 48_000]];
    for (i, (l, r)) in {
        let [l, r] = &mut loud;
        l.iter_mut().zip(r).enumerate()
    } {
        (*l, *r) = ((TAU * 1000.0 * i as f64 / FS).sin(), 0.0);
    }
    let [l, r] = &mut loud;
    eq.process(&mut [l, r]);
    // from 5 to -15 dB
    assert!((eq.movement(0) + 20.0).abs() < 0.05, "{}", eq.movement(0));
    assert_eq!(eq.movement(1), 0.0);
    eq.process(&mut [&mut [0.0; 48_000], &mut [0.0; 48_000]]);
    assert!(eq.movement(0).abs() < 0.01);
}
