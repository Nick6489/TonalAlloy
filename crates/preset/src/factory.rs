// SPDX-License-Identifier: AGPL-3.0-only
//! Presets that come with the editor: starting points for jobs that take a while to set up.

use crate::{Preset, read};

/// A preset that comes with the editor.
pub struct Factory {
    /// What hosts know it by. It never changes.
    pub id: &'static str,
    /// What it is called.
    pub name: &'static str,
    /// What it is for, for the user.
    pub purpose: &'static str,
    text: &'static str,
}

impl Factory {
    /// Its settings.
    ///
    /// # Panics
    /// Never: a test reads all of them.
    pub fn preset(&self) -> Preset {
        read(self.text).expect("the presets are tested")
    }
}

/// All of them, in the order in which they are shown.
pub static FACTORY: [Factory; 10] = [
    Factory {
        id: "duck",
        name: "Duck Music Under a Voice",
        purpose: "A wide dip around 2 kHz while the sidechain is loud, as much for a voice on one side as for one in the middle. Needs the voice on the sidechain",
        text: include_str!("../factory/duck.tonalalloy"),
    },
    Factory {
        id: "de-esser",
        name: "De-esser",
        purpose: "Turns a bell at 6.5 kHz down when its range is louder than usual for the voice",
        text: include_str!("../factory/de-esser.tonalalloy"),
    },
    Factory {
        id: "de-esser-spectral",
        name: "De-esser, Spectral",
        purpose: "Takes only what whistles out of an S, between about 4 and 12 kHz. Adds latency",
        text: include_str!("../factory/de-esser-spectral.tonalalloy"),
    },
    Factory {
        id: "boomy-voice",
        name: "Boomy Voice",
        purpose: "A high pass at 70 Hz, and a low shelf that goes down when the voice comes close to the microphone",
        text: include_str!("../factory/boomy-voice.tonalalloy"),
    },
    Factory {
        id: "ringing",
        name: "Ringing Tones, Spectral",
        purpose: "Turns down whatever rings or whistles, wherever it is. Not for music with clear notes. Adds latency",
        text: include_str!("../factory/ringing.tonalalloy"),
    },
    Factory {
        id: "hum-50",
        name: "Mains Hum, 50 Hz",
        purpose: "Notches at 50 Hz and its first seven multiples, for Europe and most of the world",
        text: include_str!("../factory/hum-50.tonalalloy"),
    },
    Factory {
        id: "hum-60",
        name: "Mains Hum, 60 Hz",
        purpose: "The same at 60 Hz, for the Americas",
        text: include_str!("../factory/hum-60.tonalalloy"),
    },
    Factory {
        id: "mono-bass",
        name: "Mono Bass",
        purpose: "A high pass at 120 Hz for the sides only, so that the bass is the same in both channels",
        text: include_str!("../factory/mono-bass.tonalalloy"),
    },
    Factory {
        id: "telephone",
        name: "Telephone",
        purpose: "Only 300 Hz to 3.4 kHz",
        text: include_str!("../factory/telephone.tonalalloy"),
    },
    Factory {
        id: "pink",
        name: "White Noise to Pink",
        purpose: "A fall of 3 dB per octave above 50 Hz: a low pass of 6 dB per octave at half strength",
        text: include_str!("../factory/pink.tonalalloy"),
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_factory_preset_can_be_read() {
        for (i, f) in FACTORY.iter().enumerate() {
            let preset = f.preset();
            assert!(preset.bands > 0 && preset.notes.is_empty(), "{}", f.name);
            let is_new = |g: &Factory| g.name != f.name && g.id != f.id;
            assert!(FACTORY[..i].iter().all(is_new), "{}", f.name);
            // the user hears of the latency before choosing it
            let is_late = f.text.contains("Spectral Dynamics");
            assert_eq!(f.purpose.contains("latency"), is_late, "{}", f.name);
        }
    }
}
