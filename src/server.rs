//! Socket Unix del demone.
//!
//! Ogni client ha un thread proprio, con limiti di tempo e dimensione: uno
//! lento o malevolo non può bloccare il motore né esaurire la memoria.

use std::fs::{self, Permissions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::{chown, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::engine::Job;
use crate::protocol::{Request, Response, PROTOCOL_VERSION};

const MAX_CLIENTS: usize = 16;
const MAX_REQUEST: usize = 64 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const REPLY_TIMEOUT: Duration = Duration::from_secs(20);

/// Chi può collegarsi al socket.
pub enum Access {
    /// root e i membri del gruppo indicato.
    Group(u32),
    /// Solo l'utente che ha avviato il demone (sviluppo, senza root).
    Owner,
}

pub fn group_gid(name: &str) -> Option<u32> {
    let name = std::ffi::CString::new(name).ok()?;
    let mut buffer = vec![0; 16 * 1024];
    // SAFETY: `libc::group` è una struct C di soli puntatori e interi.
    let mut group: libc::group = unsafe { std::mem::zeroed() };
    let mut found = std::ptr::null_mut();
    // SAFETY: puntatori e lunghezza si riferiscono a memoria valida; `group`
    // punta dentro `buffer`, che resta vivo fino alla lettura di gr_gid.
    let status = unsafe {
        libc::getgrnam_r(
            name.as_ptr(),
            &mut group,
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut found,
        )
    };
    (status == 0 && !found.is_null()).then_some(group.gr_gid)
}

/// Crea il socket. Il chiamante imposta prima una umask restrittiva, così il
/// socket nasce chiuso agli altri utenti e viene aperto solo dopo `chown`.
pub fn bind(path: &Path, access: Access) -> io::Result<UnixListener> {
    if let Some(dir) = path.parent().filter(|d| !d.exists()) {
        fs::create_dir_all(dir)?;
        // Attraversabile: a decidere chi entra sono i permessi del socket.
        fs::set_permissions(dir, Permissions::from_mode(0o755))?;
    }
    if UnixStream::connect(path).is_ok() {
        return Err(io::Error::new(
            ErrorKind::AddrInUse,
            "un altro demone è già attivo",
        ));
    }
    match fs::remove_file(path) {
        Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let listener = UnixListener::bind(path)?;
    let mode = match access {
        Access::Group(gid) => {
            chown(path, None, Some(gid))?;
            0o660
        }
        Access::Owner => 0o600,
    };
    fs::set_permissions(path, Permissions::from_mode(mode))?;
    Ok(listener)
}

struct Slot(Arc<AtomicUsize>);

impl Slot {
    fn acquire(count: &Arc<AtomicUsize>) -> Option<Self> {
        // Solo il thread che accetta le connessioni incrementa il contatore.
        (count.load(Ordering::Acquire) < MAX_CLIENTS).then(|| {
            count.fetch_add(1, Ordering::AcqRel);
            Self(count.clone())
        })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

pub fn serve(listener: UnixListener, engine: SyncSender<Job>) {
    let count = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        let stream = match stream {
            Ok(s) => s,
            Err(e) => {
                eprintln!("connessione fallita: {e}");
                // Per esempio descrittori esauriti: evita un ciclo a vuoto.
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
        };
        let Some(slot) = Slot::acquire(&count) else {
            send(stream, &Response::err(0, "troppi client collegati"));
            continue;
        };
        let engine = engine.clone();
        let spawned = std::thread::Builder::new()
            .name("client".into())
            .spawn(move || {
                let _slot = slot;
                let response = match read_line(&stream) {
                    Ok(line) => answer(&line, &engine),
                    Err(e) => Response::err(0, format!("richiesta non leggibile: {e}")),
                };
                send(stream, &response);
            });
        if let Err(e) = spawned {
            eprintln!("thread client: {e}");
        }
    }
}

fn read_line(mut stream: &UnixStream) -> io::Result<Vec<u8>> {
    let deadline = Instant::now() + REQUEST_TIMEOUT;
    let mut line = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        // Il limite vale per l'intera richiesta, non per la singola lettura.
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        stream.set_read_timeout(Some(left))?;
        let n = match stream.read(&mut chunk) {
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == ErrorKind::WouldBlock => return Err(ErrorKind::TimedOut.into()),
            Err(e) => return Err(e),
        };
        if let Some(end) = chunk[..n].iter().position(|b| *b == b'\n') {
            line.extend_from_slice(&chunk[..end]);
            return Ok(line);
        }
        if n == 0 {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        line.extend_from_slice(&chunk[..n]);
        if line.len() > MAX_REQUEST {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "richiesta troppo grande",
            ));
        }
    }
}

fn answer(line: &[u8], engine: &SyncSender<Job>) -> Response {
    #[derive(Deserialize)]
    struct Header {
        #[serde(default)]
        version: u32,
        #[serde(default)]
        id: u64,
    }
    // Prima la versione: un comando di un'altra versione potrebbe non essere
    // nemmeno decodificabile, e l'errore giusto è questo.
    let header: Header = match serde_json::from_slice(line) {
        Ok(h) => h,
        Err(e) => return Response::err(0, format!("richiesta JSON non valida: {e}")),
    };
    if header.version != PROTOCOL_VERSION {
        return Response::err(
            header.id,
            "applicazione e demone hanno versioni diverse: reinstalla e riavvia il demone",
        );
    }
    let request: Request = match serde_json::from_slice(line) {
        Ok(r) => r,
        Err(e) => return Response::err(header.id, format!("comando non valido: {e}")),
    };
    let (reply, response) = sync_channel(1);
    if engine.try_send(Job { request, reply }).is_err() {
        return Response::err(header.id, "demone occupato, riprova");
    }
    response
        .recv_timeout(REPLY_TIMEOUT)
        .unwrap_or_else(|_| Response::err(header.id, "il demone non ha risposto in tempo"))
}

fn send(mut stream: UnixStream, response: &Response) {
    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
    match serde_json::to_vec(response) {
        Ok(mut json) => {
            json.push(b'\n');
            // Il client può essersene andato: non è un errore del demone.
            let _ = stream.write_all(&json);
        }
        Err(e) => eprintln!("serializzazione risposta fallita: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{Command, State};
    use crate::sysfs::TempRoot;
    use std::io::{BufRead, BufReader};

    /// Server con un motore finto che risponde sempre con uno stato vuoto.
    fn start(root: &TempRoot) -> std::path::PathBuf {
        let path = root.path().join("control.sock");
        let listener = bind(&path, Access::Owner).unwrap();
        let (tx, rx) = sync_channel::<Job>(4);
        std::thread::spawn(move || {
            for job in rx {
                let _ = job
                    .reply
                    .send(Response::ok(job.request.id, State::default()));
            }
        });
        std::thread::spawn(move || serve(listener, tx));
        path
    }

    fn ask(path: &Path, bytes: &[u8]) -> Response {
        let mut s = UnixStream::connect(path).unwrap();
        let _ = s.write_all(bytes);
        let mut line = String::new();
        BufReader::new(s).read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    fn state_request() -> Vec<u8> {
        let request = Request {
            version: PROTOCOL_VERSION,
            id: 7,
            command: Command::State,
        };
        let mut v = serde_json::to_vec(&request).unwrap();
        v.push(b'\n');
        v
    }

    #[test]
    fn answers_and_reports_bad_requests() {
        let root = TempRoot::new();
        let path = start(&root);
        let ok = ask(&path, &state_request());
        assert!(ok.ok && ok.id == 7 && ok.state.is_some());
        assert!(!ask(&path, b"non json\n").ok);
        let old = ask(&path, b"{\"id\":3,\"command\":{\"cmd\":\"set_profile\"}}\n");
        assert_eq!(old.id, 3);
        assert!(old.error.unwrap().contains("versioni diverse"));
    }

    #[test]
    fn slow_client_does_not_block_others() {
        let root = TempRoot::new();
        let path = start(&root);
        let mut slow = UnixStream::connect(&path).unwrap();
        slow.write_all(b"{").unwrap();
        let begin = Instant::now();
        assert!(ask(&path, &state_request()).ok);
        assert!(begin.elapsed() < Duration::from_secs(1));
        let mut line = String::new();
        BufReader::new(slow).read_line(&mut line).unwrap();
        assert!(line.contains("\"ok\":false"));
        assert!(begin.elapsed() < REQUEST_TIMEOUT + Duration::from_secs(2));
    }

    #[test]
    fn oversized_request_is_refused() {
        let root = TempRoot::new();
        let path = start(&root);
        let error = ask(&path, &vec![b'x'; MAX_REQUEST + 8192]).error.unwrap();
        assert!(error.contains("troppo grande"), "{error}");
    }

    #[test]
    fn client_limit_is_enforced_and_released() {
        let root = TempRoot::new();
        let path = start(&root);
        let idle: Vec<_> = (0..MAX_CLIENTS)
            .map(|_| UnixStream::connect(&path).unwrap())
            .collect();
        std::thread::sleep(Duration::from_millis(200));
        assert!(ask(&path, &state_request())
            .error
            .unwrap()
            .contains("troppi client"));
        drop(idle);
        std::thread::sleep(Duration::from_millis(200));
        assert!(ask(&path, &state_request()).ok);
    }

    #[test]
    fn socket_is_private_and_exclusive() {
        let root = TempRoot::new();
        let path = root.path().join("control.sock");
        let first = bind(&path, Access::Owner).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(
            bind(&path, Access::Owner).unwrap_err().kind(),
            ErrorKind::AddrInUse
        );
        drop(first);
        // Socket rimasto da un'uscita improvvisa: si può riusare.
        bind(&path, Access::Owner).unwrap();
    }

    #[test]
    fn group_lookup() {
        assert_eq!(group_gid("root"), Some(0));
        assert_eq!(group_gid("gruppo-che-non-esiste"), None);
    }
}
