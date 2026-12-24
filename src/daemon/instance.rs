//! The one voicy that runs: it holds a name on the session's D-Bus, so that no other
//! starts, and says there whether it listens.

use std::fmt::Display;

use zbus::Connection;
use zbus::connection::Builder;

use crate::daemon::paused::Paused;
use crate::desktop::bus::has_owner;

const NAME: &str = "com.tomsquest.voicy";
const OBJECT: &str = "/com/tomsquest/voicy";
/// Named before it was only this: other versions of voicy ask each other.
const INTERFACE: &str = "com.tomsquest.voicy.Launcher";

/// Holds the name until it is dropped, and every copy of its bus with it.
pub struct Instance {
    bus: Connection,
}

struct Answers {
    listening: bool,
}

#[zbus::interface(name = "com.tomsquest.voicy.Launcher")]
impl Answers {
    #[zbus(property)]
    fn listening(&self) -> bool {
        self.listening
    }
}

impl Instance {
    /// Fails if another voicy runs.
    pub fn claim() -> Result<Self, String> {
        Self::claim_on(Builder::session())
    }

    fn claim_on(builder: zbus::Result<Builder<'_>>) -> Result<Self, String> {
        zbus::block_on(async {
            builder?
                .serve_at(OBJECT, Answers { listening: false })?
                .name(NAME)?
                // zbus's defaults would take the name from the voicy that runs.
                .allow_name_replacements(false)
                .replace_existing_names(false)
                .build()
                .await
        })
        .map(|bus| Self { bus })
        .map_err(|e| match e {
            zbus::Error::NameTaken => "already running. To stop it: Quit in its tray icon's \
                                       menu, or `voicy stop` if it is the service"
                .into(),
            e => format!("session D-Bus: {e}"),
        })
    }

    pub fn bus(&self) -> &Connection {
        &self.bus
    }

    /// What [`state`] tells from now on.
    pub fn set_listening(&self, listening: bool) {
        let answers = self.bus.object_server().interface::<_, Answers>(OBJECT);
        if let Ok(answers) = zbus::block_on(answers) {
            zbus::block_on(answers.get_mut()).listening = listening;
        }
    }
}

/// What voicy does, the service or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    NotRunning,
    Listening,
    /// By the user, from the tray.
    Paused,
    NotListening,
}

impl Display for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotRunning => "not running",
            Self::Listening => "listening",
            Self::Paused => "paused: Resume, in the tray, has it listen again",
            Self::NotListening => {
                "not listening: `voicy learn` or `command add` records, or see `voicy logs`"
            }
        })
    }
}

/// Asks the voicy that runs.
pub fn state() -> Result<State, String> {
    let listening = zbus::block_on(Connection::session())
        .and_then(|bus| listening_on(&bus))
        .map_err(|e| match e {
            zbus::Error::FDO(e) if matches!(*e, zbus::fdo::Error::UnknownProperty(_)) => {
                "another version of voicy runs: quit it, or run `voicy install`".into()
            }
            e => format!("session D-Bus: {e}"),
        })?;
    Ok(match listening {
        None => State::NotRunning,
        Some(true) => State::Listening,
        Some(false) if Paused::file().get()? => State::Paused,
        Some(false) => State::NotListening,
    })
}

/// None if no voicy runs.
fn listening_on(bus: &Connection) -> zbus::Result<Option<bool>> {
    if !has_owner(bus, NAME)? {
        return Ok(None);
    }
    zbus::block_on(async {
        let voicy = zbus::Proxy::new(bus, NAME, OBJECT, INTERFACE).await?;
        voicy.get_property("Listening").await.map(Some)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::PrivateBus;

    fn claim(bus: &PrivateBus) -> Result<Instance, String> {
        Instance::claim_on(Builder::address(bus.address()))
    }

    #[test]
    fn a_single_voicy_runs() {
        let bus = PrivateBus::start();
        let first = claim(&bus).unwrap();
        let refused = claim(&bus).err().unwrap();
        assert!(refused.starts_with("already running"), "{refused}");
        zbus::block_on(first.bus.close()).unwrap();
        assert!(claim(&bus).is_ok());
    }

    #[test]
    fn tells_whether_it_listens() {
        let bus = PrivateBus::start();
        let asker = bus.connect(None);
        assert_eq!(listening_on(&asker), Ok(None));
        let voicy = claim(&bus).unwrap();
        for listening in [false, true, false] {
            voicy.set_listening(listening);
            assert_eq!(listening_on(&asker), Ok(Some(listening)));
        }
    }
}
