// SPDX-License-Identifier: AGPL-3.0-only
//! Dynamic bands as a whole. What they sound like is compared with the reference by
//! `tools/null-test`; here is what must hold whatever they sound like.

use std::f64::consts::TAU;
use tonal_alloy_design::{DirectForm, FilterSpec, FilterType, Slope};
use tonal_alloy_dsp::{
    Audition, BandState, ChannelMode, Dynamics, DynamicsState, Equalizer, Link, Smoothing,
    Threshold,
};

const FS: f64 = 48_000.0;
type Eq = Equalizer<DirectForm>;

fn noise(seed: u64, n: usize) -> Vec<f64> {
    let mut s = seed;
    (0..n)
        .map(|i| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            let x = (s >> 11) as f64 / (1u64 << 52) as f64 - 1.0;
            // loud and quiet in turn
            x * if (i / 3000) % 2 == 0 { 0.5 } else { 0.01 }
        })
        .collect()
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

const BELL: FilterSpec = FilterSpec {
    kind: FilterType::Peak,
    slope: Slope::Db12,
    frequency_hz: 1000.0,
    gain_db: 6.0,
    q: 1.0,
    strength: 1.0,
};

fn equalizer(spec: FilterSpec, dynamics: Dynamics) -> Eq {
    equalizer_in(false, spec, dynamics)
}

fn equalizer_in(is_parallel: bool, spec: FilterSpec, dynamics: Dynamics) -> Eq {
    let mut eq = Eq::new(FS, Smoothing::default());
    eq.set_parallel(is_parallel);
    eq.set_band(0, spec, BandState::On, ChannelMode::Stereo);
    eq.set_dynamics(0, dynamics);
    eq.settle();
    eq
}

fn play(eq: &mut Eq, sound: &[f64], block: usize) -> Vec<f64> {
    let mut sound = sound.to_vec();
    sound.chunks_mut(block).for_each(|b| eq.process(&mut [b]));
    sound
}

#[test]
fn the_result_does_not_depend_on_the_block_size() {
    let sound = noise(3, 40_000);
    let automatic = Threshold::Automatic {
        offset_db: -3.0,
        knee_scale: 1.5,
    };
    for threshold in [Threshold::Manual(-20.0), automatic] {
        for is_relative in [false, true] {
            let settings = Dynamics {
                threshold,
                is_relative,
                rms_ms: 7.0,
                ..dynamics()
            };
            for is_parallel in [false, true] {
                let new = || equalizer_in(is_parallel, BELL, settings);
                let whole = play(&mut new(), &sound, 40_000);
                assert_ne!(whole, sound);
                for block in [1, 63, 480, 1024] {
                    let cut = play(&mut new(), &sound, block);
                    assert!(cut == whole, "{block} {is_parallel} {settings:?}");
                }
            }
        }
    }
}

/// With a lookahead, the sound comes later and the detector does not: the same as delayed sound with
/// the original as its sidechain.
#[test]
fn a_lookahead_delays_the_sound_and_not_the_detector() {
    const AHEAD: usize = 333;
    let (l, r) = (noise(3, 40_000), noise(4, 40_000));
    let late = |x: &[f64]| [&vec![0.0; AHEAD][..], &x[..x.len() - AHEAD]].concat();
    for (is_parallel, solo) in [
        (false, None),
        (true, None),
        (false, Some(Audition::AllDynamics)),
        (false, Some(Audition::Range(0))),
    ] {
        let new = |is_external| {
            let settings = Dynamics {
                is_external,
                is_relative: true,
                rms_ms: 4.0,
                ..dynamics()
            };
            let mut eq = equalizer_in(is_parallel, BELL, settings);
            eq.set_solo(solo);
            eq
        };
        let mut ahead = new(false).with_lookahead(AHEAD, 2 * AHEAD);
        assert_eq!(ahead.latency(), AHEAD);
        ahead.settle();
        let (mut a, mut b) = (l.clone(), r.clone());
        for (a, b) in a.chunks_mut(700).zip(b.chunks_mut(700)) {
            ahead.process(&mut [a, b]);
        }
        let mut plain = new(true);
        plain.settle();
        assert_eq!(plain.latency(), 0);
        let (mut c, mut d) = (late(&l), late(&r));
        plain.process_with_side(&mut [&mut c, &mut d], &[&l, &r]);
        assert!(a == c && b == d, "{is_parallel} {solo:?}");
        // changed while the sound goes on, it ends up the same
        let mut changed = new(false).with_lookahead(0, AHEAD);
        changed.settle();
        changed.set_lookahead(AHEAD);
        let (mut c, mut d) = (l.clone(), r.clone());
        for (c, d) in c.chunks_mut(700).zip(d.chunks_mut(700)) {
            changed.process(&mut [c, d]);
        }
        let far = a[39_000..].iter().zip(&c[39_000..]);
        let far = far.fold(0.0f64, |m, (a, c)| m.max((a - c).abs()));
        // the bands still know the sound from before the change, which dies away
        assert!(far < 1e-12, "{far:e}");
        // and it forgets
        ahead.settle();
        let mut rest = [0.0; AHEAD];
        ahead.process(&mut [&mut rest]);
        assert_eq!(rest, [0.0; AHEAD]);
    }
}

#[test]
fn bypassed_dynamics_are_a_static_band_to_the_last_bit() {
    let sound = noise(5, 20_000);
    for is_parallel in [false, true] {
        let with = |state| {
            let settings = Dynamics {
                state,
                ..dynamics()
            };
            play(&mut equalizer_in(is_parallel, BELL, settings), &sound, 512)
        };
        assert!(with(DynamicsState::Bypassed) == with(DynamicsState::Off));
        assert!(with(DynamicsState::On) != with(DynamicsState::Off));
    }
}

#[test]
fn types_without_a_gain_stay_static() {
    let sound = noise(5, 20_000);
    let spec = FilterSpec {
        kind: FilterType::HighPass,
        ..BELL
    };
    let off = Dynamics {
        state: DynamicsState::Off,
        ..dynamics()
    };
    let dynamic = play(&mut equalizer(spec, dynamics()), &sound, 512);
    assert!(dynamic == play(&mut equalizer(spec, off), &sound, 512));
}

/// What is above 6 kHz when a sine of 100 Hz passes: clicks, since the sine has nothing there.
fn click_db(is_parallel: bool, change: impl Fn(&mut Eq)) -> f64 {
    // settled on the loud sine, the gain itself hardly moves
    let settings = Dynamics {
        attack_ms: 200.0,
        release_ms: 2000.0,
        ..dynamics()
    };
    let spec = FilterSpec {
        frequency_hz: 150.0,
        ..BELL
    };
    let mut eq = equalizer_in(is_parallel, spec, settings).with_lookahead(240, 960);
    let sine: Vec<f64> = (0..144_000)
        .map(|i| 0.5 * (TAU * 100.0 * f64::from(i) / FS).sin())
        .collect();
    let mut out = play(&mut eq, &sine[..96_000], 480);
    change(&mut eq);
    out.extend(play(&mut eq, &sine[96_000..], 480));
    let mut high = Eq::new(FS, Smoothing::default());
    let pass = FilterSpec {
        kind: FilterType::HighPass,
        slope: Slope::Db96,
        frequency_hz: 6000.0,
        ..FilterSpec::default()
    };
    high.set_band(0, pass, BandState::On, ChannelMode::Stereo);
    high.settle();
    let rest = play(&mut high, &out, 4096);
    let peak = rest[48_000..].iter().fold(0.0f64, |m, x| m.max(x.abs()));
    20.0 * peak.log10()
}

#[test]
fn nothing_clicks_while_the_gain_is_dynamic() {
    for is_parallel in [false, true] {
        check_clicks(is_parallel);
    }
}

fn check_clicks(is_parallel: bool) {
    let click_db = |change: &dyn Fn(&mut Eq)| click_db(is_parallel, change);
    let set = |spec: FilterSpec| {
        move |eq: &mut Eq| {
            eq.set_band(0, spec, BandState::On, ChannelMode::Stereo);
        }
    };
    let near = FilterSpec {
        frequency_hz: 150.0,
        ..BELL
    };
    let dynamic = |change: fn(&mut Dynamics)| {
        let mut settings = Dynamics {
            attack_ms: 200.0,
            release_ms: 2000.0,
            ..dynamics()
        };
        change(&mut settings);
        move |eq: &mut Eq| eq.set_dynamics(0, settings)
    };
    let level = click_db(&|_| {});
    assert!(level < -110.0, "already without a change: {level:.0} dB");
    for (what, level) in [
        (
            "frequency",
            click_db(&set(FilterSpec {
                frequency_hz: 600.0,
                ..near
            })),
        ),
        (
            "gain",
            click_db(&set(FilterSpec {
                gain_db: -6.0,
                ..near
            })),
        ),
        ("Q", click_db(&set(FilterSpec { q: 6.0, ..near }))),
        (
            "type",
            click_db(&set(FilterSpec {
                kind: FilterType::LowShelf,
                ..near
            })),
        ),
        (
            "steep bell",
            click_db(&set(FilterSpec {
                slope: Slope::Db96,
                ..near
            })),
        ),
        (
            "steep shelf",
            click_db(&set(FilterSpec {
                kind: FilterType::HighShelf,
                slope: Slope::Db48,
                ..near
            })),
        ),
        ("target", click_db(&dynamic(|d| d.target_db = 12.0))),
        (
            "bypass",
            click_db(&dynamic(|d| d.state = DynamicsState::Bypassed)),
        ),
        ("off", click_db(&dynamic(|d| d.state = DynamicsState::Off))),
        (
            "threshold",
            click_db(&dynamic(|d| d.threshold = Threshold::Manual(0.0))),
        ),
        (
            "detector channels",
            click_db(&dynamic(|d| d.channels = ChannelMode::Side)),
        ),
        ("longer lookahead", click_db(&|eq| eq.set_lookahead(960))),
        ("shorter lookahead", click_db(&|eq| eq.set_lookahead(0))),
        (
            "lookahead that changes twice",
            click_db(&|eq| {
                eq.set_lookahead(960);
                eq.process(&mut [&mut [0.0; 0]]);
                eq.set_lookahead(100);
            }),
        ),
    ] {
        assert!(
            level < -80.0,
            "{what}, parallel {is_parallel}: {level:.0} dB"
        );
    }
}

#[test]
fn broken_input_is_survived() {
    let mut eq = equalizer(
        BELL,
        Dynamics {
            is_relative: true,
            threshold: Threshold::Automatic {
                offset_db: 0.0,
                knee_scale: 1.0,
            },
            rms_ms: 10.0,
            ..dynamics()
        },
    );
    for bad in [f64::NAN, f64::INFINITY, 1e200, f64::MIN_POSITIVE / 4.0] {
        play(&mut eq, &[bad; 500], 100);
        let sound = noise(7, 96_000);
        let out = play(&mut eq, &sound, 512);
        assert!(out[48_000..].iter().all(|x| x.abs() < 2.0), "after {bad}");
        // and it still does its work
        assert!(out[48_000..] != sound[48_000..], "after {bad}");
    }
}

#[test]
fn a_mono_track_sounds_like_the_same_sound_in_stereo() {
    let sound = noise(9, 20_000);
    let mono = play(&mut equalizer(BELL, dynamics()), &sound, 512);
    let mut eq = equalizer(BELL, dynamics());
    let (mut left, mut right) = (sound.clone(), sound);
    eq.process(&mut [&mut left, &mut right]);
    let worst = mono
        .iter()
        .zip(&left)
        .fold(0.0f64, |m, (a, b)| m.max((a - b).abs()));
    assert!(worst < 1e-12, "{worst:e}");
}

/// How far the gain moves for a steady sound of these levels on the left and right.
fn movement(link: Link, left: f64, right: f64, rms_ms: f64) -> f64 {
    let settings = Dynamics {
        link,
        rms_ms,
        rms_mix: 1.0,
        threshold: Threshold::Manual(-6.0),
        knee_db: 6.0,
        filter: FilterSpec {
            kind: FilterType::FlatGain,
            ..FilterSpec::default()
        },
        ..dynamics()
    };
    let mut eq = equalizer(BELL, settings);
    let (mut l, mut r) = (vec![left; 48_000], vec![right; 48_000]);
    eq.process(&mut [&mut l, &mut r]);
    eq.movement(0)
}

#[test]
fn two_channels_make_one_level_as_asked() {
    use Link::*;
    for rms_ms in [0.0, 10.0] {
        let of = |link, l, r| movement(link, l, r, rms_ms);
        let centre = of(Sum, 0.3, 0.3);
        assert!(centre < -1.0 && centre > -17.0, "{centre}");
        for link in [Average, Maximum] {
            assert!((of(link, 0.3, 0.3) - centre).abs() < 1e-9, "{link:?}");
        }
        // the same power on one side only
        let side = 0.3 * 2f64.sqrt();
        assert!((of(Sum, side, 0.0) - centre).abs() < 1e-9);
        let louder = of(Sum, side, side);
        assert!(louder < centre);
        assert!((of(Average, side, 0.0) - 0.5 * louder).abs() < 1e-9);
        assert!((of(Maximum, side, 0.0) - louder).abs() < 1e-9);
        // left and right are alike
        for link in Link::ALL {
            assert_eq!(of(link, 0.1, 0.4), of(link, 0.4, 0.1));
        }
    }
}

/// The loudest tone far below the one that plays, in dB relative to it. A gain that moves with the
/// waves of a high tone makes its harmonics, which come back from half of the sample rate.
#[cfg(not(feature = "reference-detectors"))]
fn false_tone_db(hz: f64, attack_ms: f64, release_ms: f64) -> f64 {
    const N: usize = 1 << 14;
    let hz = (hz * N as f64 / FS).round() * FS / N as f64;
    let spec = FilterSpec {
        frequency_hz: hz,
        q: 1.0,
        gain_db: 0.0,
        ..BELL
    };
    let mut eq = equalizer(
        spec,
        Dynamics {
            target_db: -12.0,
            threshold: Threshold::Manual(-16.0),
            knee_db: 6.0,
            attack_ms,
            release_ms,
            filter: FilterSpec {
                kind: FilterType::BandPass,
                ..spec
            },
            ..dynamics()
        },
    );
    let tone: Vec<f64> = (0..2 * N)
        .map(|i| 0.3 * (std::f64::consts::TAU * hz * i as f64 / FS).sin())
        .collect();
    let out = play(&mut eq, &tone, 64);
    let mut out: Vec<f64> = out[N..]
        .iter()
        .enumerate()
        .map(|(i, x)| {
            let a = std::f64::consts::TAU * i as f64 / N as f64;
            let window = 0.358_75 - 0.488_29 * a.cos() + 0.141_28 * (2.0 * a).cos()
                - 0.011_68 * (3.0 * a).cos();
            x * window
        })
        .collect();
    let fft = realfft::RealFftPlanner::<f64>::new().plan_fft_forward(N);
    let mut spectrum = fft.make_output_vec();
    fft.process(&mut out, &mut spectrum).unwrap();
    let levels: Vec<f64> = spectrum.iter().map(|c| c.norm()).collect();
    let most = |x: &[f64]| x.iter().copied().fold(0.0, f64::max);
    let below = (0.8 * hz * N as f64 / FS) as usize;
    20.0 * (most(&levels[..below]) / most(&levels)).log10()
}

#[cfg(not(feature = "reference-detectors"))]
#[test]
fn fast_gains_make_no_false_tones() {
    // Measured: -63, -77 and -94 dB at worst. With detectors that only see the samples, it was -10,
    // -49 and -67
    for (attack, release, limit) in [(0.0, 0.0, -60.0), (0.5, 5.0, -73.0), (1.0, 20.0, -90.0)] {
        let tones = [8300.0, 11_000.0, 15_000.0, 16_300.0, 19_300.0];
        let worst = tones.map(|hz| false_tone_db(hz, attack, release));
        println!("{attack} and {release} ms: {worst:.0?}");
        assert!(worst.iter().all(|db| *db < limit), "{worst:?}");
    }
}
