//! Impostazioni che appartengono alla sessione grafica e non al demone:
//! schermo, touchpad e tasto Super. Usano `xrandr`, `xinput` e `xmodmap`,
//! quindi esistono solo con X11.

use std::path::PathBuf;
use std::process::Command as Process;

use async_channel::Sender;
use gpui_kit::*;
use serde::{Deserialize, Serialize};

use crate::backend::{Backend, Notice};

/// Codice del tasto Super sinistro: è lo stesso per tutte le tastiere con evdev.
const SUPER_KEY: &str = "133";
/// A batteria si scende fin qui, non sotto: oltre lo scorrimento diventa scattoso.
const LOWEST_RATE: f32 = 59.;

pub type Runner = Box<dyn Fn(&str, &[&str]) -> Result<String, String> + Send>;

/// Accesso ai programmi della sessione. Nei test sono sostituiti.
pub struct Desktop {
    pub run: Runner,
    /// File delle preferenze; `None` per non salvarle.
    pub config: Option<PathBuf>,
    pub x11: bool,
}

impl Desktop {
    pub fn system() -> Self {
        let set = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
        let home = std::env::var_os("HOME").map(PathBuf::from);
        Self {
            run: Box::new(run),
            config: home.map(|h| h.join(".config/rog-control/session.json")),
            x11: set("DISPLAY") && !set("WAYLAND_DISPLAY"),
        }
    }
}

fn run(program: &str, args: &[&str]) -> Result<String, String> {
    let output =
        (Process::new(program).args(args).output()).map_err(|e| format!("{program}: {e}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        let error = String::from_utf8_lossy(&output.stderr);
        Err(format!("{program}: {}", error.trim()))
    }
}

/// Schermo con la risoluzione in uso e le sue frequenze, dalla più bassa.
#[derive(Clone, PartialEq, Debug)]
pub struct Screen {
    pub output: String,
    pub mode: String,
    pub rate: f32,
    pub rates: Vec<f32>,
}

/// Ciò che si può regolare; `None` = non disponibile.
#[derive(Clone, Default)]
pub struct Info {
    pub screen: Option<Screen>,
    pub touchpad: Option<bool>,
    pub super_key: Option<bool>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Preferences {
    /// Frequenza dello schermo legata all'alimentazione.
    screen_saver: bool,
}

pub enum Action {
    Read,
    Touchpad(bool),
    SuperKey(bool),
    Rate(f32),
    /// Frequenza massima con l'alimentatore, ridotta a batteria.
    FollowPower {
        ac: bool,
    },
    RestartDaemon,
}

/// Legge l'uscita di `xrandr --query`: preferisce il pannello del portatile.
fn parse_screens(text: &str) -> Option<Screen> {
    let mut screens: Vec<Screen> = Vec::new();
    let mut connected = None;
    for line in text.lines() {
        if !line.starts_with(char::is_whitespace) {
            connected = (line.split_once(" connected")).map(|(name, _)| name.to_string());
            continue;
        }
        let Some(output) = &connected else { continue };
        // La riga in uso ha l'asterisco accanto alla frequenza attiva.
        if !line.contains('*') {
            continue;
        }
        let mut words = line.split_whitespace();
        let mode = words.next()?.to_string();
        let mut screen = Screen {
            output: output.clone(),
            mode,
            rate: 0.,
            rates: Vec::new(),
        };
        for word in words {
            let Ok(rate) = word.trim_matches(['*', '+']).parse::<f32>() else {
                continue;
            };
            if word.contains('*') {
                screen.rate = rate;
            }
            screen.rates.push(rate);
        }
        screen.rates.sort_by(f32::total_cmp);
        screens.push(screen);
    }
    let internal = |s: &Screen| {
        ["eDP", "LVDS", "DSI"]
            .iter()
            .any(|p| s.output.starts_with(p))
    };
    let chosen = screens.iter().position(internal).unwrap_or(0);
    screens.into_iter().nth(chosen)
}

fn power_rate(screen: &Screen, ac: bool) -> Option<f32> {
    if ac {
        return screen.rates.last().copied();
    }
    let mut rates = screen.rates.iter().copied();
    rates.find(|r| *r >= LOWEST_RATE).or(screen.rate.into())
}

impl Desktop {
    fn run(&self, program: &str, args: &[&str]) -> Result<String, String> {
        (self.run)(program, args)
    }

    fn info(&self) -> Info {
        if !self.x11 {
            return Info::default();
        }
        Info {
            screen: self.screen(),
            touchpad: self.touchpad().and_then(|id| {
                let properties = self.run("xinput", &["list-props", &id]).ok()?;
                let line = properties.lines().find(|l| l.contains("Device Enabled"))?;
                Some(line.rsplit(':').next()?.trim() == "1")
            }),
            super_key: self.run("xmodmap", &["-pk"]).ok().and_then(|keys| {
                let mut lines = keys.lines().map(str::trim_start);
                let line = lines.find(|l| l.split_whitespace().next() == Some(SUPER_KEY))?;
                Some(line.contains("Super_L"))
            }),
        }
    }

    fn screen(&self) -> Option<Screen> {
        parse_screens(&self.run("xrandr", &["--query"]).ok()?)
    }

    fn touchpad(&self) -> Option<String> {
        let devices = self.run("xinput", &["list"]).ok()?;
        let line = (devices.lines()).find(|l| l.to_lowercase().contains("touchpad"))?;
        let id = line.split_once("id=")?.1.split_whitespace().next()?;
        Some(id.to_string())
    }

    fn set_rate(&self, screen: &Screen, rate: f32) -> Result<String, String> {
        let text = format!("{rate:.2}");
        let args = [
            "--output",
            &screen.output,
            "--mode",
            &screen.mode,
            "--rate",
            &text,
        ];
        self.run("xrandr", &args)
            .map(|_| format!("Schermo a {rate:.0} Hz"))
    }

    fn perform(&self, action: Action) -> Option<Result<String, String>> {
        let state = |on| if on { "attivo" } else { "disattivato" };
        Some(match action {
            Action::Read => return None,
            Action::Touchpad(on) => {
                let id = self.touchpad()?;
                let value = if on { "1" } else { "0" };
                self.run("xinput", &["set-prop", &id, "Device Enabled", value])
                    .map(|_| format!("Touchpad {}", state(on)))
            }
            Action::SuperKey(on) => {
                let symbols = if on {
                    "Super_L NoSymbol Super_L"
                } else {
                    "NoSymbol"
                };
                let rule = format!("keycode {SUPER_KEY} = {symbols}");
                self.run("xmodmap", &["-e", &rule])
                    .map(|_| format!("Tasto Windows {}", state(on)))
            }
            Action::Rate(rate) => self.set_rate(&self.screen()?, rate),
            Action::FollowPower { ac } => {
                let screen = self.screen().filter(|_| self.x11)?;
                let rate = power_rate(&screen, ac).filter(|r| (r - screen.rate).abs() > 0.5)?;
                self.set_rate(&screen, rate)
            }
            Action::RestartDaemon => {
                let args = ["systemctl", "restart", "rog-control-daemon"];
                self.run("pkexec", &args)
                    .map(|_| "Demone riavviato".to_string())
            }
        })
    }
}

/// Sessione grafica vista dalle pagine. I programmi girano in background.
pub struct Session {
    actions: Sender<Action>,
    info: Info,
    preferences: Preferences,
    config: Option<PathBuf>,
    ac: Option<bool>,
    _tasks: [Task<()>; 2],
    _subscription: Subscription,
}

impl EventEmitter<Notice> for Session {}

impl Session {
    pub fn new(desktop: Desktop, backend: &Entity<Backend>, cx: &mut Context<Self>) -> Self {
        let config = desktop.config.clone();
        let preferences = (config.as_ref())
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default();
        let (actions, queue) = async_channel::unbounded();
        let (replies, inbox) = async_channel::unbounded();
        let worker = cx.background_spawn(async move {
            while let Ok(action) = queue.recv().await {
                let outcome = desktop.perform(action);
                if replies.send((desktop.info(), outcome)).await.is_err() {
                    return;
                }
            }
        });
        let receiver = cx.spawn(async move |this, cx| {
            while let Ok((info, outcome)) = inbox.recv().await {
                let received = this.update(cx, |this, cx| {
                    this.info = info;
                    if let Some(outcome) = outcome {
                        cx.emit(Notice(match outcome {
                            Ok(text) => Ok(text.into()),
                            Err(text) => Err(text.into()),
                        }));
                    }
                    cx.notify();
                });
                if received.is_err() {
                    return;
                }
            }
        });
        let this = Self {
            actions,
            info: Info::default(),
            preferences,
            config,
            ac: None,
            _tasks: [worker, receiver],
            _subscription: cx.observe(backend, |this, backend, cx| {
                let ac = backend.read(cx).state().map(|s| s.ac_online);
                if ac.is_some() && ac != this.ac {
                    this.ac = ac;
                    this.follow_power();
                }
            }),
        };
        this.send(Action::Read);
        this
    }

    pub fn info(&self) -> &Info {
        &self.info
    }

    pub fn send(&self, action: Action) {
        // Il lavoratore vive quanto la sessione.
        let _ = self.actions.try_send(action);
    }

    pub fn follows_power(&self) -> bool {
        self.preferences.screen_saver
    }

    pub fn set_follows_power(&mut self, on: bool, cx: &mut Context<Self>) {
        self.preferences.screen_saver = on;
        if let Err(e) = self.save() {
            let text = format!("Preferenza non salvata: {e}");
            cx.emit(Notice(Err(text.into())));
        }
        self.follow_power();
        cx.notify();
    }

    fn follow_power(&self) {
        if let Some(ac) = self.ac.filter(|_| self.preferences.screen_saver) {
            self.send(Action::FollowPower { ac });
        }
    }

    fn save(&self) -> std::io::Result<()> {
        let Some(path) = &self.config else {
            return Ok(());
        };
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        std::fs::write(path, serde_json::to_vec_pretty(&self.preferences)?)
    }
}

#[cfg(test)]
mod tests {
    // Non `super::*`: porterebbe con sé la macro `test` di gpui.
    use super::{Desktop, parse_screens, power_rate};

    const XRANDR: &str = "\
Screen 0: minimum 320 x 200, current 4480 x 1440, maximum 16384 x 16384
HDMI-1-0 connected primary 1920x1080+0+0 (normal left inverted right) 598mm x 336mm
   1920x1080     60.00 +  74.97*
   1280x720      60.00
eDP-1 connected 2560x1440+1920+0 (normal left inverted right) 382mm x 215mm
   2560x1440    165.00*+ 120.00    60.01    48.00
   1920x1080    360.00
DP-1 disconnected (normal left inverted right x axis y axis)
";

    #[test]
    fn the_laptop_panel_wins_and_only_its_mode_counts() {
        let screen = parse_screens(XRANDR).unwrap();
        assert_eq!(screen.output, "eDP-1");
        assert_eq!(screen.mode, "2560x1440");
        assert_eq!(screen.rate, 165.);
        assert_eq!(screen.rates, [48., 60.01, 120., 165.]);
        assert_eq!(power_rate(&screen, true), Some(165.));
        assert_eq!(power_rate(&screen, false), Some(60.01));
        assert_eq!(parse_screens("Can't open display"), None);
    }

    #[test]
    fn super_key_is_read_from_its_own_code() {
        // Il codice 206 produce Super_L anche quando il tasto vero è spento.
        let keys = " 133    0x0000 (NoSymbol)\n 206    0x0000 (NoSymbol)    0xffeb (Super_L)";
        let desktop = |x11| Desktop {
            run: Box::new(move |program, _| match program {
                "xmodmap" => Ok(keys.into()),
                _ => Err("assente".into()),
            }),
            config: None,
            x11,
        };
        let info = desktop(true).info();
        assert_eq!(info.super_key, Some(false));
        assert!(info.screen.is_none() && info.touchpad.is_none());
        assert_eq!(desktop(false).info().super_key, None);
    }
}
