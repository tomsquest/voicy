//! One-shot scripts, run in `KWin` over D-Bus.

use std::path::PathBuf;

use zbus::Connection;

use crate::sys;

#[derive(Clone)]
pub struct Kwin {
    connection: Connection,
    scripts: PathBuf,
}

impl Kwin {
    pub fn new(connection: Connection) -> Result<Self, String> {
        Ok(Self {
            connection,
            scripts: sys::runtime_dir()?,
        })
    }

    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    /// Runs `script` once, then unloads it. A later one with the same `label`
    /// replaces it.
    pub fn run(&self, label: &str, script: &str) -> Result<(), String> {
        let name = script_name(label);
        let script = format!(
            r#"callDBus("org.kde.KWin", "/Scripting", "org.kde.kwin.Scripting", "unloadScript", "{name}");
{script}"#
        );
        let path = self.scripts.join(format!("{name}.js"));
        let temp = path.with_extension("js.tmp");
        std::fs::write(&temp, script)
            .and_then(|()| std::fs::rename(&temp, &path)) // KWin may be reading the last one
            .map_err(sys::at(&path))?;
        let path = path.to_str().ok_or("XDG_RUNTIME_DIR isn't UTF-8")?;

        zbus::block_on(async {
            // A script of this name may still be loaded, left by a run that
            // failed: KWin wouldn't load another.
            self.scripting("unloadScript", &(&name,)).await?;
            let id: i32 = self
                .scripting("loadScript", &(path, &name))
                .await?
                .body()
                .deserialize()?;
            if id == -1 {
                return Err(zbus::Error::Failure("KWin won't load the script".into()));
            }
            let script = format!("/Scripting/Script{id}");
            self.call(&script, "org.kde.kwin.Script", "run", &())
                .await?;
            Ok(())
        })
        .map_err(|e| format!("KWin: {e}"))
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

/// A script's name, from characters safe in a file name and in JavaScript.
fn script_name(label: &str) -> String {
    let safe: String = label
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!("voicy-{safe}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_names_are_safe() {
        assert_eq!(script_name("GitHub Copilot"), "voicy-GitHub_Copilot");
        assert_eq!(
            script_name("com.anthropic.Claude"),
            "voicy-com_anthropic_Claude"
        );
    }
}
