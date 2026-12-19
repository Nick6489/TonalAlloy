// SPDX-License-Identifier: AGPL-3.0-only
//! Stands in for plugin instances, to try the editor without a host. One instance per
//! argument, `number:name`; each has two bands. Prints every edit, and ends with its input.
//! `cargo run -p tonal-alloy-protocol --example fake_plugin -- 2:Drums 1:Vocals`

use std::io::Read;
use std::time::Duration;
use tonal_alloy_protocol::params::{
    COUNT, DYNAMICS, FREQUENCY, GAIN, STATE, TYPE, Values, index_of, of_band, param,
};
use tonal_alloy_protocol::{Edit, Loudness, Message, PROTOCOL, Track, connect};

fn main() {
    for (i, argument) in std::env::args().skip(1).enumerate() {
        let (number, name) = argument.split_once(':').unwrap_or(("0", &argument));
        let track = Track {
            number: number.parse().unwrap_or(0),
            name: name.into(),
        };
        std::thread::spawn(move || {
            if let Err(e) = run(i as u64 + 1, &track) {
                println!("{}: {e}", track.name);
            }
        });
    }
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
}

fn run(instance: u64, track: &Track) -> std::io::Result<()> {
    let values = Values::default();
    for (band, kind, hz, db) in [(0, 4.0, 80.0, 0.0), (1, 0.0, 2500.0, -3.5)] {
        values.set(of_band(band, STATE), 2.0);
        values.set(of_band(band, TYPE), kind);
        values.set(of_band(band, FREQUENCY), hz);
        values.set(of_band(band, GAIN), db);
    }
    let mut connection = loop {
        match connect() {
            Ok(c) => break c,
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    connection.send(&Message::Hello {
        protocol: PROTOCOL,
        instance,
    });
    loop {
        for message in connection.poll()? {
            match message {
                Message::Welcome { .. } => {
                    let all = (0..COUNT).map(|i| (param(i).id(), values.get(i))).collect();
                    connection.send(&Message::Values(all));
                    connection.send(&Message::Track(track.clone()));
                }
                Message::Edit(edit) => {
                    let (Edit::Begin { id } | Edit::Set { id, .. } | Edit::End { id }) = edit;
                    let Some(i) = index_of(id) else { continue };
                    let name = param(i).name();
                    match edit {
                        Edit::Begin { .. } => println!("{}: begin {name}", track.name),
                        Edit::End { .. } => println!("{}: end {name}", track.name),
                        Edit::Set { value, .. } => {
                            values.set(i, value);
                            println!("{}: {name} = {}", track.name, param(i).format(value));
                            connection.send(&Message::Values(vec![(id, values.get(i))]));
                            // dynamics that are switched on move a little
                            if i == of_band(1, DYNAMICS) {
                                let moved = if value > 1.0 { -3.2 } else { 0.0 };
                                connection.send(&Message::Movement(vec![(1, moved)]));
                            }
                        }
                    }
                }
                Message::Measure(is_on) => {
                    println!("{}: measure {is_on}", track.name);
                    // as if something 2.5 dB louder had been heard for a while
                    let seconds = if is_on { 5.0 } else { 0.0 };
                    connection.send(&Message::Loudness(Loudness {
                        compensation_db: -1.2,
                        difference_db: 2.5,
                        seconds,
                    }));
                }
                Message::Other(Some(other)) => {
                    let letter = if other.is_a { "A" } else { "B" };
                    println!("{}: keeps {letter}", track.name);
                }
                Message::Solo(what) => match what {
                    Some(what) => println!("{}: solo {what:?}", track.name),
                    None => println!("{}: no solo", track.name),
                },
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
