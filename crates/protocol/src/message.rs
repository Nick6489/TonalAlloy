// SPDX-License-Identifier: AGPL-3.0-only
//! The messages and their form on the wire.
//!
//! A frame is the length of what follows as a `u32`, a byte for the kind, then the fields.
//! Numbers are little-endian; a text is its length as a `u32` and its bytes in UTF-8.
//!
//! The frame, [`Message::Hello`], [`Message::Welcome`] and [`Message::Alive`] never change, so that two programs of
//! different versions can always tell each other that they do not match.

use crate::params::{COUNT, Other};
use tonal_alloy_dsp::Audition;

/// The version of everything after the welcome. Both sides must have the same.
pub const PROTOCOL: u32 = 11;

/// The longest frame anybody sends. Anything longer is not one of ours.
const MAX_FRAME: usize = 1 << 16;

/// What the user does to a parameter. Hosts record automation between a begin and an end.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Edit {
    /// The user takes hold of the parameter.
    Begin {
        /// The parameter's identifier.
        id: u32,
    },
    /// The user moves it.
    Set {
        /// The parameter's identifier.
        id: u32,
        /// Its new plain value.
        value: f64,
    },
    /// The user lets go.
    End {
        /// The parameter's identifier.
        id: u32,
    },
}

/// What the host says about the track of an instance.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    /// Counted from 1; 0 if the host does not say.
    pub number: u32,
    /// Empty if the host does not say or the track has none.
    pub name: String,
}

/// What the plugin knows of the loudness.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Loudness {
    /// The gain that the compensation adds, in dB.
    pub compensation_db: f64,
    /// How much louder the sound is after the bands, as measured, in dB.
    pub difference_db: f64,
    /// How many seconds of sound say so. 0 if nothing is measured.
    pub seconds: f64,
}

/// One message.
#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    /// The first message of the plugin.
    Hello {
        /// Its [`PROTOCOL`].
        protocol: u32,
        /// Distinguishes the instances that run at the same time.
        instance: u64,
    },
    /// The editor's answer.
    Welcome {
        /// Its [`PROTOCOL`].
        protocol: u32,
    },
    /// From the plugin: the track it is on, at first and after a change.
    Track(Track),
    /// From the plugin: identifiers and plain values that are new or have changed.
    Values(Vec<(u32, f64)>),
    /// From the editor.
    Edit(Edit),
    /// From the editor: what to hear instead of the equalizer. No parameter, so that it is
    /// neither saved nor automated. It ends with the connection.
    Solo(Option<Audition>),
    /// From the plugin: bands, counted from 0, and how far their dynamics move their gain at the
    /// moment, in dB. Only those that have changed.
    Movement(Vec<(u32, f64)>),
    /// From the editor: measure from here on how much louder the bands make the sound, or stop. It
    /// ends with the connection.
    Measure(bool),
    /// From the plugin, whenever it changes.
    Loudness(Loudness),
    /// From either side: the setting that is not heard, if there is one. The plugin only keeps it, to
    /// save it with the project.
    Other(Option<Other>),
    /// From either side after a silence. Means nothing, and is never passed on.
    Alive,
}

impl Message {
    /// Appends the message as a frame.
    pub(crate) fn write(&self, out: &mut Vec<u8>) {
        let start = out.len();
        out.extend([0; 4]);
        match self {
            Self::Hello { protocol, instance } => {
                out.push(0);
                out.extend(protocol.to_le_bytes());
                out.extend(instance.to_le_bytes());
            }
            Self::Welcome { protocol } => {
                out.push(1);
                out.extend(protocol.to_le_bytes());
            }
            Self::Track(track) => {
                out.push(2);
                out.extend(track.number.to_le_bytes());
                write_text(out, &track.name);
            }
            Self::Values(values) | Self::Movement(values) => {
                out.push(if matches!(self, Self::Values(_)) {
                    3
                } else {
                    9
                });
                for (id, value) in values {
                    out.extend(id.to_le_bytes());
                    out.extend(value.to_le_bytes());
                }
            }
            Self::Alive => out.push(7),
            Self::Other(other) => {
                out.push(12);
                if let Some(other) = other {
                    out.push(u8::from(other.is_a));
                    other
                        .values
                        .iter()
                        .for_each(|x| out.extend(x.to_le_bytes()));
                }
            }
            Self::Measure(is_on) => out.extend([10, u8::from(*is_on)]),
            Self::Loudness(l) => {
                out.push(11);
                for x in [l.compensation_db, l.difference_db, l.seconds] {
                    out.extend(x.to_le_bytes());
                }
            }
            Self::Solo(what) => {
                out.push(8);
                out.extend(what.map_or(0, Audition::code).to_le_bytes());
            }
            Self::Edit(edit) => {
                let (kind, id, value) = match *edit {
                    Edit::Begin { id } => (4, id, 0.0),
                    Edit::Set { id, value } => (5, id, value),
                    Edit::End { id } => (6, id, 0.0),
                };
                out.push(kind);
                out.extend(id.to_le_bytes());
                out.extend(value.to_le_bytes());
            }
        }
        let len = (out.len() - start - 4) as u32;
        out[start..start + 4].copy_from_slice(&len.to_le_bytes());
    }

    /// Takes the first whole frame out of `bytes`. `Ok(None)` if there is none yet, an error
    /// if this cannot become one.
    pub(crate) fn read(bytes: &mut Vec<u8>) -> Result<Option<Self>, Malformed> {
        let Some((len, rest)) = bytes.split_first_chunk() else {
            return Ok(None);
        };
        let len = u32::from_le_bytes(*len) as usize;
        if len > MAX_FRAME {
            return Err(Malformed);
        }
        let Some(frame) = rest.get(..len) else {
            return Ok(None);
        };
        let message = Self::parse(frame).ok_or(Malformed)?;
        bytes.drain(..4 + len);
        Ok(Some(message))
    }

    fn parse(frame: &[u8]) -> Option<Self> {
        let (kind, mut rest) = frame.split_first()?;
        let rest = &mut rest;
        let message = match kind {
            0 => Self::Hello {
                protocol: u32::from_le_bytes(take(rest)?),
                instance: u64::from_le_bytes(take(rest)?),
            },
            1 => Self::Welcome {
                protocol: u32::from_le_bytes(take(rest)?),
            },
            2 => Self::Track(Track {
                number: u32::from_le_bytes(take(rest)?),
                name: take_text(rest)?,
            }),
            3 | 9 => {
                let mut values = Vec::with_capacity(rest.len() / 12);
                while !rest.is_empty() {
                    let id = u32::from_le_bytes(take(rest)?);
                    values.push((id, f64::from_le_bytes(take(rest)?)));
                }
                if *kind == 3 {
                    Self::Values(values)
                } else {
                    Self::Movement(values)
                }
            }
            4..=6 => {
                let id = u32::from_le_bytes(take(rest)?);
                let value = f64::from_le_bytes(take(rest)?);
                Self::Edit(match kind {
                    4 => Edit::Begin { id },
                    5 => Edit::Set { id, value },
                    _ => Edit::End { id },
                })
            }
            7 => Self::Alive,
            8 => Self::Solo(Audition::from_code(u16::from_le_bytes(take(rest)?))),
            10 => Self::Measure(take::<1>(rest)? != [0]),
            12 if rest.is_empty() => Self::Other(None),
            12 => {
                let is_a = take::<1>(rest)? != [0];
                let mut values = Box::new([0.0; COUNT]);
                for x in values.iter_mut() {
                    *x = f64::from_le_bytes(take(rest)?);
                }
                Self::Other(Some(Other { is_a, values }))
            }
            11 => {
                let mut next = || Some(f64::from_le_bytes(take(rest)?));
                Self::Loudness(Loudness {
                    compensation_db: next()?,
                    difference_db: next()?,
                    seconds: next()?,
                })
            }
            _ => return None,
        };
        rest.is_empty().then_some(message)
    }
}

/// The bytes are not of this protocol.
#[derive(Debug, PartialEq)]
pub(crate) struct Malformed;

fn write_text(out: &mut Vec<u8>, text: &str) {
    // a name this long is nobody's, and must not make the frame too long
    let end = text.floor_char_boundary(1024);
    out.extend((end as u32).to_le_bytes());
    out.extend(&text.as_bytes()[..end]);
}

fn take<const N: usize>(bytes: &mut &[u8]) -> Option<[u8; N]> {
    let (first, rest) = bytes.split_first_chunk()?;
    *bytes = rest;
    Some(*first)
}

fn take_text(bytes: &mut &[u8]) -> Option<String> {
    let len = u32::from_le_bytes(take(bytes)?) as usize;
    let (text, rest) = bytes.split_at_checked(len)?;
    *bytes = rest;
    String::from_utf8(text.to_vec()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples() -> Vec<Message> {
        vec![
            Message::Hello {
                protocol: 1,
                instance: u64::MAX - 5,
            },
            Message::Welcome { protocol: 7 },
            Message::Track(Track::default()),
            Message::Track(Track {
                number: 12,
                name: "Gitarre – links".into(),
            }),
            Message::Values(vec![(68, 1234.5), (0, 0.0)]),
            Message::Values(vec![]),
            Message::Edit(Edit::Begin { id: 69 }),
            Message::Edit(Edit::Set {
                id: 69,
                value: -6.25,
            }),
            Message::Edit(Edit::End { id: 69 }),
            Message::Solo(Some(Audition::BandDynamics(23))),
            Message::Solo(Some(Audition::AllStatic)),
            Message::Movement(vec![(3, -2.5)]),
            Message::Other(None),
            Message::Other(Some(Other {
                is_a: true,
                values: Box::new(std::array::from_fn(|i| i as f64 / 7.0)),
            })),
            Message::Measure(true),
            Message::Measure(false),
            Message::Loudness(Loudness {
                compensation_db: -1.5,
                difference_db: 2.25,
                seconds: 3.5,
            }),
            Message::Solo(None),
            Message::Alive,
        ]
    }

    #[test]
    fn messages_arrive_whole_however_they_are_cut() {
        let mut wire = Vec::new();
        samples().iter().for_each(|m| m.write(&mut wire));
        for size in [1, 2, 5, 1000] {
            let (mut inbox, mut got) = (Vec::new(), Vec::new());
            for piece in wire.chunks(size) {
                inbox.extend(piece);
                while let Some(m) = Message::read(&mut inbox).unwrap() {
                    got.push(m);
                }
            }
            assert_eq!(got, samples());
            assert!(inbox.is_empty());
        }
    }

    #[test]
    fn garbage_is_refused() {
        for bad in [
            &[255, 255, 255, 255, 0][..],
            &[0, 0, 0, 0],
            &[1, 0, 0, 0, 99],
            &[3, 0, 0, 0, 1, 0, 0],
            &[10, 0, 0, 0, 2, 1, 0, 0, 0, 200, 0, 0, 0, b'x'],
            &[10, 0, 0, 0, 2, 1, 0, 0, 0, 1, 0, 0, 0, 0xFF],
        ] {
            assert_eq!(Message::read(&mut bad.to_vec()), Err(Malformed), "{bad:?}");
        }
    }

    /// Old and new programs must understand these for ever.
    #[test]
    fn the_greeting_never_changes() {
        let mut wire = Vec::new();
        Message::Hello {
            protocol: 2,
            instance: 3,
        }
        .write(&mut wire);
        Message::Welcome { protocol: 4 }.write(&mut wire);
        let hello = [13, 0, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0];
        let welcome = [5, 0, 0, 0, 1, 4, 0, 0, 0];
        assert_eq!(wire, [&hello[..], &welcome].concat());
    }
}
