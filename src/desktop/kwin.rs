//! One-shot scripts, run in `KWin` over D-Bus.

use std::path::PathBuf;
use std::sync::mpsc::{self, SyncSender};
use std::time::Duration;

use zbus::Connection;

use crate::sys::{files, unique_name};

/// How long a script has to answer.
const ANSWER: Duration = Duration::from_secs(1);

#[derive(Clone)]
pub struct Kwin {
    connection: Connection,
    scripts: PathBuf,
}

/// Where a script answers voicy, once.
struct Answer(SyncSender<bool>);

#[zbus::interface(name = "com.tomsquest.voicy.Answer")]
impl Answer {
    fn answer(&self, yes: bool) {
        let _ = self.0.try_send(yes);
    }
}

impl Kwin {
    pub fn new(connection: Connection) -> Result<Self, String> {
        Ok(Self {
            connection,
            scripts: files::runtime_dir()?,
        })
    }

    /// Has voicy answer at `path`, for a script to call it back.
    pub fn serve(
        &self,
        path: &str,
        object: impl zbus::object_server::Interface,
    ) -> Result<(), String> {
        zbus::block_on(self.connection.object_server().at(path, object))
            .map(drop)
            .map_err(|e| format!("D-Bus: {e}"))
    }

    /// voicy's name on the bus, for a script to call it back.
    pub fn me(&self) -> Result<&str, String> {
        let name = self.connection.unique_name();
        Ok(name.ok_or("no D-Bus name")?.as_str())
    }

    /// Runs `script` once, then unloads it. Commands act at the same time: under one
    /// name, a script would unload another's.
    pub fn run(&self, script: &str) -> Result<(), String> {
        self.run_as(&unique_name(), script)
    }

    /// Whether `condition`, in JavaScript, is true in `KWin`.
    pub fn ask(&self, condition: &str) -> Result<bool, String> {
        let name = unique_name();
        let object = format!("/com/tomsquest/voicy/{name}");
        let script = format!(
            r#"callDBus("{}", "{object}", "com.tomsquest.voicy.Answer", "Answer", {condition});"#,
            self.me()?
        );
        let (tx, answer) = mpsc::sync_channel(1);
        self.serve(&object, Answer(tx))?;
        let answer = self.run_as(&name, &script).and_then(|()| {
            answer
                .recv_timeout(ANSWER)
                .map_err(|_| "KWin doesn't answer".into())
        });
        let server = self.connection.object_server();
        let _ = zbus::block_on(server.remove::<Answer, _>(object.as_str()));
        answer
    }

    fn run_as(&self, name: &str, script: &str) -> Result<(), String> {
        let script = format!(
            r#"callDBus("org.kde.KWin", "/Scripting", "org.kde.kwin.Scripting", "unloadScript", "{name}");
{script}"#
        );
        let path = self.scripts.join(format!("{name}.js"));
        files::write(&path, &script)?;
        let ran = zbus::block_on(async {
            let path = path.to_string_lossy();
            let id: i32 = self
                .scripting("loadScript", &(path.as_ref(), name))
                .await?
                .body()
                .deserialize()?;
            if id == -1 {
                return Err(zbus::Error::Failure("KWin won't load the script".into()));
            }
            let script = format!("/Scripting/Script{id}");
            // Answers once the script has run: its file is of no use then.
            let ran = self.call(&script, "org.kde.kwin.Script", "run", &()).await;
            if ran.is_err() {
                let _ = self.scripting("unloadScript", &(name,)).await;
            }
            ran.map(drop)
        })
        .map_err(|e| format!("KWin: {e}"));
        let _ = std::fs::remove_file(&path);
        ran
    }

    async fn scripting<B>(&self, method: &str, body: &B) -> zbus::Result<zbus::Message>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        self.call("/Scripting", "org.kde.kwin.Scripting", method, body)
            .await
    }

    async fn call<B>(
        &self,
        path: &str,
        interface: &str,
        method: &str,
        body: &B,
    ) -> zbus::Result<zbus::Message>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        self.connection
            .call_method(Some("org.kde.KWin"), path, Some(interface), method, body)
            .await
    }
}
