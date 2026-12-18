// SPDX-License-Identifier: AGPL-3.0-only
//! Hearing one band alone.

use std::f64::consts::{FRAC_1_SQRT_2, TAU};
use tonal_alloy_design::{
    Cascade, Complex, DirectForm, FilterSpec, FilterType, Response, Slope, design,
};
use tonal_alloy_dsp::{BandState, ChannelMode, Equalizer, ParametricFilter, Smoothing};

const FS: f64 = 48_000.0;
type Eq = Equalizer<DirectForm>;

fn spec(kind: FilterType, slope: Slope, frequency_hz: f64, gain_db: f64, q: f64) -> FilterSpec {
    FilterSpec {
        kind,
        slope,
        frequency_hz,
        gain_db,
        q,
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
            eq.set_solo(Some(5));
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
        eq.set_solo(Some(3));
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
        eq.set_solo(Some(3));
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
    assert!(run(&|eq, _| eq.set_solo(Some(7))) == plain);
    assert!(run(&|eq, _| eq.set_solo(Some(99))) == plain);
    // after a solo the equalizer is where it would have been
    let after = run(&|eq, i| match i {
        1 => eq.set_solo(Some(0)),
        3 => eq.set_solo(Some(1)),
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
    eq.set_solo(Some(0));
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
    ("solo", |eq| eq.set_solo(Some(0))),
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
    ("another band", |eq| eq.set_solo(Some(1))),
    ("there and back", |eq| {
        eq.set_solo(Some(0));
        eq.process(&mut [&mut [0.0; 0], &mut [0.0; 0]]);
        eq.set_solo(Some(1));
    }),
    ("the band switched off", |eq| {
        let s = spec(FilterType::Peak, Slope::Db12, 100.0, 12.0, 0.7);
        eq.set_band(1, s, BandState::Off, ChannelMode::Stereo);
    }),
    ("solo again", |eq| eq.set_solo(Some(0))),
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
