//! The exporter supplies the local archive. Its owner removes temporary files
//! even if the peer disconnects before a transfer finishes.
pub struct Exported {
    pub path: std::path::PathBuf,
    pub logs: usize,
    pub warnings: usize,
    ephemeral: bool,
}
impl Drop for Exported {
    fn drop(&mut self) {
        if self.ephemeral {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

impl Exported {
    pub fn new(path: std::path::PathBuf, logs: usize, warnings: usize, ephemeral: bool) -> Self {
        Self {
            path,
            logs,
            warnings,
            ephemeral,
        }
    }
}

pub trait Export: Send {
    fn try_recv(&self) -> Result<ExportedResult, std::sync::mpsc::TryRecvError>;
    fn progress(&self) -> super::Progress;
}

pub type ExportedResult = Result<Exported, String>;
