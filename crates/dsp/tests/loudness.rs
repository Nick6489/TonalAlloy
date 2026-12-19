// SPDX-License-Identifier: AGPL-3.0-only
//! The estimate of the loudness against the measured one, and what they do to the output.

use tonal_alloy_design::{DirectForm, FilterSpec, FilterType, Slope};
use tonal_alloy_dsp::{
    BandState, ChannelMode, Equalizer, LinearPhase, ParametricFilter, Smoothing,
};

const FS: f64 = 48_000.0;
type Eq = Equalizer<DirectForm>;

fn new() -> Eq {
    Eq::new(FS, Smoothing::default())
}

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

/// The same power in every octave, and 9.5 dB more in the middle than at the sides.
fn music(seconds: usize) -> [Vec<f64>; 2] {
    let pink = |seed: u64| {
        let mut s = seed;
        let mut sound: Vec<f64> = (0..seconds * 48_000)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                ((s >> 11) as f64 / (1u64 << 52) as f64 - 1.0) * 0.1
            })
            .collect();
        // a tilt of a quarter of its gain per octave
        let tilt = spec(FilterType::FlatTilt, Slope::Db12, 1000.0, -12.0, 1.0);
        ParametricFilter::<DirectForm>::new(tilt, FS, Smoothing::default())
            .process(&mut [&mut sound]);
        sound
    };
    let (mid, side) = (pink(3), pink(5));
    let ratio = (0.1f64 / 0.9).sqrt();
    let pairs = || mid.iter().zip(&side);
    [
        pairs().map(|(m, s)| m + ratio * s).collect(),
        pairs().map(|(m, s)| m - ratio * s).collect(),
    ]
}

fn play(eq: &mut Eq, sound: &[Vec<f64>; 2]) -> [Vec<f64>; 2] {
    let [mut l, mut r] = sound.clone();
    for (l, r) in l.chunks_mut(512).zip(r.chunks_mut(512)) {
        eq.process(&mut [l, r]);
    }
    [l, r]
}

#[test]
fn the_estimate_agrees_with_the_measurement() {
    use ChannelMode::*;
    use FilterType::*;
    use Slope::*;
    let sound = music(20);
    let cases: [(&str, Vec<(FilterSpec, ChannelMode)>); 9] = [
        (
            "bell up",
            vec![(spec(Peak, Db12, 2000.0, 9.0, 1.0), Stereo)],
        ),
        (
            "bell down",
            vec![(spec(Peak, Db12, 300.0, -12.0, 0.7), Stereo)],
        ),
        (
            "bass",
            vec![(spec(LowShelf, Db12, 150.0, 10.0, 0.7), Stereo)],
        ),
        (
            "air",
            vec![(spec(HighShelf, Db24, 6000.0, 8.0, 0.7), Stereo)],
        ),
        (
            "a telephone",
            vec![
                (spec(HighPass, Db48, 300.0, 0.0, 0.7), Stereo),
                (spec(LowPass, Db48, 3400.0, 0.0, 0.7), Stereo),
            ],
        ),
        (
            "wide",
            vec![(spec(HighShelf, Db12, 2000.0, 12.0, 0.7), Side)],
        ),
        ("middle", vec![(spec(Peak, Db12, 1000.0, 6.0, 0.7), Mid)]),
        (
            "left",
            vec![(spec(FlatGain, Db12, 1000.0, -20.0, 0.7), Left)],
        ),
        (
            "two that overlap",
            vec![
                (spec(Peak, Db12, 1000.0, 8.0, 0.7), Stereo),
                (spec(Peak, Db24, 1500.0, 8.0, 0.7), Stereo),
            ],
        ),
    ];
    for (name, bands) in cases {
        for form in ["series", "parallel", "linear"] {
            let mut eq = new();
            if form == "linear" {
                eq = eq.with_linear_phase(Some(Box::new(LinearPhase::new(4096, FS))));
            }
            eq.set_parallel(form == "parallel");
            for (i, (spec, mode)) in bands.iter().enumerate() {
                eq.set_band(i, *spec, BandState::On, *mode);
            }
            eq.set_compensated(true);
            eq.set_measuring(true);
            eq.settle();
            play(&mut eq, &sound);
            let (measured, seconds) = eq.measured();
            let estimated = -eq.compensation();
            println!("{name:17} {form:9} {measured:6.2} dB, estimated {estimated:6.2} dB");
            assert!(seconds > 19.0, "{seconds}");
            assert!((measured - estimated).abs() < LIMIT_DB, "{name} {form}");
        }
    }
}

/// Measured: 0.24 dB at worst, for the shelf at 6 kHz.
const LIMIT_DB: f64 = 0.3;

#[test]
fn a_compensated_output_is_as_loud_as_the_input() {
    let sound = music(5);
    let boost = spec(FilterType::Peak, Slope::Db12, 2500.0, 15.0, 0.5);
    let run = |is_compensated: bool| {
        let mut eq = new();
        eq.set_band(0, boost, BandState::On, ChannelMode::Stereo);
        eq.set_output_gain(-2.0);
        eq.set_compensated(is_compensated);
        eq.settle();
        let out = play(&mut eq, &sound);
        (out, eq.compensation())
    };
    let (plain, none) = run(false);
    let (compensated, db) = run(true);
    assert_eq!(none, 0.0);
    assert!(db < -5.0, "{db}");
    // a gain and nothing else, on top of the output gain
    let gain = 10f64.powf(db / 20.0);
    let pairs = plain[0].iter().zip(&compensated[0]);
    let worst = pairs.fold(0.0f64, |m, (p, c)| m.max((p * gain - c).abs()));
    assert!(worst < 1e-12, "{worst:e}");
}

#[test]
fn the_compensation_follows_every_change() {
    let mut eq = new();
    eq.set_compensated(true);
    let run = |eq: &mut Eq| {
        eq.process(&mut [&mut [0.0; 64], &mut [0.0; 64]]);
        eq.compensation()
    };
    assert_eq!(run(&mut eq), 0.0);
    let shelf = spec(FilterType::HighShelf, Slope::Db12, 1000.0, 10.0, 0.7);
    eq.set_band(3, shelf, BandState::On, ChannelMode::Stereo);
    let on = run(&mut eq);
    assert!(on < -5.0, "{on}");
    eq.set_gain_scale(0.5);
    let half = run(&mut eq);
    assert!(half > on + 2.0 && half < -2.0, "{half}");
    eq.set_band(3, shelf, BandState::Bypassed, ChannelMode::Stereo);
    assert_eq!(run(&mut eq), 0.0);
    // what leaves nothing is not answered with any gain at all
    let cut = spec(FilterType::LowPass, Slope::Db96, 10.0, 0.0, 0.7);
    eq.set_band(3, cut, BandState::On, ChannelMode::Stereo);
    assert_eq!(run(&mut eq), 20.0);
    eq.set_compensated(false);
    assert_eq!(run(&mut eq), 0.0);
}

#[test]
fn the_measurement_waits_for_sound_and_starts_anew() {
    let mut eq = new();
    let gain = |db| spec(FilterType::FlatGain, Slope::Db12, 1000.0, db, 1.0);
    eq.set_band(0, gain(-6.0), BandState::On, ChannelMode::Stereo);
    eq.settle();
    let sound = music(2);
    play(&mut eq, &sound);
    assert_eq!(eq.measured(), (0.0, 0.0));
    eq.set_measuring(true);
    play(&mut eq, &[vec![0.0; 48_000], vec![0.0; 48_000]]);
    assert_eq!(eq.measured(), (0.0, 0.0));
    play(&mut eq, &sound);
    let (db, seconds) = eq.measured();
    assert!((db + 6.0).abs() < 1e-9 && (seconds - 2.0).abs() < 0.11);
    // neither the output gain nor a bypass changes what the bands do
    eq.set_band(0, gain(3.0), BandState::On, ChannelMode::Stereo);
    eq.set_output_gain(-20.0);
    eq.set_bypassed(true);
    eq.settle();
    eq.set_measuring(true);
    assert_eq!(eq.measured(), (0.0, 0.0));
    play(&mut eq, &sound);
    assert!((eq.measured().0 - 3.0).abs() < 1e-9);
    eq.set_measuring(false);
    assert_eq!(eq.measured(), (0.0, 0.0));
}

#[test]
fn switching_it_does_not_click() {
    let mut eq = new();
    let boost = spec(FilterType::Peak, Slope::Db12, 100.0, 12.0, 1.0);
    eq.set_band(0, boost, BandState::On, ChannelMode::Stereo);
    eq.settle();
    let mut sound: Vec<f64> = (0..57_600)
        .map(|i| 0.2 * (std::f64::consts::TAU * 100.0 * f64::from(i) / FS).sin())
        .collect();
    for (i, block) in sound.chunks_mut(19_200).enumerate() {
        eq.set_compensated(i == 1);
        eq.process(&mut [block]);
    }
    let high = spec(FilterType::HighPass, Slope::Db96, 4000.0, 0.0, 0.7);
    ParametricFilter::<DirectForm>::new(high, FS, Smoothing::default()).process(&mut [&mut sound]);
    let peak = sound[9600..].iter().fold(1e-20f64, |m, x| m.max(x.abs()));
    let db = 20.0 * peak.log10();
    assert!(db < -80.0, "{db} dBFS");
}
