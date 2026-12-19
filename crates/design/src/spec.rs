// SPDX-License-Identifier: AGPL-3.0-only
//! What the user asks for: type, slope, frequency, gain and Q, with the meaning each has.

/// The accepted filter frequency. Values above Nyquist are meaningful: a bell at 30 kHz still
/// shapes the top of a 48 kHz signal.
pub const FREQUENCY_RANGE_HZ: (f64, f64) = (10.0, 160_000.0);
/// The accepted filter gain.
pub const GAIN_RANGE_DB: (f64, f64) = (-30.0, 30.0);
/// The accepted Q.
pub const Q_RANGE: (f64, f64) = (0.025, 25.0);

/// The filter types.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FilterType {
    /// Bell: `gain` at `frequency`, unity far away. At 12 dB/octave Q is `f0` over the width
    /// between the half-gain (in dB) points. Steeper bells are flat-topped, with those edges.
    Peak,
    /// `gain` below `frequency`, unity above; half the gain (in dB) at `frequency`.
    LowShelf,
    /// Unity below `frequency`. At Q 0.7071 the response is Butterworth, -3 dB at `frequency`.
    LowPass,
    /// `gain` above `frequency`, unity below; half the gain (in dB) at `frequency`.
    HighShelf,
    /// Unity above `frequency`. At Q 0.7071 the response is Butterworth, -3 dB at `frequency`.
    HighPass,
    /// A null at `frequency`; Q sets the width.
    Notch,
    /// Unity at `frequency`, falling on both sides; Q sets the width.
    BandPass,
    /// `-gain/2` below `frequency`, `+gain/2` above.
    TiltShelf,
    /// A straight line on a logarithmic frequency axis through 0 dB at `frequency`, rising by
    /// about `gain / 4` dB per octave. Slope and Q do not apply.
    FlatTilt,
    /// Unity magnitude; the phase turns around `frequency`.
    AllPass,
    /// `gain` at every frequency. Frequency, slope and Q do not apply.
    FlatGain,
}

impl FilterType {
    /// Every type, in the order of the reference's host parameter.
    pub const ALL: [Self; 11] = [
        Self::Peak,
        Self::LowShelf,
        Self::LowPass,
        Self::HighShelf,
        Self::HighPass,
        Self::Notch,
        Self::BandPass,
        Self::TiltShelf,
        Self::FlatTilt,
        Self::AllPass,
        Self::FlatGain,
    ];

    /// Whether `gain` changes the response.
    pub const fn has_gain(self) -> bool {
        matches!(
            self,
            Self::Peak
                | Self::LowShelf
                | Self::HighShelf
                | Self::TiltShelf
                | Self::FlatTilt
                | Self::FlatGain
        )
    }

    /// Whether the slope changes the response.
    pub const fn has_slope(self) -> bool {
        !matches!(self, Self::FlatTilt | Self::FlatGain)
    }

    /// The gentlest slope the type exists at: a bell, notch or band pass has two sides.
    pub const fn min_slope(self) -> Slope {
        match self {
            Self::Peak | Self::Notch | Self::BandPass => Slope::Db12,
            _ => Slope::Db6,
        }
    }
}

/// The available slopes, named by their asymptote in dB per octave.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[allow(missing_docs)]
pub enum Slope {
    Db6,
    Db12,
    Db24,
    Db36,
    Db48,
    Db72,
    Db96,
}

impl Slope {
    /// Every slope, gentlest first.
    pub const ALL: [Self; 7] = [
        Self::Db6,
        Self::Db12,
        Self::Db24,
        Self::Db36,
        Self::Db48,
        Self::Db72,
        Self::Db96,
    ];

    /// The order of the filter: 6 dB per octave each.
    pub const fn order(self) -> usize {
        match self {
            Self::Db6 => 1,
            Self::Db12 => 2,
            Self::Db24 => 4,
            Self::Db36 => 6,
            Self::Db48 => 8,
            Self::Db72 => 12,
            Self::Db96 => 16,
        }
    }
}

/// One filter, completely described.
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(missing_docs)]
pub struct FilterSpec {
    pub kind: FilterType,
    pub slope: Slope,
    pub frequency_hz: f64,
    pub gain_db: f64,
    pub q: f64,
}

impl Default for FilterSpec {
    fn default() -> Self {
        Self {
            kind: FilterType::Peak,
            slope: Slope::Db12,
            frequency_hz: 1000.0,
            gain_db: 0.0,
            q: std::f64::consts::FRAC_1_SQRT_2,
        }
    }
}

impl FilterSpec {
    /// The same filter with every value inside its range. A value that is not a number becomes
    /// the default, so a design never receives one. A slope the type does not exist at becomes
    /// the gentlest one it does (the reference passes the signal through unchanged instead).
    #[must_use]
    pub fn sanitized(self) -> Self {
        let default = Self::default();
        let keep = |x: f64, (lo, hi): (f64, f64), or: f64| {
            if x.is_nan() { or } else { x.clamp(lo, hi) }
        };
        Self {
            kind: self.kind,
            slope: self.slope.max(self.kind.min_slope()),
            frequency_hz: keep(self.frequency_hz, FREQUENCY_RANGE_HZ, default.frequency_hz),
            gain_db: keep(self.gain_db, GAIN_RANGE_DB, default.gain_db),
            q: keep(self.q, Q_RANGE, default.q),
        }
    }

    /// Whether the filter can run beside others instead of after them: a gentle bell or shelf.
    pub fn has_parallel_form(&self) -> bool {
        match self.kind {
            FilterType::Peak => self.slope <= Slope::Db24,
            FilterType::LowShelf | FilterType::HighShelf => self.slope <= Slope::Db12,
            _ => false,
        }
    }

    /// Whether going to `other` needs another arrangement of sections, not just other values.
    pub fn layout_differs(&self, other: &Self) -> bool {
        self.kind != other.kind || (self.kind.has_slope() && self.slope != other.slope)
    }
}

/// Linear amplitude of a gain in decibels.
pub fn db_to_gain(db: f64) -> f64 {
    (db * (std::f64::consts::LOG2_10 / 20.0)).exp2()
}
