// SPDX-License-Identifier: AGPL-3.0-only
//! The editor's end of the connections. Each instance has a thread, which passes what arrives
//! to the thread of the window.

use crate::app;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Sender, TryRecvError, channel};
use std::thread::sleep;
use std::time::Duration;
use tonal_alloy_protocol::params::Other;
use tonal_alloy_protocol::{Connection, Loudness, Message, PROTOCOL, Track, listen};
use wx_utils::post_to_ui;

/// What happens on a connection.
pub enum Event {
    /// An instance is there, with everything that is known of it.
    Joined {
        instance: u64,
        track: Track,
        values: Vec<(u32, f64)>,
        other: Option<Other>,
        edits: Sender<Message>,
    },
    Track(Track),
    Values(Vec<(u32, f64)>),
    /// Gains that dynamics have moved, by band.
    Movement(Vec<(u32, f64)>),
    Loudness(Loudness),
    /// The setting that is not heard, from a project that was loaded.
    Other(Option<Other>),
    /// The plugin has another version and cannot be shown.
    OtherVersion,
    Left,
}

const TICK: Duration = Duration::from_millis(10);

/// Starts waiting for instances.
pub fn start() {
    std::thread::spawn(|| {
        let Ok(listener) = listen() else {
            return post_to_ui(app::cannot_listen);
        };
        loop {
            match listener.accept() {
                Ok(connection) => drop(std::thread::spawn(|| serve(connection))),
                Err(_) => sleep(Duration::from_millis(100)),
            }
        }
    });
}

fn serve(mut connection: Connection) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let number = NEXT.fetch_add(1, Relaxed);
    let post = move |event| post_to_ui(move || app::happened(number, event));
    // an error means that the instance is gone
    let _ = talk(&mut connection, &post);
    post(Event::Left);
}

fn talk(connection: &mut Connection, post: &dyn Fn(Event)) -> std::io::Result<()> {
    let (sender, edits) = channel();
    let mut sender = Some(sender);
    let mut instance = 0;
    let mut first_values = Vec::new();
    let mut first_other = None;
    loop {
        for message in connection.poll()? {
            match message {
                Message::Hello {
                    protocol,
                    instance: id,
                } => {
                    instance = id;
                    connection.send(&Message::Welcome { protocol: PROTOCOL });
                    if protocol != PROTOCOL {
                        // stay connected in silence, or it would try again every second
                        post(Event::OtherVersion);
                    }
                }
                Message::Values(values) if sender.is_some() => first_values.extend(values),
                Message::Values(values) => post(Event::Values(values)),
                Message::Other(other) if sender.is_some() => first_other = other,
                Message::Other(other) => post(Event::Other(other)),
                Message::Movement(moved) => post(Event::Movement(moved)),
                Message::Loudness(loudness) => post(Event::Loudness(loudness)),
                // the track comes last in the first report, and decides the place of the tab
                Message::Track(track) => post(match sender.take() {
                    Some(edits) => Event::Joined {
                        instance,
                        track,
                        values: std::mem::take(&mut first_values),
                        other: first_other.take(),
                        edits,
                    },
                    None => Event::Track(track),
                }),
                _ => {}
            }
        }
        loop {
            match edits.try_recv() {
                Ok(message) => connection.send(&message),
                Err(TryRecvError::Empty) => break,
                // another connection of the same instance has taken over
                Err(TryRecvError::Disconnected) => return Ok(()),
            }
        }
        sleep(TICK);
    }
}
