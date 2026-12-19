// SPDX-License-Identifier: AGPL-3.0-only
//! Presets as files. `docs/preset-format.md` describes the format.
//!
//! Presets of ZL Equalizer 2 can be read, too, as far as both equalizers mean the same.

use serde_json::{Map, Value, json};
use std::path::Path;
use tonal_alloy_dsp::BAND_COUNT as BANDS;
use tonal_alloy_protocol::params::*;

/// The values of all parameters.
pub type Values = [f64; COUNT];

const OFF: f64 = 0.0;
const ON: f64 = 2.0;

/// What files are called, without the dot.
pub const EXTENSION: &str = "tonalalloy";
const FORMAT: &str = "Tonal Alloy preset";
/// Goes up only when an older editor would misunderstand newer files. New settings do not need
/// that: they are reported as unknown.
const VERSION: u64 = 1;
/// No preset is nearly as long.
const MAX_BYTES: u64 = 16 << 20;

/// What a file contains.
#[derive(Debug, PartialEq)]
pub struct Preset {
    /// A value for every parameter except the bypass of the equalizer, which belongs to the
    /// comparison by ear and not to the sound.
    pub changes: Vec<(usize, f64)>,
    /// How many bands it has.
    pub bands: usize,
    /// What could not be taken over, for the user.
    pub notes: Vec<String>,
}

/// The settings as the text of a file.
pub fn write(values: &Values) -> String {
    let mut root = Map::new();
    root.insert("format".into(), FORMAT.into());
    root.insert("version".into(), VERSION.into());
    for i in (0..of_band(0, 0)).filter(|i| *i != BYPASS) {
        // newer than the format: without them, older editors have nothing to report
        if i < PARALLEL || values[i] != param(i).field.default {
            insert(&mut root, param(i), values[i]);
        }
    }
    let bands = (0..BANDS).filter(|b| values[of_band(*b, STATE)] != OFF);
    let bands = bands.map(|b| {
        let mut band = Map::new();
        band.insert("Band".into(), json!(b + 1));
        let is_static = values[of_band(b, DYNAMICS)] == OFF;
        for field in 0..FIELDS {
            let i = of_band(b, field);
            let p = param(i);
            // a static band is shorter without the dynamics that nobody has touched
            if field < DYNAMICS || !is_static || values[i] != p.field.default {
                insert(&mut band, p, values[i]);
            }
        }
        Value::Object(band)
    });
    root.insert("Bands".into(), bands.collect());
    let mut text = serde_json::to_string_pretty(&root).expect("names and numbers have a text form");
    text.push('\n');
    text
}

fn insert(object: &mut Map<String, Value>, p: Param, plain: f64) {
    let value = match p.field.range {
        Range::Choice(_) => p.format(plain).into(),
        _ => plain.into(),
    };
    object.insert(p.field.name.into(), value);
}

/// Reads the text of a file. The error is a sentence for the user.
///
/// # Errors
/// If it is not a preset, or damaged.
pub fn read(text: &str) -> Result<Preset, String> {
    // Windows Notepad of old puts a mark in front
    let text = text.trim_start_matches('\u{feff}');
    let root: Value = serde_json::from_str(text)
        .map_err(|e| format!("This is not a preset, or it is damaged: {e}."))?;
    let version = root["version"].as_u64();
    match (root["format"].as_str(), version) {
        (Some(FORMAT), Some(VERSION)) => read_ours(&root),
        (Some(FORMAT), Some(v)) if v > VERSION => {
            Err("This preset needs a newer version of Tonal Alloy.".into())
        }
        (Some("ZLEqualizerPreset"), Some(1)) => read_zl(&root["state"]),
        (Some("ZLEqualizerPreset"), _) => {
            Err("This version of ZL Equalizer 2 presets is not known.".into())
        }
        _ => Err("This is not a preset of Tonal Alloy or ZL Equalizer 2.".into()),
    }
}

/// Everything as it starts, for what a file leaves out.
fn defaults() -> [f64; COUNT] {
    std::array::from_fn(|i| param(i).field.default)
}

fn finish(values: &Values, notes: Vec<String>) -> Preset {
    let bands = 0..BANDS;
    Preset {
        changes: (0..COUNT)
            .filter(|i| *i != BYPASS)
            .map(|i| (i, values[i]))
            .collect(),
        bands: bands.filter(|b| values[of_band(*b, STATE)] != OFF).count(),
        notes,
    }
}

// ---- our own

fn read_ours(root: &Value) -> Result<Preset, String> {
    let (mut values, mut notes) = (defaults(), Vec::new());
    let known = ["format", "version", "Bands", "Bypass"];
    for (name, value) in root.as_object().into_iter().flatten() {
        if !known.contains(&name.as_str()) {
            take(&mut values, &mut notes, None, name, value);
        }
    }
    let Some(bands) = root["Bands"].as_array() else {
        return Err("This preset has no list of bands, so it is damaged.".into());
    };
    let mut seen = [false; BANDS];
    for entry in bands {
        let number = entry["Band"].as_u64().and_then(|n| usize::try_from(n).ok());
        let (Some(band), Some(entry)) = (number.and_then(|n| n.checked_sub(1)), entry.as_object())
        else {
            return Err("A band in this preset has no number, so it is damaged.".into());
        };
        if band >= BANDS {
            notes.push(format!("Band {}: there are only {BANDS} bands.", band + 1));
            continue;
        }
        if std::mem::replace(&mut seen[band], true) {
            return Err(format!(
                "This preset has band {} twice, so it is damaged.",
                band + 1
            ));
        }
        // written by hand, a band without a state is meant to be heard
        values[of_band(band, STATE)] = ON;
        for (name, value) in entry.iter().filter(|(n, _)| *n != "Band") {
            take(&mut values, &mut notes, Some(band), name, value);
        }
    }
    Ok(finish(&values, notes))
}

/// Takes over one setting, or says why not.
fn take(
    values: &mut Values,
    notes: &mut Vec<String>,
    band: Option<usize>,
    name: &str,
    value: &Value,
) {
    let mut places = match band {
        None => 0..of_band(0, 0),
        Some(b) => of_band(b, 0)..of_band(b + 1, 0),
    };
    let place = band.map_or(String::new(), |b| format!("Band {}: ", b + 1));
    let Some(index) = places.find(|i| param(*i).field.name == name) else {
        return notes.push(format!("{place}\"{name}\" is not known to this version."));
    };
    let p = param(index);
    let plain = match (p.field.range, value) {
        (Range::Choice(_), Value::String(text)) => p.parse(text),
        (Range::Linear(..) | Range::Log(..) | Range::Shifted(..), Value::Number(n)) => n.as_f64(),
        _ => None,
    };
    let Some(plain) = plain else {
        return notes.push(format!("{place}{name} cannot be {value}."));
    };
    values[index] = p.legal(plain);
    if values[index] != plain {
        let used = p.format(values[index]);
        notes.push(format!(
            "{place}{name} cannot be {value}. It is {used} now."
        ));
    }
}

// ---- ZL Equalizer 2

/// The settings with the same meaning, by the beginning of the upstream identifier, which the
/// number of the band follows. The choices are in the same order.
const ZL_BAND: [(&str, usize); 26] = [
    ("filter_status", STATE),
    ("filter_type", TYPE),
    ("order", SLOPE),
    ("lr_mode", CHANNELS),
    ("freq", FREQUENCY),
    ("gain", GAIN),
    ("q", Q),
    ("target_gain", TARGET_GAIN),
    ("threshold_mode", THRESHOLD_MODE),
    ("threshold_reference", THRESHOLD_REFERENCE),
    ("absolute_threshold", THRESHOLD),
    ("relative_threshold", RELATIVE_THRESHOLD),
    ("auto_threshold_offset", THRESHOLD_OFFSET),
    ("knee_width", KNEE),
    ("auto_knee_scale", KNEE_SCALE),
    ("attack", ATTACK),
    ("release", RELEASE),
    ("dynamic_smooth", SMOOTHNESS),
    ("dynamic_rms_length", RMS_LENGTH),
    ("dynamic_rms_mix", RMS_MIX),
    ("side_lr_mode", DETECTOR_CHANNELS),
    ("side_link", DETECTOR_FILTER),
    ("side_filter_type", DETECTOR_TYPE),
    ("side_order", DETECTOR_SLOPE),
    ("side_freq", DETECTOR_FREQUENCY),
    ("side_q", DETECTOR_Q),
];
const ZL_GLOBAL: [(&str, usize); 4] = [
    ("total_output_gain", OUTPUT_GAIN),
    ("total_gain_scale", GAIN_SCALE),
    ("total_phase_flip", INVERT),
    ("total_lookahead", LOOKAHEAD),
];

fn read_zl(state: &Value) -> Result<Preset, String> {
    let nodes = state["children"].as_array();
    let parameters = nodes.into_iter().flatten().find(|n| {
        // the second name is that of earlier versions
        matches!(n["type"].as_str(), Some("Para" | "ZLEqualizerParameters"))
    });
    let Some(parameters) = parameters.and_then(|p| p["children"].as_array()) else {
        return Err("This ZL Equalizer 2 preset has no settings, so it is damaged.".into());
    };
    let get = |id: &str| -> Option<f64> {
        let node = parameters
            .iter()
            .find(|n| n["properties"]["id"].as_str() == Some(id))?;
        let value = match &node["properties"]["value"] {
            Value::Number(n) => n.as_f64()?,
            // upstream writes every number as a text
            Value::String(text) => text.trim().parse().ok()?,
            _ => return None,
        };
        // single precision makes 123.40000152587891 of 123.4; no setting there has finer steps
        Some((value * 1e3).round() / 1e3)
    };
    let is_on = |id: &str| get(id).is_some_and(|v| v >= 0.5);

    let (mut values, mut notes) = (defaults(), Vec::new());
    for (id, index) in ZL_GLOBAL {
        if let Some(value) = get(id) {
            values[index] = param(index).legal(value);
        }
    }
    // one switch for all bands there
    let is_external = is_on("total_external_side");
    for band in 0..BANDS {
        let is_dynamic = is_on(&format!("dynamic_on{band}"));
        // settings of dynamics that are off are left over from an earlier use
        let fields = ZL_BAND
            .into_iter()
            .filter(|(_, f)| is_dynamic || *f < DYNAMICS);
        for (id, field) in fields {
            if let Some(value) = get(&format!("{id}{band}")) {
                let index = of_band(band, field);
                values[index] = param(index).legal(value);
            }
        }
        if values[of_band(band, STATE)] == OFF {
            // what is left of a deleted band is of no use
            for i in of_band(band, 0)..of_band(band + 1, 0) {
                values[i] = param(i).field.default;
            }
            continue;
        }
        let number = band + 1;
        if is_dynamic {
            let is_bypassed = is_on(&format!("dynamic_bypass{band}"));
            values[of_band(band, DYNAMICS)] = if is_bypassed { 1.0 } else { 2.0 };
            values[of_band(band, DETECTOR_SOURCE)] = f64::from(u8::from(is_external));
        }
        let is_pass = matches!(values[of_band(band, TYPE)] as usize, 2 | 4);
        let scale = get(&format!("pass_scale_v{band}")).unwrap_or(100.0);
        if is_pass && is_on(&format!("pass_scale_on{band}")) && scale != 100.0 {
            notes.push(format!(
                "Band {number} is a pass filter at {scale} % strength there. Here it has full \
                 strength."
            ));
        }
    }
    match get("total_filter_structure").unwrap_or(0.0) as usize {
        2 => values[PARALLEL] = 1.0,
        3 => notes.push(phase_note("matched")),
        4 => notes.push(phase_note("mixed")),
        5 => {
            // its window is as long as our kernels at the middle setting, which is the default
            values[PHASE] = 1.0;
            notes.push(
                "The phase mode is \"zero phase\" there. Here it is linear phase, also \
                 for low frequencies."
                    .into(),
            );
        }
        // minimum phase and state variable sound the same
        _ => {}
    }
    if is_on("total_static_gain") {
        values[COMPENSATION] = 1.0;
        notes.push(
            "Static gain compensation is on there. Here it is loudness compensation, which \
             estimates the loudness in another way."
                .into(),
        );
    }
    if is_on("total_auto_gain") {
        notes.push(
            "Auto gain compensation is on there. Here no gain follows the sound. Match Loudness in \
             the Compare menu sets a fixed one."
                .into(),
        );
    }
    let part = param(of_band(0, CHANNELS)).format(get("total_output_stereo").unwrap_or(0.0));
    if part != "Stereo" {
        notes.push(format!(
            "Only the {} signal is let through there. Here everything is.",
            part.to_lowercase()
        ));
    }
    Ok(finish(&values, notes))
}

fn phase_note(mode: &str) -> String {
    format!("The phase mode is \"{mode} phase\" there. Here it is minimum phase.")
}

// ---- files

/// Reads a preset file. The error is a sentence for the user.
///
/// # Errors
/// If it is not a preset, or damaged.
pub fn load(path: &Path) -> Result<Preset, String> {
    let cannot = |e: std::io::Error| format!("The file cannot be read: {e}.");
    if std::fs::metadata(path).map_err(cannot)?.len() > MAX_BYTES {
        return Err("This file is much too large for a preset.".into());
    }
    let bytes = std::fs::read(path).map_err(cannot)?;
    let text = String::from_utf8(bytes).map_err(|_| "This is not a preset.")?;
    read(&text)
}

/// Writes a preset file. One that exists is replaced only when the new one is complete.
///
/// # Errors
/// If the system refuses.
pub fn save(path: &Path, values: &Values) -> std::io::Result<()> {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.tmp", std::process::id()));
    let temporary = path.with_file_name(name);
    let result =
        std::fs::write(&temporary, write(values)).and_then(|()| std::fs::rename(&temporary, path));
    if result.is_err() {
        // it may not exist at all
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

/// A file name out of the name of a track. Empty if nothing is left of it.
pub fn file_name(track: &str) -> String {
    let allowed = |c: char| !c.is_control() && !r#"<>:"/\|?*"#.contains(c);
    let name: String = track.chars().filter(|c| allowed(*c)).take(80).collect();
    // Windows does not like names that start or end like this
    name.trim_matches([' ', '.']).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    const BYPASSED: f64 = 1.0;

    fn apply(preset: &Preset) -> Values {
        let mut values = defaults();
        for (i, v) in &preset.changes {
            values[*i] = *v;
        }
        values
    }

    /// Every parameter at a value that is no default, with as many digits as there are.
    fn unusual() -> Values {
        let mut values = defaults();
        for i in (0..COUNT).filter(|i| *i != BYPASS) {
            let p = param(i);
            values[i] = p.to_plain((i as f64 * 0.618_034).fract());
        }
        for band in 0..BANDS {
            values[of_band(band, STATE)] = [ON, BYPASSED][band % 2];
        }
        values
    }

    #[test]
    fn everything_comes_back_exactly() {
        let values = unusual();
        let preset = read(&write(&values)).unwrap();
        assert_eq!(apply(&preset), values);
        assert_eq!((preset.bands, preset.notes.len()), (BANDS, 0));
        let empty = read(&write(&defaults())).unwrap();
        assert_eq!((apply(&empty), empty.bands), (defaults(), 0));
    }

    /// Users keep their files: this one must be readable for ever.
    #[test]
    fn the_format_never_changes() {
        let text = include_str!("../tests/presets/version-1.tonalalloy");
        let preset = read(text).unwrap();
        assert_eq!((preset.bands, &preset.notes), (2, &Vec::new()));
        let values = apply(&preset);
        let band = |b: usize| -> [f64; 7] { std::array::from_fn(|f| values[of_band(b, f)]) };
        assert_eq!(band(0), [ON, 4.0, 4.0, 0.0, 30.5, 0.0, 0.707]);
        assert_eq!(band(4), [BYPASSED, 0.0, 1.0, 4.0, 3150.25, -4.5, 2.0]);
        assert_eq!(values[..4], [0.0, -1.5, 80.0, 1.0]);
        // and this is still how it is written
        assert_eq!(write(&values), text.replace('\r', ""));
    }

    /// The choices are in the files by name, so the names must stay.
    #[test]
    fn the_names_of_choices_never_change() {
        let names = |field| match param(of_band(0, field)).field.range {
            Range::Choice(names) => names.join(", "),
            _ => unreachable!(),
        };
        assert_eq!(names(STATE), "Off, Bypassed, On");
        assert_eq!(
            names(TYPE),
            "Bell, Low Shelf, Low Pass, High Shelf, High Pass, Notch, Band Pass, Tilt Shelf, \
             Flat Tilt, All Pass, Flat Gain"
        );
        assert_eq!(
            names(SLOPE),
            "6 dB/oct, 12 dB/oct, 24 dB/oct, 36 dB/oct, 48 dB/oct, 72 dB/oct, 96 dB/oct"
        );
        assert_eq!(names(CHANNELS), "Stereo, Left, Right, Mid, Side");
        assert_eq!(names(DYNAMICS), "Off, Bypassed, On");
        assert_eq!(names(THRESHOLD_MODE), "Manual, Automatic");
        assert_eq!(names(THRESHOLD_REFERENCE), "Absolute, Relative");
        assert_eq!(names(DETECTOR_SOURCE), "Internal, External");
        assert_eq!(names(DETECTOR_FILTER), "Own, Like Band");
        assert_eq!(names(DETECTOR_LINK), "Sum, Average, Maximum");
        assert_eq!(
            names(DETECTOR_TYPE),
            "Band Pass, Low Pass, High Pass, Everything"
        );
    }

    #[test]
    fn a_preset_leaves_the_bypass_alone() {
        let mut values = defaults();
        values[BYPASS] = 1.0;
        let text = write(&values);
        assert!(!text.contains("Bypass"));
        let changes = read(&text).unwrap().changes;
        assert!(changes.iter().all(|(i, _)| *i != BYPASS));
        assert_eq!(changes.len(), COUNT - 1);
    }

    #[test]
    fn what_is_left_out_unknown_or_impossible() {
        let text = r#"{"format": "Tonal Alloy preset", "version": 1, "Sparkle": 3, "Bands": [
            {"Band": 2, "Frequency": 80},
            {"Band": 3, "Gain": 99, "Type": "Wobble", "Q": "wide", "Shine": -20},
            {"Band": 25}]}"#;
        let preset = read(&format!("\u{feff}{text}")).unwrap();
        assert_eq!(
            preset.notes,
            [
                "\"Sparkle\" is not known to this version.",
                "Band 3: Gain cannot be 99. It is 30.00 now.",
                "Band 3: Type cannot be \"Wobble\".",
                "Band 3: Q cannot be \"wide\".",
                "Band 3: \"Shine\" is not known to this version.",
                "Band 25: there are only 24 bands.",
            ]
        );
        assert_eq!(preset.bands, 2);
        let values = apply(&preset);
        let expected = [ON, 0.0, 1.0, 0.0, 80.0, 0.0, defaults()[of_band(1, Q)]];
        assert_eq!(values[of_band(1, 0)..of_band(1, DYNAMICS)], expected);
    }

    #[test]
    fn files_that_are_no_presets_are_refused() {
        let ours = |rest: &str| format!(r#"{{"format": "Tonal Alloy preset", {rest}}}"#);
        for (text, part) in [
            (String::new(), "damaged"),
            ("[1, 2]".into(), "not a preset of"),
            (
                r#"{"format": "other", "version": 1}"#.into(),
                "not a preset of",
            ),
            (ours(r#""version": 2, "Bands": []"#), "newer version"),
            (ours(r#""version": 1"#), "damaged"),
            (ours(r#""version": 1, "Bands": [{"Gain": 1}]"#), "no number"),
            (ours(r#""version": 1, "Bands": [{"Band": 0}]"#), "no number"),
            (ours(r#""version": 1, "Bands": [7]"#), "no number"),
            (
                ours(r#""version": 1, "Bands": [{"Band": 4}, {"Band": 4}]"#),
                "band 4 twice",
            ),
            (
                r#"{"format": "ZLEqualizerPreset", "version": 2}"#.into(),
                "not known",
            ),
            (
                r#"{"format": "ZLEqualizerPreset", "version": 1}"#.into(),
                "damaged",
            ),
        ] {
            let problem = read(&text).unwrap_err();
            assert!(problem.contains(part), "{text}: {problem}");
        }
    }

    /// Upstream's form: a tree of nodes, with plain values in single precision.
    fn zl(node: &str, settings: &[(&str, Value)]) -> String {
        let settings = settings.iter().map(|(id, value)| {
            json!({"type": "PARAM", "properties": {"id": id, "value": value}, "children": []})
        });
        let settings: Vec<_> = settings.collect();
        let other = json!({"type": "State", "properties": {}, "children": []});
        let para = json!({"type": node, "properties": {}, "children": settings});
        let state = json!({"type": "ParaState", "properties": {}, "children": [other, para]});
        json!({"format": "ZLEqualizerPreset", "version": 1, "state": state}).to_string()
    }

    #[test]
    fn presets_of_zl_equalizer_2_are_translated() {
        let single = |x: f32| json!(f64::from(x));
        let settings = [
            ("total_output_gain", single(-2.35)),
            ("total_gain_scale", single(150.0)),
            ("total_phase_flip", json!(1.0)),
            ("total_bypass", json!(1.0)),
            ("filter_status0", json!(2.0)),
            ("filter_type0", json!(0.0)),
            ("freq0", single(123.4)),
            ("gain0", single(-6.21)),
            ("q0", single(0.707)),
            // upstream writes every number as a text
            ("filter_status23", json!("1.0")),
            ("filter_type23", json!("3.0")),
            ("order23", json!("4.0")),
            ("lr_mode23", json!("4.0")),
            ("freq23", json!("12345.599609375")),
            // deleted
            ("filter_status5", json!(0.0)),
            ("freq5", json!(50.0)),
            ("dynamic_on5", json!(1.0)),
        ];
        for node in ["Para", "ZLEqualizerParameters"] {
            let preset = read(&zl(node, &settings)).unwrap();
            assert_eq!((preset.bands, &preset.notes), (2, &Vec::new()));
            let mut expected = defaults();
            expected[OUTPUT_GAIN] = -2.35;
            expected[GAIN_SCALE] = 150.0;
            expected[INVERT] = 1.0;
            let first = [ON, 0.0, 1.0, 0.0, 123.4, -6.21, 0.707];
            expected[of_band(0, 0)..of_band(0, DYNAMICS)].copy_from_slice(&first);
            let last = [
                BYPASSED,
                3.0,
                4.0,
                4.0,
                12_345.6,
                0.0,
                defaults()[of_band(0, Q)],
            ];
            expected[of_band(23, 0)..of_band(23, DYNAMICS)].copy_from_slice(&last);
            assert_eq!(apply(&preset), expected);
        }
    }

    #[test]
    fn dynamics_of_zl_equalizer_2_are_translated() {
        let settings = [
            ("total_external_side", json!("1.0")),
            ("filter_status0", json!("2.0")),
            ("dynamic_on0", json!("1.0")),
            ("target_gain0", json!("-6.5")),
            ("threshold_mode0", json!("0.0")),
            ("absolute_threshold0", json!("-32.1")),
            ("attack0", json!("12.34")),
            ("side_link0", json!("0.0")),
            ("side_freq0", json!("250.0")),
            ("filter_status1", json!("2.0")),
            ("dynamic_on1", json!("1.0")),
            ("dynamic_bypass1", json!("1.0")),
            // left over from when it was dynamic
            ("filter_status2", json!("2.0")),
            ("target_gain2", json!("9.0")),
        ];
        let preset = read(&zl("Para", &settings)).unwrap();
        assert!(preset.notes.is_empty());
        let values = apply(&preset);
        let of = |band, field| values[of_band(band, field)];
        for (field, value) in [
            (DYNAMICS, 2.0),
            (TARGET_GAIN, -6.5),
            (THRESHOLD_MODE, 0.0),
            (THRESHOLD, -32.1),
            (ATTACK, 12.34),
            (DETECTOR_FILTER, 0.0),
            (DETECTOR_FREQUENCY, 250.0),
            (DETECTOR_SOURCE, 1.0),
            (RELEASE, 500.0),
        ] {
            assert_eq!(of(0, field), value, "{}", param(of_band(0, field)).name());
        }
        assert_eq!(of(1, DYNAMICS), 1.0);
        assert_eq!((of(2, DYNAMICS), of(2, TARGET_GAIN)), (0.0, 0.0));
    }

    /// Static bands stay as short as they were, and lose nothing.
    #[test]
    fn dynamics_are_written_where_there_are_any() {
        let mut values = defaults();
        values[of_band(0, STATE)] = ON;
        assert!(!write(&values).contains("Attack"));
        values[of_band(0, ATTACK)] = 3.0;
        let text = write(&values);
        assert!(text.contains("\"Attack\": 3.0") && !text.contains("Release"));
        assert_eq!(apply(&read(&text).unwrap()), values);
        values[of_band(0, DYNAMICS)] = ON;
        let text = write(&values);
        assert!(text.contains("Release") && text.contains("Detector Q"));
        assert_eq!(apply(&read(&text).unwrap()), values);
    }

    /// Made by ZL Equalizer 2 itself, through `tools/null-test`.
    #[test]
    fn a_real_preset_of_zl_equalizer_2_is_read() {
        let text = include_str!("../tests/presets/zl-equalizer-2.json");
        let preset = read(text).unwrap();
        assert_eq!((preset.bands, &preset.notes), (5, &Vec::new()));
        let values = apply(&preset);
        assert_eq!(values[OUTPUT_GAIN], -4.06);
        for (band, expected) in [
            (2, [2.0, 5.0, 5.0, 2.0, 8493.7, 29.23, 4.603]),
            (10, [2.0, 4.0, 4.0, 1.0, 1090.8, 9.14, 2.768]),
            (17, [2.0, 10.0, 1.0, 1.0, 37.4, 8.55, 0.148]),
            (19, [2.0, 2.0, 0.0, 2.0, 204.7, -29.09, 0.314]),
            (21, [2.0, 4.0, 4.0, 1.0, 2149.7, 29.34, 0.097]),
        ] {
            assert_eq!(values[of_band(band, 0)..of_band(band, DYNAMICS)], expected);
        }
    }

    #[test]
    fn the_parallel_form_is_kept() {
        for (structure, is_parallel) in [("0.0", 0.0), ("1.0", 0.0), ("2.0", 1.0)] {
            let settings = [("total_filter_structure", json!(structure))];
            let preset = read(&zl("Para", &settings)).unwrap();
            assert!(preset.notes.is_empty());
            let values = apply(&preset);
            assert_eq!(values[PARALLEL], is_parallel);
            let text = write(&values);
            assert_eq!(text.contains("Parallel Form"), is_parallel == 1.0);
            assert_eq!(apply(&read(&text).unwrap()), values);
        }
    }

    #[test]
    fn zero_phase_becomes_linear() {
        let settings = [("total_filter_structure", json!("5.0"))];
        let values = apply(&read(&zl("Para", &settings)).unwrap());
        assert_eq!((values[PHASE], values[RESOLUTION]), (1.0, 1.0));
        let text = write(&values);
        assert!(text.contains("\"Phase\": \"Linear\"") && !text.contains("Resolution"));
        assert_eq!(apply(&read(&text).unwrap()), values);
    }

    #[test]
    fn what_zl_equalizer_2_has_and_we_have_not_is_said() {
        let on = || json!(1.0);
        let settings = [
            ("total_filter_structure", json!(5.0)),
            ("total_auto_gain", on()),
            ("total_static_gain", on()),
            ("total_output_stereo", json!(3.0)),
            ("filter_status0", json!(2.0)),
            ("filter_status2", json!(2.0)),
            ("filter_type2", json!(4.0)),
            ("pass_scale_on2", on()),
            ("pass_scale_v2", json!(50.0)),
            // a bell has no pass scale
            ("filter_status3", json!(2.0)),
            ("pass_scale_on3", on()),
            ("pass_scale_v3", json!(50.0)),
        ];
        let preset = read(&zl("Para", &settings)).unwrap();
        assert_eq!(apply(&preset)[COMPENSATION], 1.0);
        let notes = preset.notes;
        let parts = [
            "Band 3 is a pass filter at 50 %",
            "zero phase",
            "Static gain",
            "Auto gain",
            "Only the mid signal",
        ];
        assert_eq!(notes.len(), parts.len(), "{notes:#?}");
        for (note, part) in notes.iter().zip(parts) {
            assert!(note.contains(part), "{note}");
        }
    }

    #[test]
    fn files_are_written_and_replaced_whole() {
        let folder = std::env::temp_dir().join(format!("tonal-alloy-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("Gesang – weich.tonalalloy");
        for values in [defaults(), unusual()] {
            save(&path, &values).unwrap();
            assert_eq!(apply(&load(&path).unwrap()), values);
        }
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
        assert!(save(&folder.join("none").join("x"), &defaults()).is_err());
        assert!(load(&folder.join("none")).is_err());
        std::fs::write(&path, [0xFF, 0xFE, 0]).unwrap();
        assert!(load(&path).is_err());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn track_names_become_file_names() {
        for (track, name) in [
            ("Vocals", "Vocals"),
            ("Gtr L/R: \"wide\"", "Gtr LR wide"),
            (" ..Bass. ", "Bass"),
            ("???", ""),
        ] {
            assert_eq!(file_name(track), name);
        }
    }
}
