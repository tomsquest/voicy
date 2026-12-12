//! The tray icon: a V cut out of a disc while voicy listens, a V in a ring
//! when it doesn't. voicy's own icons, in the panel's text color: theme icons
//! vary too much (Papirus draws a muted microphone at 35% opacity).
//!
//! Left click starts or stops listening; the menu also opens the config and
//! quits. Built on ksni, which runs on zbus 5: move voicy to zbus 6 once ksni
//! does, so that the binary keeps a single D-Bus library.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;

use ksni::blocking::TrayMethods as _;
use ksni::menu::{MenuItem, StandardItem};

/// What the tray asks of the main loop.
pub enum Request {
    Listen,
    Stop,
    Quit,
}

pub struct Tray {
    /// Shown, and set by the main loop: true while it listens.
    pub listening: bool,
    requests: Sender<Request>,
    /// Ends the listening loop at once, for Stop and Quit.
    interrupt: Arc<AtomicBool>,
    config: PathBuf,
    icons: PathBuf,
}

pub type Handle = ksni::blocking::Handle<Tray>;

/// The icons, by name, written where the tray host finds them.
const ICONS: [(&str, &str); 2] = [
    ("voicy-listening", include_str!("icons/voicy-listening.svg")),
    ("voicy-stopped", include_str!("icons/voicy-stopped.svg")),
];

/// Writes the icons into `$XDG_RUNTIME_DIR/voicy/icons`, an icon theme
/// directory, and returns it.
fn write_icons() -> Result<PathBuf, String> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").ok_or("XDG_RUNTIME_DIR isn't set")?;
    let theme = PathBuf::from(runtime).join("voicy/icons");
    let dir = theme.join("hicolor/scalable/status");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for (name, svg) in ICONS {
        let path = dir.join(format!("{name}.svg"));
        std::fs::write(&path, svg).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(theme)
}

/// Shows the tray icon, or says why it can't.
pub fn spawn(
    requests: Sender<Request>,
    interrupt: Arc<AtomicBool>,
    config: PathBuf,
) -> Result<Handle, String> {
    Tray {
        listening: false,
        requests,
        interrupt,
        config,
        icons: write_icons()?,
    }
    .spawn()
    .map_err(|e| format!("tray icon: {e}"))
}

impl Tray {
    fn request(&self, request: Request) {
        if !matches!(request, Request::Listen) {
            self.interrupt.store(true, Ordering::Relaxed);
        }
        let _ = self.requests.send(request); // the main loop may be gone
    }

    fn toggle(&self) {
        self.request(if self.listening {
            Request::Stop
        } else {
            Request::Listen
        });
    }

    fn open_config(&self) {
        let opened = Command::new("xdg-open")
            .arg(&self.config)
            .stdin(Stdio::null())
            .spawn()
            .map(|mut child| std::thread::spawn(move || child.wait()));
        if let Err(e) = opened {
            eprintln!("opening {}: {e}", self.config.display());
        }
    }
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "voicy".into()
    }

    fn title(&self) -> String {
        "voicy".into()
    }

    fn icon_theme_path(&self) -> String {
        self.icons.to_string_lossy().into_owned()
    }

    fn icon_name(&self) -> String {
        ICONS[usize::from(!self.listening)].0.into()
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.toggle();
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let (label, icon) = if self.listening {
            ("Stop", "media-playback-stop")
        } else {
            ("Listen", "media-playback-start")
        };
        vec![
            item(label, icon, |tray| tray.toggle()),
            item("Open config", "document-edit", |tray| tray.open_config()),
            MenuItem::Separator,
            item("Quit", "application-exit", |tray| {
                tray.request(Request::Quit);
            }),
        ]
    }
}

fn item(label: &str, icon: &str, activate: fn(&mut Tray)) -> MenuItem<Tray> {
    StandardItem {
        label: label.into(),
        icon_name: icon.into(),
        activate: Box::new(activate),
        ..StandardItem::default()
    }
    .into()
}
