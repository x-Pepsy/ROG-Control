//! Demone di ROG Control.
//!
//! Variabili utili in sviluppo, senza root né hardware:
//! `ROG_CONTROL_ROOT` sostituisce `/` per sysfs, configurazione e socket.

use std::path::Path;
use std::process::ExitCode;
use std::sync::mpsc::sync_channel;

use rog_control::engine::Engine;
use rog_control::hardware::{Clock, Hardware};
use rog_control::protocol::{DAEMON_VERSION, SOCKET_GROUP, SOCKET_PATH};
use rog_control::server::{self, Access};
use rog_control::sysfs::Sys;

/// EX_CONFIG: la unit systemd non riavvia il demone con questo codice.
const EXIT_CONFIG: u8 = 78;

fn access() -> Option<Access> {
    // SAFETY: geteuid non ha precondizioni e non può fallire.
    if unsafe { libc::geteuid() } != 0 {
        return Some(Access::Owner);
    }
    server::group_gid(SOCKET_GROUP).map(Access::Group)
}

fn main() -> ExitCode {
    let sys = std::env::var_os("ROG_CONTROL_ROOT").map_or_else(Sys::default, Sys::new);

    if std::env::args().nth(1).as_deref() == Some("--probe") {
        return probe(sys);
    }

    let Some(access) = access() else {
        eprintln!(
            "il gruppo \"{SOCKET_GROUP}\" non esiste: crealo con \
             \"groupadd --system {SOCKET_GROUP}\" e aggiungi il tuo utente"
        );
        return ExitCode::from(EXIT_CONFIG);
    };
    // Socket, configurazione e copie di riserva nascono privati.
    // SAFETY: umask non ha precondizioni e qui esiste un solo thread.
    unsafe { libc::umask(0o077) };
    let path = sys.path(Path::new(SOCKET_PATH));
    let listener = match server::bind(&path, access) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("impossibile creare il socket {}: {e}", path.display());
            return ExitCode::FAILURE;
        }
    };
    eprintln!(
        "rog-control-daemon {DAEMON_VERSION} in ascolto su {}",
        path.display()
    );

    let (engine, jobs) = sync_channel(64);
    std::thread::Builder::new()
        .name("server".into())
        .spawn(move || server::serve(listener, engine))
        .expect("creazione del thread server");
    // Il motore resta sul thread principale: se va in panico il processo
    // termina e systemd lo riavvia.
    Engine::new(Hardware::new(sys, Clock::read())).run(jobs);
    ExitCode::FAILURE
}

/// Stampa ciò che viene rilevato, senza scrivere nulla sull'hardware.
fn probe(sys: Sys) -> ExitCode {
    let state = Hardware::new(sys, Clock::read()).state();
    match serde_json::to_string_pretty(&state) {
        Ok(json) => {
            println!("{json}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
