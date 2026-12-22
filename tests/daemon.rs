//! Avvia il vero demone su un filesystem finto e gli parla dal socket.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command as Process, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use rog_control::protocol::*;

const PROFILE: &str = "sys/firmware/acpi/platform_profile";
const THRESHOLD: &str = "sys/class/power_supply/BAT0/charge_control_end_threshold";

struct Daemon {
    root: PathBuf,
    child: Option<Child>,
}

impl Daemon {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("rogd-{}-{n}", std::process::id()));
        let d = Self { root, child: None };
        d.put(PROFILE, "balanced");
        d.put(
            "sys/firmware/acpi/platform_profile_choices",
            "quiet balanced performance",
        );
        d.put(THRESHOLD, "100");
        d.put("sys/class/power_supply/BAT0/type", "Battery");
        d.put("sys/class/power_supply/BAT0/capacity", "50");
        d
    }

    fn put(&self, path: &str, value: &str) {
        let path = self.root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, value).unwrap();
    }

    fn get(&self, path: &str) -> String {
        fs::read_to_string(self.root.join(path)).unwrap()
    }

    fn socket(&self) -> PathBuf {
        self.root.join(SOCKET_PATH.trim_start_matches('/'))
    }

    fn start(&mut self) {
        let child = Process::new(env!("CARGO_BIN_EXE_rog-control-daemon"))
            .env("ROG_CONTROL_ROOT", &self.root)
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        self.child = Some(child);
        let deadline = Instant::now() + Duration::from_secs(10);
        while UnixStream::connect(self.socket()).is_err() {
            assert!(Instant::now() < deadline, "il demone non si è avviato");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn kill(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn send(&self, command: Command) -> Response {
        let request = Request {
            version: PROTOCOL_VERSION,
            id: 1,
            command,
        };
        let mut stream = UnixStream::connect(self.socket()).unwrap();
        let mut json = serde_json::to_vec(&request).unwrap();
        json.push(b'\n');
        stream.write_all(&json).unwrap();
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    fn state(&self, command: Command) -> State {
        let response = self.send(command);
        assert_eq!(response.error, None);
        response.state.unwrap()
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.kill();
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn settings_survive_a_sudden_stop() {
    let mut d = Daemon::new();
    d.start();
    assert_eq!(d.state(Command::State).operating_mode, "windows");
    d.state(Command::SetOperatingMode {
        mode: "silent".into(),
    });
    d.state(Command::SetChargeLimit { value: 80 });
    assert_eq!(d.get(PROFILE), "quiet");
    d.kill();

    // Riavvio del computer: il firmware torna ai propri valori.
    d.put(PROFILE, "balanced");
    d.put(THRESHOLD, "100");
    d.start();
    let state = d.state(Command::State);
    assert_eq!(state.operating_mode, "silent");
    assert_eq!(state.battery.unwrap().charge_limit, Some(80));
    assert_eq!(d.get(PROFILE), "quiet");
}

#[test]
fn errors_reach_the_client_and_change_nothing() {
    let mut d = Daemon::new();
    d.start();
    for command in [
        Command::SetChargeLimit { value: 5 },
        Command::SetOperatingMode { mode: "boh".into() },
        Command::SetPpt {
            limits: Some(PptLimits {
                spl: 45,
                sppt: 45,
                fppt: 45,
            }),
        },
        Command::SetKbdBrightness { value: 1 },
    ] {
        let response = d.send(command);
        assert!(!response.ok && response.error.is_some() && response.state.is_none());
    }
    assert_eq!(d.get(THRESHOLD), "100");
    assert!(!d.root.join(CONFIG_PATH.trim_start_matches('/')).exists());
}

#[test]
fn files_are_private_and_a_second_daemon_refuses_to_start() {
    let mut d = Daemon::new();
    d.start();
    d.state(Command::SetChargeLimit { value: 80 });
    let mode = |path: PathBuf| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    // Da root il demone richiede il gruppo e usa 0660; i test girano da utente.
    assert_eq!(mode(d.socket()), 0o600);
    assert_eq!(
        mode(d.root.join(CONFIG_PATH.trim_start_matches('/'))),
        0o600
    );

    let second = Process::new(env!("CARGO_BIN_EXE_rog-control-daemon"))
        .env("ROG_CONTROL_ROOT", &d.root)
        .output()
        .unwrap();
    assert!(!second.status.success());
    assert!(
        d.send(Command::State).ok,
        "il primo demone deve restare attivo"
    );
}

#[test]
fn corrupt_config_falls_back_to_the_backup() {
    let mut d = Daemon::new();
    d.start();
    d.state(Command::SetChargeLimit { value: 60 });
    d.state(Command::SetOperatingMode {
        mode: "turbo".into(),
    });
    d.kill();
    d.put(
        CONFIG_PATH.trim_start_matches('/'),
        "{ \"version\": 2, \"charge_",
    );
    d.put(THRESHOLD, "100");
    d.start();
    assert_eq!(
        d.state(Command::State).battery.unwrap().charge_limit,
        Some(60)
    );
}
