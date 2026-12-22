//! Salvataggio atomico dei file di stato JSON, con copia di riserva.
//!
//! La scrittura passa da un file temporaneo sincronizzato su disco e da una
//! rinomina: dopo un'interruzione di corrente esiste sempre una versione
//! completa. Un file illeggibile viene messo da parte, mai sovrascritto.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde::Serialize;

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

pub fn backup_path(path: &Path) -> PathBuf {
    sibling(path, ".bak")
}

pub fn corrupt_path(path: &Path) -> PathBuf {
    sibling(path, ".corrupt")
}

pub fn save<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let mut json = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    json.push(b'\n');
    if fs::read(path).is_ok_and(|old| old == json) {
        return Ok(());
    }
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("percorso senza directory"))?;
    fs::create_dir_all(dir)?;

    let tmp = sibling(path, ".tmp");
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    file.write_all(&json)?;
    file.sync_all()?;
    drop(file);

    // Se ci si ferma tra le due rinomine, `load` riparte dalla copia .bak.
    match fs::rename(path, backup_path(path)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    fs::rename(&tmp, path)?;
    File::open(dir)?.sync_all()
}

/// Carica un file con `parse`, ripiegando sulla copia di riserva.
/// `None` = nessuna versione utilizzabile.
pub fn load<T>(path: &Path, parse: impl Fn(&str) -> Result<T, String>) -> Option<T> {
    for candidate in [path.to_path_buf(), backup_path(path)] {
        let text = match fs::read_to_string(&candidate) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => {
                eprintln!("{}: {e}", candidate.display());
                continue;
            }
        };
        match parse(&text) {
            Ok(value) => {
                if candidate != path {
                    eprintln!("{}: ripristinato dalla copia di riserva", path.display());
                }
                return Some(value);
            }
            Err(e) => {
                let aside = corrupt_path(&candidate);
                eprintln!(
                    "{}: contenuto non valido ({e}), conservato in {}",
                    candidate.display(),
                    aside.display()
                );
                if let Err(e) = fs::rename(&candidate, &aside) {
                    eprintln!("{}: {e}", aside.display());
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sysfs::TempRoot;
    use std::os::unix::fs::PermissionsExt;

    fn parse(text: &str) -> Result<Vec<u32>, String> {
        serde_json::from_str(text).map_err(|e| e.to_string())
    }

    #[test]
    fn round_trip_keeps_previous_version_and_private_mode() {
        let r = TempRoot::new();
        let p = r.path().join("state/x.json");
        save(&p, &vec![1]).unwrap();
        save(&p, &vec![2]).unwrap();
        assert_eq!(load(&p, parse), Some(vec![2]));
        assert_eq!(
            parse(&fs::read_to_string(backup_path(&p)).unwrap()),
            Ok(vec![1])
        );
        assert_eq!(
            fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(!sibling(&p, ".tmp").exists());
    }

    #[test]
    fn unchanged_value_does_not_consume_the_backup() {
        let r = TempRoot::new();
        let p = r.path().join("x.json");
        save(&p, &vec![1]).unwrap();
        save(&p, &vec![2]).unwrap();
        save(&p, &vec![2]).unwrap();
        assert_eq!(
            parse(&fs::read_to_string(backup_path(&p)).unwrap()),
            Ok(vec![1])
        );
    }

    #[test]
    fn corrupt_file_falls_back_and_is_preserved() {
        let r = TempRoot::new();
        let p = r.path().join("x.json");
        save(&p, &vec![1]).unwrap();
        save(&p, &vec![2]).unwrap();
        fs::write(&p, "[2, ").unwrap();
        assert_eq!(load(&p, parse), Some(vec![1]));
        assert_eq!(fs::read_to_string(corrupt_path(&p)).unwrap(), "[2, ");
    }

    #[test]
    fn interrupted_rename_recovers() {
        let r = TempRoot::new();
        let p = r.path().join("x.json");
        save(&p, &vec![7]).unwrap();
        fs::rename(&p, backup_path(&p)).unwrap();
        assert_eq!(load(&p, parse), Some(vec![7]));
        assert_eq!(load(&r.path().join("manca.json"), parse), None);
    }
}
