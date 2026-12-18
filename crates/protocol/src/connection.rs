// SPDX-License-Identifier: AGPL-3.0-only
//! The connection itself: a named pipe on Windows, a Unix domain socket elsewhere.

use crate::message::Message;
use interprocess::local_socket::{ListenerOptions, Name, Stream, prelude::*};
use std::io::{self, ErrorKind, Read, Write};
use std::time::{Duration, Instant};

/// One end of a connection. It never blocks: [`poll`](Self::poll) is called now and then, and
/// does what can be done at that moment.
pub struct Connection {
    stream: Stream,
    inbox: Vec<u8>,
    outbox: Vec<u8>,
    /// When something was last written.
    sent: Instant,
}

/// How long a connection stays silent. Windows reports an empty pipe and a closed one alike to a
/// reader that does not wait, but not to a writer, so a sign of life finds out which it is.
const SILENCE: Duration = Duration::from_millis(200);

/// The most to write at once. A Windows pipe that does not wait takes all of a write or nothing,
/// and the buffer of ours has 512 bytes.
const PIECE: usize = 256;

/// More than this waiting to be sent means the other side has stopped reading.
const MAX_OUTBOX: usize = 1 << 20;

impl Connection {
    fn new(stream: Stream) -> io::Result<Self> {
        stream.set_nonblocking(true)?;
        Ok(Self {
            stream,
            inbox: Vec::new(),
            outbox: Vec::new(),
            sent: Instant::now(),
        })
    }

    /// Puts a message in the queue. [`poll`](Self::poll) sends it.
    pub fn send(&mut self, message: &Message) {
        message.write(&mut self.outbox);
    }

    /// Sends what is waiting and returns what has arrived.
    ///
    /// # Errors
    /// If the other side is gone, does not read, or does not speak this protocol. The
    /// connection is of no more use then.
    pub fn poll(&mut self) -> io::Result<Vec<Message>> {
        if self.outbox.is_empty() && self.sent.elapsed() > SILENCE {
            self.send(&Message::Alive);
        }
        let written = self.write();
        let mut messages = Vec::new();
        let read = self.read(&mut messages);
        // what came before the end still counts
        if messages.is_empty() {
            written.and(read)?;
        }
        messages.retain(|m| *m != Message::Alive);
        Ok(messages)
    }

    fn write(&mut self) -> io::Result<()> {
        while !self.outbox.is_empty() {
            let piece = &self.outbox[..self.outbox.len().min(PIECE)];
            match self.stream.write(piece) {
                Ok(0) => break,
                Ok(n) => {
                    self.outbox.drain(..n);
                    self.sent = Instant::now();
                }
                Err(e) if is_not_now(&e) => break,
                Err(e) => return Err(e),
            }
        }
        if self.outbox.len() > MAX_OUTBOX {
            return Err(io::Error::new(
                ErrorKind::TimedOut,
                "the other side does not read",
            ));
        }
        Ok(())
    }

    fn read(&mut self, messages: &mut Vec<Message>) -> io::Result<()> {
        let mut buffer = [0; 4096];
        loop {
            match self.stream.read(&mut buffer) {
                // the end, or on Windows perhaps only nothing new
                Ok(0) if cfg!(windows) => return Ok(()),
                Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
                Ok(n) => {
                    self.inbox.extend(&buffer[..n]);
                    while let Some(m) = Message::read(&mut self.inbox)
                        .map_err(|_| io::Error::new(ErrorKind::InvalidData, "not our protocol"))?
                    {
                        messages.push(m);
                    }
                }
                Err(e) if is_not_now(&e) => return Ok(()),
                Err(e) => return Err(e),
            }
        }
    }
}

fn is_not_now(e: &io::Error) -> bool {
    matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted)
}

/// Waits for plugin instances.
pub struct Listener(interprocess::local_socket::Listener);

impl Listener {
    /// Waits for the next instance.
    ///
    /// # Errors
    /// If the system refuses. The next attempt may succeed.
    pub fn accept(&self) -> io::Result<Connection> {
        Connection::new(self.0.accept()?)
    }
}

fn user() -> String {
    ["USERNAME", "USER"]
        .iter()
        .find_map(|v| std::env::var(v).ok())
        .unwrap_or_default()
}

/// Keeps tests apart from the plugins and the editor of somebody at work: only programs with the
/// same `TONAL_ALLOY_CHANNEL` in their environment find each other. Empty in normal use.
#[must_use]
pub fn channel() -> String {
    std::env::var("TONAL_ALLOY_CHANNEL").map_or_else(|_| String::new(), |c| format!("-{c}"))
}

/// The name under which a user's editor listens.
fn editor() -> String {
    format!("tonal-alloy-link-{}{}", user(), channel())
}

/// Starts listening, as the editor.
///
/// # Errors
/// If somebody else does already.
pub fn listen() -> io::Result<Listener> {
    listen_on(&editor())
}

/// Connects to the editor, as a plugin.
///
/// # Errors
/// If no editor is running.
pub fn connect() -> io::Result<Connection> {
    connect_to(&editor())
}

/// Connects to whoever [listens](listen_on) under `name`.
///
/// # Errors
/// If nobody does.
pub fn connect_to(name: &str) -> io::Result<Connection> {
    Connection::new(Stream::connect(address(name)?)?)
}

/// Listens under `name`. Only the same user can connect.
///
/// # Errors
/// If the name is taken.
pub fn listen_on(name: &str) -> io::Result<Listener> {
    let options = ListenerOptions::new().name(address(name)?);
    #[cfg(windows)]
    let options = {
        use interprocess::os::windows::local_socket::ListenerOptionsExt;
        use interprocess::os::windows::security_descriptor::SecurityDescriptor;
        // full access for the owner, the system and administrators, and nobody else
        let rights = widestring::u16cstr!("D:P(A;;GA;;;OW)(A;;GA;;;SY)(A;;GA;;;BA)");
        options.security_descriptor(SecurityDescriptor::deserialize(rights)?)
    };
    // Doorbell keeps the editor to one copy, so an existing socket is a leftover
    #[cfg(unix)]
    let options = options.try_overwrite(true);
    Ok(Listener(options.create_sync()?))
}

#[cfg(windows)]
fn address(name: &str) -> io::Result<Name<'static>> {
    use interprocess::local_socket::GenericNamespaced;
    name.to_owned().to_ns_name::<GenericNamespaced>()
}

/// The socket is in a folder that only the user can open. macOS cannot restrict a socket itself.
#[cfg(unix)]
fn address(name: &str) -> io::Result<Name<'static>> {
    use interprocess::local_socket::GenericFilePath;
    use std::fs::{DirBuilder, Permissions, set_permissions};
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map_or_else(std::env::temp_dir, std::path::PathBuf::from);
    // short, because macOS allows a path of 103 bytes and its temporary folder takes half
    let folder = base.join(format!("ta-{}", user()));
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&folder)?;
    // fails if the folder was there already and belongs to somebody else
    set_permissions(&folder, Permissions::from_mode(0o700))?;
    folder
        .join(format!("{name}.sock"))
        .to_fs_name::<GenericFilePath>()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::{Edit, PROTOCOL};
    use std::time::{Duration, Instant};

    fn unique(name: &str) -> String {
        format!("tonal-alloy-test-{name}-{}", std::process::id())
    }

    /// Polls until something arrives, for at most two seconds.
    fn wait(c: &mut Connection) -> io::Result<Vec<Message>> {
        let end = Instant::now() + Duration::from_secs(2);
        loop {
            let got = c.poll()?;
            if !got.is_empty() {
                return Ok(got);
            }
            assert!(Instant::now() < end, "nothing arrived");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn two_programs_talk_in_both_directions() {
        let name = unique("talk");
        let listener = listen_on(&name).unwrap();
        let mut plugin = connect_to(&name).unwrap();
        let mut editor = listener.accept().unwrap();
        assert!(editor.poll().unwrap().is_empty());

        let hello = Message::Hello {
            protocol: PROTOCOL,
            instance: 5,
        };
        plugin.send(&hello);
        plugin.poll().unwrap();
        assert_eq!(wait(&mut editor).unwrap(), [hello]);

        let edit = Message::Edit(Edit::Set {
            id: 68,
            value: 80.0,
        });
        editor.send(&edit);
        editor.poll().unwrap();
        assert_eq!(wait(&mut plugin).unwrap(), [edit]);
    }

    #[test]
    fn a_long_message_arrives_soon() {
        let name = unique("long");
        let listener = listen_on(&name).unwrap();
        let mut plugin = connect_to(&name).unwrap();
        let mut editor = listener.accept().unwrap();
        // all parameters, as at the start
        let all = Message::Values(vec![(1, 0.5); crate::params::COUNT]);
        plugin.send(&all);
        let start = Instant::now();
        let got = loop {
            plugin.poll().unwrap();
            let got = editor.poll().unwrap();
            if !got.is_empty() {
                break got;
            }
            assert!(start.elapsed() < Duration::from_secs(2));
        };
        assert_eq!(got, [all]);
    }

    #[test]
    fn either_side_notices_when_the_other_is_gone() {
        let name = unique("gone");
        let listener = listen_on(&name).unwrap();
        for plugin_leaves in [true, false] {
            let plugin = connect_to(&name).unwrap();
            let editor = listener.accept().unwrap();
            let (leaving, mut staying) = if plugin_leaves {
                (plugin, editor)
            } else {
                (editor, plugin)
            };
            drop(leaving);
            assert!(wait(&mut staying).is_err());
        }
    }

    #[test]
    fn a_side_that_does_not_read_cannot_fill_the_memory_or_block() {
        let name = unique("full");
        let listener = listen_on(&name).unwrap();
        let mut plugin = connect_to(&name).unwrap();
        let _editor = listener.accept().unwrap();
        let values = Message::Values(vec![(1, 1.0); 5000]);
        let start = Instant::now();
        let refused = (0..1000).any(|_| {
            plugin.send(&values);
            plugin.poll().is_err()
        });
        assert!(refused && start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn nobody_listening_is_an_error_at_once() {
        let start = Instant::now();
        assert!(connect_to(&unique("nobody")).is_err());
        assert!(start.elapsed() < Duration::from_millis(500));
    }

    #[cfg(windows)]
    #[test]
    fn a_name_belongs_to_one_listener() {
        let name = unique("one");
        let _first = listen_on(&name).unwrap();
        assert!(listen_on(&name).is_err());
    }
}
