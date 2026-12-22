//! Errori del livello hardware.

use std::fmt;
use std::io;
use std::path::Path;

#[derive(Debug)]
pub enum HwError {
    /// La macchina (o il kernel) non offre la funzione richiesta.
    Unsupported(String),
    /// Valore rifiutato prima di toccare l'hardware.
    Invalid(String),
    /// Lettura o scrittura fallita su un file di sistema.
    Io { path: String, source: io::Error },
    /// Il dispositivo o il driver ha rifiutato l'operazione.
    Failed(String),
}

pub type HwResult<T> = Result<T, HwError>;

impl HwError {
    pub fn io(path: impl AsRef<Path>, source: io::Error) -> Self {
        Self::Io {
            path: path.as_ref().display().to_string(),
            source,
        }
    }

    pub fn unsupported(what: impl Into<String>) -> Self {
        Self::Unsupported(what.into())
    }

    pub fn invalid(why: impl Into<String>) -> Self {
        Self::Invalid(why.into())
    }

    pub fn failed(why: impl Into<String>) -> Self {
        Self::Failed(why.into())
    }

    pub fn is_unsupported(&self) -> bool {
        matches!(self, Self::Unsupported(_))
    }
}

impl fmt::Display for HwError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(what) => write!(f, "{what}: non supportato su questa macchina"),
            Self::Invalid(why) | Self::Failed(why) => f.write_str(why),
            Self::Io { path, source } => write!(f, "{path}: {source}"),
        }
    }
}

impl std::error::Error for HwError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Esito di un'applicazione composta: ogni passo viene tentato, e chi chiama
/// decide se una funzione assente è un problema.
#[derive(Debug, Default)]
pub struct Report {
    pub missing: Vec<String>,
    pub failed: Vec<String>,
}

impl Report {
    pub fn add(&mut self, step: &str, result: HwResult<()>) {
        match result {
            Ok(()) => {}
            Err(e) if e.is_unsupported() => self.missing.push(format!("{step}: {e}")),
            Err(e) => self.failed.push(format!("{step}: {e}")),
        }
    }

    pub fn merge(&mut self, other: Report) {
        self.missing.extend(other.missing);
        self.failed.extend(other.failed);
    }

    /// Tutto applicato, funzioni assenti comprese.
    pub fn is_complete(&self) -> bool {
        self.missing.is_empty() && self.failed.is_empty()
    }

    pub fn messages(&self) -> impl Iterator<Item = &String> {
        self.failed.iter().chain(&self.missing)
    }

    /// Per i comandi interattivi: ciò che manca non è un errore.
    pub fn into_result(self) -> HwResult<()> {
        if self.failed.is_empty() {
            Ok(())
        } else {
            Err(HwError::Failed(self.failed.join("; ")))
        }
    }
}
