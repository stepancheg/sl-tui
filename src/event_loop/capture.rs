use std::sync::Arc;
use std::sync::Mutex;

use crate::capture::spec::CaptureSpec;
use crate::repo::repo::DiffTool;

/// Shared capture configuration between the UI loop and the capture worker.
pub(crate) struct CaptureState {
    /// Capture command. Smartlog and `:` commands replace this and wake
    /// the capture loop.
    spec: Arc<Mutex<CaptureSpec>>,
    /// Repo tool for smartlog and `:diff` / `:show`. `None` when there is
    /// no repo (a PR diff started outside a working tree).
    pub(crate) tool: Option<DiffTool>,
}

impl CaptureState {
    pub(crate) fn new(spec: Arc<Mutex<CaptureSpec>>, tool: Option<DiffTool>) -> CaptureState {
        CaptureState { spec, tool }
    }

    pub(crate) fn status_mode_text(&self) -> String {
        self.spec.lock().unwrap().status_mode_text()
    }

    pub(crate) fn set_spec(&self, spec: CaptureSpec) {
        let mut slot = self.spec.lock().unwrap();
        *slot = spec;
    }

    /// Commit revision when viewing a single commit (`-c` / `:show`).
    pub(crate) fn commit_rev(&self) -> Option<String> {
        let spec = match self.spec.lock() {
            Ok(spec) => spec,
            Err(err) => err.into_inner(),
        };
        match &*spec {
            CaptureSpec::Commit { commit, .. } => Some(commit.clone()),
            _ => None,
        }
    }

    /// True when the stat page should display the commit header and message.
    pub(crate) fn shows_preamble(&self) -> bool {
        let spec = match self.spec.lock() {
            Ok(spec) => spec,
            Err(err) => err.into_inner(),
        };
        matches!(*spec, CaptureSpec::Commit { .. }) || spec.is_rev_prev()
    }
}
