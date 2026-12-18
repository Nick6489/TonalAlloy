// SPDX-License-Identifier: AGPL-3.0-only
//! The parameters, their values and their saved form.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// One host parameter. `id` is what projects and automation refer to: it never changes.
pub struct Param {
    pub id: u32,
    pub name: &'static str,
    pub unit: &'static str,
    pub min: f64,
    pub max: f64,
    pub default: f64,
    pub is_switch: bool,
}

pub const BYPASS: usize = 0;
pub const GAIN: usize = 1;

pub static PARAMS: [Param; 2] = [
    Param {
        id: 0,
        name: "Bypass",
        unit: "",
        min: 0.0,
        max: 1.0,
        default: 0.0,
        is_switch: true,
    },
    Param {
        id: 1,
        name: "Gain",
        unit: "dB",
        min: -30.0,
        max: 30.0,
        default: 0.0,
        is_switch: false,
    },
];

pub fn index_of(id: u32) -> Option<usize> {
    PARAMS.iter().position(|p| p.id == id)
}

impl Param {
    /// The nearest value the parameter can have. Not a number becomes the default.
    pub fn legal(&self, plain: f64) -> f64 {
        if plain.is_nan() {
            self.default
        } else if self.is_switch {
            f64::from(plain >= 0.5)
        } else {
            plain.clamp(self.min, self.max)
        }
    }

    pub fn to_plain(&self, normalized: f64) -> f64 {
        self.legal(self.min + normalized * (self.max - self.min))
    }

    pub fn to_normalized(&self, plain: f64) -> f64 {
        (self.legal(plain) - self.min) / (self.max - self.min)
    }

    /// The value as text, without its unit.
    pub fn format(&self, plain: f64) -> String {
        if self.is_switch {
            return if plain >= 0.5 { "On" } else { "Off" }.into();
        }
        let text = format!("{plain:.2}");
        // a value that rounds to zero has no sign
        if text == "-0.00" { "0.00".into() } else { text }
    }

    /// Reads what [`format`](Self::format) writes, or a user: the unit may follow.
    pub fn parse(&self, text: &str) -> Option<f64> {
        let text = text.trim();
        if self.is_switch {
            return match text.to_ascii_lowercase().as_str() {
                "on" | "1" => Some(1.0),
                "off" | "0" => Some(0.0),
                _ => None,
            };
        }
        let number = text.strip_suffix(self.unit).unwrap_or(text).trim_end();
        let value: f64 = number.parse().ok()?;
        value.is_finite().then(|| self.legal(value))
    }
}

/// A plain value of every parameter, readable and writable from any thread.
pub struct Values([AtomicU64; PARAMS.len()]);

impl Default for Values {
    fn default() -> Self {
        Self(std::array::from_fn(|i| {
            AtomicU64::new(PARAMS[i].default.to_bits())
        }))
    }
}

/// `TALT`, then a version, then pairs of identifier and value, little-endian.
const MAGIC: [u8; 4] = *b"TALT";
const STATE_VERSION: u32 = 1;

impl Values {
    pub fn get(&self, index: usize) -> f64 {
        f64::from_bits(self.0[index].load(Relaxed))
    }

    pub fn set(&self, index: usize, plain: f64) {
        self.0[index].store(PARAMS[index].legal(plain).to_bits(), Relaxed);
    }

    pub fn save(&self) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend(STATE_VERSION.to_le_bytes());
        for (i, p) in PARAMS.iter().enumerate() {
            out.extend(p.id.to_le_bytes());
            out.extend(self.get(i).to_le_bytes());
        }
        out
    }

    /// Takes over a saved state. Parameters it does not know are skipped, and those it lacks
    /// take their default, so older and newer versions read each other. Returns whether this
    /// was a state at all; if not, nothing changed.
    pub fn load(&self, state: &[u8]) -> bool {
        let Some((head, rest)) = state.split_at_checked(8) else {
            return false;
        };
        if head[..4] != MAGIC || rest.len() % 12 != 0 {
            return false;
        }
        let mut values = PARAMS.each_ref().map(|p| p.default);
        for pair in rest.as_chunks::<12>().0 {
            let [a, b, c, d, value @ ..] = *pair;
            if let Some(i) = index_of(u32::from_le_bytes([a, b, c, d])) {
                values[i] = f64::from_le_bytes(value);
            }
        }
        for (i, v) in values.into_iter().enumerate() {
            self.set(i, v);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_never_change() {
        assert_eq!(
            PARAMS.each_ref().map(|p| (p.id, p.name)),
            [(0, "Bypass"), (1, "Gain")]
        );
    }

    #[test]
    fn text_goes_both_ways() {
        let gain = &PARAMS[GAIN];
        assert_eq!(gain.parse(" -6.25 dB "), Some(-6.25));
        assert_eq!(gain.parse("99"), Some(30.0));
        assert_eq!(gain.parse("loud"), None);
        assert_eq!(gain.parse("NaN"), None);
        assert_eq!(gain.format(-0.001), "0.00");
        assert_eq!(gain.parse(&gain.format(12.5)), Some(12.5));
        assert_eq!(PARAMS[BYPASS].parse("On"), Some(1.0));
    }

    #[test]
    fn state_survives_versions_and_garbage() {
        let a = Values::default();
        a.set(GAIN, -7.123_456_789);
        let mut saved = a.save();
        saved.extend(999u32.to_le_bytes());
        saved.extend(5.0f64.to_le_bytes());
        let b = Values::default();
        assert!(b.load(&saved));
        assert_eq!(b.get(GAIN), -7.123_456_789);

        for bad in [
            &b""[..],
            b"TALT",
            b"something else entirely",
            &saved[..saved.len() - 1],
        ] {
            assert!(!b.load(bad));
            assert_eq!(b.get(GAIN), -7.123_456_789);
        }
        assert!(b.load(&saved[..8]));
        assert_eq!(b.get(GAIN), 0.0);
    }
}
