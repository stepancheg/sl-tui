use std::sync::Arc;
use std::sync::Mutex;

use crate::capture::spec::CaptureSpec;
use crate::capture::worker::CaptureControl;
use crate::repo::repo::DiffTool;

/// Shared capture configuration between the UI loop and the capture worker.
pub(crate) struct CaptureState {
    /// Capture command. Smartlog and `:` commands replace this and wake
    /// the capture loop.
    spec: Arc<Mutex<CaptureSpec>>,
    /// Repo tool for smartlog and `:diff` / `:show`. `None` when there is
    /// no repo (a PR diff started outside a working tree).
    pub(crate) tool: Option<DiffTool>,
    control: CaptureControl,
}

impl CaptureState {
    pub(crate) fn new(
        spec: Arc<Mutex<CaptureSpec>>,
        tool: Option<DiffTool>,
        control: CaptureControl,
    ) -> CaptureState {
        CaptureState {
            spec,
            tool,
            control,
        }
    }

    pub(crate) fn enable(&self) {
        self.control.enable();
    }

    pub(crate) fn disable(&self) {
        self.control.disable();
    }

    pub(crate) fn refresh(&self) {
        self.control.refresh();
    }

    #[cfg_attr(not(test), expect(dead_code))]
    pub(crate) fn is_active(&self) -> bool {
        self.control.is_active()
    }

    pub(crate) fn mode_status(&self) -> String {
        self.spec.lock().unwrap().mode_status()
    }

    pub(crate) fn status_mode_text(&self) -> String {
        self.spec.lock().unwrap().status_mode_text()
    }

    pub(crate) fn set_spec(&self, spec: CaptureSpec) {
        let mut slot = self.spec.lock().unwrap();
        *slot = spec;
    }

    /// True when the active capture spec is the default working-copy diff (`diff -r .`).
    pub(crate) fn is_default_working_copy(&self) -> bool {
        let spec = match self.spec.lock() {
            Ok(spec) => spec,
            Err(err) => err.into_inner(),
        };
        matches!(*spec, CaptureSpec::Live { rev: None, .. })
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
