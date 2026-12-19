// SPDX-License-Identifier: AGPL-3.0-only
//! Stands in for the editor, to try the plugin in a host. Takes `<parameter id> <value>` from
//! the first file whenever it changes, and sets the parameter in all instances as the editor
//! does. `other <dB>` hands over a setting that is not heard, with this output gain. `measure 1`
//! and `measure 0` start and end a measurement of the loudness. Writes to the second file what an
//! instance says that the value is, what setting it keeps, or what it has measured: the difference
//! in dB and the seconds.

use std::time::{Duration, Instant};
use tonal_alloy_protocol::params::{OUTPUT_GAIN, Other, param};
use tonal_alloy_protocol::{Edit, Message, PROTOCOL, listen};

fn main() -> std::io::Result<()> {
    let files: Vec<String> = std::env::args().skip(1).collect();
    let listener = listen()?;
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        while let Ok(connection) = listener.accept() {
            if sender.send(connection).is_err() {
                return;
            }
        }
    });
    let (mut open, mut last, mut id) = (Vec::new(), String::new(), 0);
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(300) {
        open.extend(receiver.try_iter());
        let now = std::fs::read_to_string(&files[0]).unwrap_or_default();
        let mut edit = None;
        let mut measure = None;
        let mut other = None;
        if now != last && now.ends_with('\n') {
            let mut words = now.split_whitespace();
            if let (Some(Ok(i)), Some(Ok(value))) = (
                words.next().map(str::parse),
                words.next().map(str::parse::<f64>),
            ) {
                id = i;
                edit = Some(value);
            }
            if let Some(Ok(gain)) = now
                .strip_prefix("other ")
                .and_then(|rest| rest.split_whitespace().next())
                .map(str::parse)
            {
                let mut values = Box::new(std::array::from_fn(|i| param(i).field.default));
                values[OUTPUT_GAIN] = gain;
                other = Some(Other { is_a: true, values });
            }
            measure = now.strip_prefix("measure ").map(|on| on.starts_with('1'));
            last = now;
        }
        open.retain_mut(|connection| {
            if let Some(other) = &other {
                connection.send(&Message::Other(Some(other.clone())));
            }
            if let Some(is_on) = measure {
                connection.send(&Message::Measure(is_on));
            }
            if let Some(value) = edit {
                for edit in [
                    Edit::Begin { id },
                    Edit::Set { id, value },
                    Edit::End { id },
                ] {
                    connection.send(&Message::Edit(edit));
                }
            }
            let Ok(messages) = connection.poll() else {
                return false;
            };
            for message in messages {
                match message {
                    Message::Hello { .. } => {
                        connection.send(&Message::Welcome { protocol: PROTOCOL });
                    }
                    Message::Values(values) => {
                        if let Some((_, value)) = values.iter().find(|(i, _)| *i == id) {
                            let _ = std::fs::write(&files[1], value.to_string());
                        }
                    }
                    Message::Other(Some(other)) => {
                        let text = format!("other {}", other.values[OUTPUT_GAIN]);
                        let _ = std::fs::write(&files[1], text);
                    }
                    Message::Loudness(l) => {
                        let text = format!("{} {}", l.difference_db, l.seconds);
                        let _ = std::fs::write(&files[1], text);
                    }
                    _ => {}
                }
            }
            true
        });
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}
