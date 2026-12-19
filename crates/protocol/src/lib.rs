// SPDX-License-Identifier: AGPL-3.0-only
//! What the plugin and the editor have in common: the parameters, and the connection between
//! the two programs.
//!
//! One editor serves every instance of the plugin. The editor listens, the instances connect.
//! The plugin holds the state: the editor asks for changes and is told all values. Both sides
//! may disappear at any moment without harm to the other.
//!
//! Only programs of the same user can connect, and only on the same computer.

mod connection;
mod message;
#[allow(missing_docs)] // the lists speak for themselves
pub mod params;

pub use connection::{Connection, Listener, channel, connect, connect_to, listen, listen_on};
pub use message::{Edit, Loudness, Message, PROTOCOL, Track};
