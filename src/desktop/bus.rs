//! The session's D-Bus: who is there, and the desktop's notifications.
//!
//! No call here waits for a reply, so a failure shows nowhere: voicy checks, when it
//! starts listening, that something answers.

use std::collections::HashMap;

use zbus::Connection;
use zbus::zvariant::Value;

pub const PLASMA: &str = "org.kde.plasmashell";
pub const NOTIFICATIONS: &str = "org.freedesktop.Notifications";
/// How long what a command does shows.
pub const BRIEF_MS: u16 = 1000;

/// [`has_owner`], an error meaning no.
pub fn is_there(bus: &Connection, name: &str) -> bool {
    has_owner(bus, name).unwrap_or(false)
}

/// Whether a client owns `name` on the bus.
pub fn has_owner(bus: &Connection, name: &str) -> zbus::Result<bool> {
    let reply = zbus::block_on(bus.call_method(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        Some("org.freedesktop.DBus"),
        "NameHasOwner",
        &(name,),
    ))?;
    reply.body().deserialize()
}

/// As the notification specification numbers them.
#[derive(Clone, Copy, PartialEq)]
pub enum Urgency {
    /// Shown for [`BRIEF_MS`], and kept out of the history.
    Low = 0,
    Normal = 1,
    Critical = 2,
}

/// Shows a desktop notification, whose `body` is plain text.
pub fn notify(bus: &Connection, icon: &str, (summary, body): (&str, &str), urgency: Urgency) {
    let no_actions: &[&str] = &[];
    let brief = urgency == Urgency::Low;
    let hints = HashMap::from([
        ("urgency", Value::from(urgency as u8)),
        // Out of the history.
        ("transient", Value::from(brief)),
    ]);
    // -1: the server chooses how long to show it.
    let timeout = if brief { i32::from(BRIEF_MS) } else { -1 };
    send(
        bus,
        (NOTIFICATIONS, "/org/freedesktop/Notifications"),
        (NOTIFICATIONS, "Notify"),
        &(
            "voicy",
            0_u32,
            icon,
            summary,
            escaped(body),
            no_actions,
            hints,
            timeout,
        ),
    );
}

/// Calls a D-Bus method, without waiting for its reply.
pub fn send<B>(
    bus: &Connection,
    (destination, path): (&str, &str),
    (interface, method): (&str, &str),
    body: &B,
) where
    B: serde::Serialize + zbus::zvariant::DynamicType,
{
    let sent = || {
        let message = zbus::Message::method_call(path, method)?
            .destination(destination)?
            .interface(interface)?
            .with_flags(zbus::message::Flags::NoReplyExpected)?
            .build(body)?;
        zbus::block_on(bus.send(&message))
    };
    if let Err(e) = sent() {
        eprintln!("notification: {e}");
    }
}

/// A notification's body is markup.
fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_is_not_markup() {
        assert_eq!(escaped("a <b> && c"), "a &lt;b&gt; &amp;&amp; c");
    }
}
