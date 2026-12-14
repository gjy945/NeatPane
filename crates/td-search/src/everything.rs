//! Optional Everything integration through its command-line client.
//!
//! Everything's `es.exe` is a stable, documented interface; using it avoids
//! reimplementing the private IPC window protocol. When `es.exe` is missing,
//! search still works over the local index.

use std::path::{Path, PathBuf};
use std::process::Command;

use thiserror::Error;

use crate::index::{SearchEntry, SearchKind};

/// Errors from the Everything command-line client.
#[derive(Debug, Error)]
pub enum EverythingError {
    /// `es.exe` was not found.
    #[error("Everything CLI (es.exe) is not installed")]
    NotInstalled,
    /// The process could not be started or read.
    #[error("failed to run es.exe: {0}")]
    Io(#[from] std::io::Error),
}

/// A thin wrapper around the Everything command-line client.
#[derive(Debug, Clone)]
pub struct EverythingCli {
    program: PathBuf,
}

impl EverythingCli {
    /// Uses an explicit `es.exe` path.
    #[must_use]
    pub fn from_program(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
        }
    }

    /// Locates `es.exe` from an override, `PATH`, or the default install.
    #[must_use]
    pub fn locate() -> Option<Self> {
        if let Some(program) = std::env::var_os("NEATPANE_EVERYTHING") {
            let program = PathBuf::from(program);
            if program.is_file() {
                return Some(Self::from_program(program));
            }
        }
        if let Some(paths) = std::env::var_os("PATH") {
            for directory in std::env::split_paths(&paths) {
                let candidate = directory.join("es.exe");
                if candidate.is_file() {
                    return Some(Self::from_program(candidate));
                }
            }
        }
        for variable in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(root) = std::env::var_os(variable) {
                let candidate = Path::new(&root).join("Everything").join("es.exe");
                if candidate.is_file() {
                    return Some(Self::from_program(candidate));
                }
            }
        }
        None
    }

    /// The executable in use.
    #[must_use]
    pub fn program(&self) -> &Path {
        &self.program
    }

    /// Searches file names and returns at most `limit` paths.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchEntry>, EverythingError> {
        if !self.program.is_file() {
            return Err(EverythingError::NotInstalled);
        }
        let mut command = Command::new(&self.program);
        command.arg("-n").arg(limit.max(1).to_string()).arg(query);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // CREATE_NO_WINDOW: do not flash a console window.
            command.creation_flags(0x0800_0000);
        }
        let output = command.output()?;
        Ok(parse_output(
            &String::from_utf8_lossy(&output.stdout),
            limit,
        ))
    }
}

/// Parses one path per line from `es.exe` output.
#[must_use]
pub fn parse_output(text: &str, limit: usize) -> Vec<SearchEntry> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(limit)
        .map(|line| SearchEntry {
            title: Path::new(line)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(line)
                .to_owned(),
            path: line.to_owned(),
            kind: SearchKind::Everything,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::parse_output;

    #[test]
    fn parses_paths_and_uses_file_names_as_titles() {
        let hits = parse_output(
            "C:\\Users\\me\\report.pdf\r\nD:\\Media\\clip.mp4\r\n\r\n",
            10,
        );
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].title, "report.pdf");
        assert_eq!(hits[0].path, "C:\\Users\\me\\report.pdf");
        assert_eq!(hits[1].title, "clip.mp4");
    }

    #[test]
    fn limit_is_applied_after_blank_lines() {
        let hits = parse_output("a\n\nb\nc\n", 2);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[1].title, "b");
    }
}
