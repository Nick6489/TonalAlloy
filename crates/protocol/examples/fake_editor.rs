// SPDX-License-Identifier: AGPL-3.0-only
//! Stands in for the editor, to try the plugin in a host. Takes `<parameter id> <value>` from
//! the first file whenever it changes, and sets the parameter in all instances as the editor
//! does. Writes to the second file what an instance says that the value is.

use std::time::{Duration, Instant};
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
        if now != last && now.ends_with('\n') {
            let mut words = now.split_whitespace();
            if let (Some(Ok(i)), Some(Ok(value))) = (
                words.next().map(str::parse),
                words.next().map(str::parse::<f64>),
            ) {
                id = i;
                edit = Some(value);
            }
            last = now;
        }
        open.retain_mut(|connection| {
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
                    _ => {}
                }
            }
            true
        });
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}
