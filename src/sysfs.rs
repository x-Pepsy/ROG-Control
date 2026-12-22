//! Accesso a sysfs/procfs attraverso una radice configurabile.
//!
//! In produzione la radice è `/`. Nei test (e con `ROG_CONTROL_ROOT` durante lo
//! sviluppo) è una directory finta: nessun test tocca l'hardware reale.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use crate::error::{HwError, HwResult};

#[derive(Clone)]
pub struct Sys {
    root: PathBuf,
    #[cfg(test)]
    kernel: Option<std::sync::Arc<dyn FakeKernel>>,
}

/// Comportamento del kernel simulato nei test: può rifiutare una scrittura o
/// produrre effetti collaterali, come fanno i driver reali.
#[cfg(test)]
pub trait FakeKernel: Send + Sync {
    fn before_write(&self, _sys: &Sys, _path: &str, _value: &str) -> std::io::Result<()> {
        Ok(())
    }
    fn after_write(&self, _sys: &Sys, _path: &str, _value: &str) {}
}

impl Default for Sys {
    fn default() -> Self {
        Self::new("/")
    }
}

impl Sys {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            #[cfg(test)]
            kernel: None,
        }
    }

    #[cfg(test)]
    pub fn with_kernel(mut self, kernel: std::sync::Arc<dyn FakeKernel>) -> Self {
        self.kernel = Some(kernel);
        self
    }

    /// Percorso reale di un percorso assoluto "logico" (`/sys/...`).
    pub fn path(&self, path: impl AsRef<Path>) -> PathBuf {
        let p = path.as_ref();
        self.root.join(p.strip_prefix("/").unwrap_or(p))
    }

    pub fn exists(&self, path: impl AsRef<Path>) -> bool {
        self.path(path).exists()
    }

    pub fn read(&self, path: impl AsRef<Path>) -> Option<String> {
        fs::read_to_string(self.path(path))
            .ok()
            .map(|s| s.trim().to_string())
    }

    pub fn read_num<T: FromStr>(&self, path: impl AsRef<Path>) -> Option<T> {
        self.read(path)?.parse().ok()
    }

    /// Elenca una directory restituendo percorsi logici, in ordine stabile.
    pub fn list(&self, dir: impl AsRef<Path>) -> Vec<PathBuf> {
        let dir = dir.as_ref();
        let Ok(entries) = fs::read_dir(self.path(dir)) else {
            return Vec::new();
        };
        let mut out: Vec<PathBuf> = entries.flatten().map(|e| dir.join(e.file_name())).collect();
        out.sort();
        out
    }

    /// Come `write`, con un errore che distingue le funzioni assenti.
    pub fn set(&self, path: impl AsRef<Path>, value: &str) -> HwResult<()> {
        let path = path.as_ref();
        self.write(path, value).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => HwError::unsupported(path.display().to_string()),
            _ => HwError::io(path, e),
        })
    }

    /// Scrive un attributo esistente. Non crea mai file nuovi.
    pub fn write(&self, path: impl AsRef<Path>, value: &str) -> std::io::Result<()> {
        let path = path.as_ref();
        #[cfg(test)]
        if let Some(k) = &self.kernel {
            k.before_write(self, &path.to_string_lossy(), value)?;
        }
        let mut options = OpenOptions::new();
        options.write(true);
        // Su sysfs O_TRUNC è ignorato; sulla radice finta evita residui.
        options.truncate(true);
        options.open(self.path(path))?.write_all(value.as_bytes())?;
        #[cfg(test)]
        if let Some(k) = &self.kernel {
            k.after_write(self, &path.to_string_lossy(), value);
        }
        Ok(())
    }
}

/// Radice temporanea che si cancella da sola.
#[cfg(test)]
pub struct TempRoot(PathBuf);

#[cfg(test)]
impl Default for TempRoot {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
impl TempRoot {
    pub fn new() -> Self {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "rog-control-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn put(&self, path: &str, value: &str) -> &Self {
        let p = self.0.join(path.trim_start_matches('/'));
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, value).unwrap();
        self
    }

    pub fn get(&self, path: &str) -> String {
        fs::read_to_string(self.0.join(path.trim_start_matches('/')))
            .unwrap_or_default()
            .trim()
            .to_string()
    }
}

#[cfg(test)]
impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
