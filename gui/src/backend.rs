//! Dialogo con il demone. Le richieste vengono eseguite una alla volta in
//! background: l'interfaccia non aspetta mai una risposta.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use async_channel::Sender;
use gpui_kit::*;
use rog_control::protocol::*;

use crate::history::History;

/// Intervallo di lettura dello stato, con la finestra in uso e in secondo piano.
const POLL: Duration = Duration::from_millis(1500);
const POLL_INACTIVE: Duration = Duration::from_secs(5);

/// Canale verso il demone. Nei test è sostituito da un demone finto.
pub trait Transport: Send + 'static {
    fn call(&mut self, command: Command) -> Result<State, String>;
}

pub struct Socket {
    path: PathBuf,
}

impl Default for Socket {
    fn default() -> Self {
        Self {
            path: SOCKET_PATH.into(),
        }
    }
}

impl Transport for Socket {
    fn call(&mut self, command: Command) -> Result<State, String> {
        let request = Request {
            version: PROTOCOL_VERSION,
            id: 1,
            command,
        };
        let mut payload = serde_json::to_vec(&request).map_err(|e| e.to_string())?;
        payload.push(b'\n');

        let mut stream = UnixStream::connect(&self.path).map_err(|e| match e.kind() {
            std::io::ErrorKind::PermissionDenied => format!(
                "Accesso negato: aggiungi il tuo utente al gruppo {SOCKET_GROUP}, poi esci e rientra nella sessione."
            ),
            _ => "Il servizio rog-control-daemon non è in esecuzione.".to_string(),
        })?;
        let failed = |e: std::io::Error| format!("Il demone non risponde: {e}");
        stream
            .set_read_timeout(Some(Duration::from_secs(25)))
            .map_err(failed)?;
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .map_err(failed)?;
        stream.write_all(&payload).map_err(failed)?;

        let mut line = String::new();
        BufReader::new(stream)
            .read_line(&mut line)
            .map_err(failed)?;
        let response: Response = serde_json::from_str(&line)
            .map_err(|_| "Demone e interfaccia hanno versioni diverse.".to_string())?;
        match response.state {
            Some(state) if response.ok => Ok(state),
            _ => Err(response
                .error
                .unwrap_or_else(|| "Errore sconosciuto.".into())),
        }
    }
}

struct Job {
    command: Command,
    /// Messaggio di conferma; `None` per la lettura periodica.
    success: Option<SharedString>,
}

/// Invia un comando dell'utente al demone.
pub fn send(
    backend: &Entity<Backend>,
    command: Command,
    done: impl Into<SharedString>,
    cx: &mut App,
) {
    backend.update(cx, |backend, cx| backend.send(command, done, cx));
}

/// Esito di un comando dell'utente.
pub struct Notice(pub Result<SharedString, SharedString>);

pub struct Backend {
    jobs: Sender<Job>,
    state: Option<Rc<State>>,
    error: Option<SharedString>,
    history: History,
    reading: bool,
    /// Comandi inviati e non ancora conclusi.
    pending: usize,
    window_active: bool,
    _tasks: [Task<()>; 3],
}

impl EventEmitter<Notice> for Backend {}

impl Backend {
    pub fn new(mut transport: impl Transport, cx: &mut Context<Self>) -> Self {
        let (jobs, queue) = async_channel::unbounded::<Job>();
        let (replies, inbox) = async_channel::unbounded();
        let worker = cx.background_spawn(async move {
            while let Ok(job) = queue.recv().await {
                let result = transport.call(job.command);
                if replies.send((job.success, result)).await.is_err() {
                    return;
                }
            }
        });
        let receiver = cx.spawn(async move |this, cx| {
            while let Ok((success, result)) = inbox.recv().await {
                if this
                    .update(cx, |this, cx| this.receive(success, result, cx))
                    .is_err()
                {
                    return;
                }
            }
        });
        let poller = cx.spawn(async move |this, cx| {
            while let Ok(wait) = this.update(cx, |this, _| {
                this.refresh();
                if this.window_active {
                    POLL
                } else {
                    POLL_INACTIVE
                }
            }) {
                cx.background_executor().timer(wait).await;
            }
        });
        Self {
            jobs,
            state: None,
            error: None,
            history: History::default(),
            reading: false,
            pending: 0,
            window_active: true,
            _tasks: [worker, receiver, poller],
        }
    }

    /// Ultimo stato ricevuto, anche se nel frattempo il demone si è fermato.
    pub fn state(&self) -> Option<Rc<State>> {
        self.state.clone()
    }

    pub fn error(&self) -> Option<SharedString> {
        self.error.clone()
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    pub fn busy(&self) -> bool {
        self.pending > 0
    }

    /// Chiede lo stato, se non c'è già una lettura in corso.
    pub fn refresh(&mut self) {
        if !self.reading {
            self.reading = self.submit(Command::State, None);
        }
    }

    pub fn set_window_active(&mut self, active: bool) {
        if active && !self.window_active {
            self.refresh();
        }
        self.window_active = active;
    }

    /// Invia un comando; l'esito arriva come [`Notice`].
    pub fn send(
        &mut self,
        command: Command,
        success: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        if self.submit(command, Some(success.into())) {
            self.pending += 1;
            cx.notify();
        }
    }

    fn submit(&self, command: Command, success: Option<SharedString>) -> bool {
        self.jobs.try_send(Job { command, success }).is_ok()
    }

    fn receive(
        &mut self,
        success: Option<SharedString>,
        result: Result<State, String>,
        cx: &mut Context<Self>,
    ) {
        match success {
            Some(text) => {
                self.pending -= 1;
                let outcome = match result {
                    Ok(state) => {
                        self.accept(state);
                        Ok(text)
                    }
                    Err(e) => Err(e.into()),
                };
                cx.emit(Notice(outcome));
            }
            None => {
                self.reading = false;
                match result {
                    Ok(state) => {
                        self.history.push(cx.background_executor().now(), &state);
                        self.error = None;
                        // Con un comando in coda questo stato è già vecchio.
                        if self.pending == 0 || self.state.is_none() {
                            self.accept(state);
                        }
                    }
                    Err(e) => self.error = Some(e.into()),
                }
            }
        }
        cx.notify();
    }

    fn accept(&mut self, state: State) {
        self.state = Some(Rc::new(state));
        self.error = None;
    }
}
