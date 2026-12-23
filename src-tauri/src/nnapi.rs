//! NNAPI crash-guard markers: the file-based state that decides whether the
//! pose detector may start on the NPU/GPU this session, and what happens
//! after a successful (or crashed) attempt.
//!
//! Some device NNAPI drivers crash natively during graph compilation or
//! session commit — a segfault the `Result` chain cannot catch — so the
//! accelerated path is gated behind an explicit consent, a proof marker from
//! a previous success, and a crash marker that survives a crash to force CPU
//! on the next launch.
//!
//! Extracted from the command layer (`pose_frame`, `nnapi_state`,
//! `clear_nnapi_crash_guard`) so the decision table is unit-testable without
//! a Tauri runtime.

use std::fs;
use std::path::{Path, PathBuf};

/// Crash marker: armed BEFORE session creation, disarmed after the first
/// successful frame; survives a crash to force CPU next launch.
pub const ATTEMPT_FILE: &str = "nnapi_attempt.flag";
/// Proof marker: written after the first successful NNAPI frame, so a proven
/// device may start NNAPI automatically on later launches.
pub const PROVEN_FILE: &str = "nnapi_ok.flag";

/// The two marker files inside the app data dir.
pub struct Flags {
    attempt: PathBuf,
    proven: PathBuf,
}

impl Flags {
    pub fn new(dir: &Path) -> Self {
        Self {
            attempt: dir.join(ATTEMPT_FILE),
            proven: dir.join(PROVEN_FILE),
        }
    }

    /// True while a previous NNAPI attempt crashed the process: the detector
    /// must stay on CPU until the user re-enables the toggle.
    pub fn attempt_active(&self) -> bool {
        self.attempt.exists()
    }

    /// True once an NNAPI session has survived a full frame on this device.
    pub fn proven(&self) -> bool {
        self.proven.exists()
    }

    /// The decision for one frame / one UI read: NNAPI runs only when the
    /// toggle is on AND (this install consented OR the device proved itself)
    /// AND no live crash guard. A persisted toggle from an older build must
    /// not crash-loop.
    pub fn decide(&self, enabled: bool, consent: bool) -> bool {
        !self.attempt_active() && enabled && (consent || self.proven())
    }

    /// Arm the crash guard BEFORE the detector is built: the crash can happen
    /// during session commit, not just on the first frame.
    pub fn arm(&self) -> std::io::Result<()> {
        fs::write(&self.attempt, b"1")
    }

    /// First successful NNAPI frame: disarm the crash guard and record the
    /// proof so later launches may start the accelerator automatically.
    pub fn survive(&self) {
        let _ = fs::remove_file(&self.attempt);
        if !self.proven.exists() {
            let _ = fs::write(&self.proven, b"1");
        }
    }

    /// Clear the crash guard so the next session retries the accelerator
    /// (called when the user re-enables the toggle).
    pub fn clear(&self) {
        let _ = fs::remove_file(&self.attempt);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A unique-per-test directory under the system temp dir.
    fn tmp_dir(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("bandlog-nnapi-{name}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn fresh_install_without_consent_stays_on_cpu() {
        let dir = tmp_dir("fresh");
        let f = Flags::new(&dir);
        assert!(!f.decide(false, false));
        // Persisted toggle, no consent, no proof: still CPU.
        assert!(!f.decide(true, false));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn consent_enables_without_proof() {
        let dir = tmp_dir("consent");
        let f = Flags::new(&dir);
        assert!(f.decide(true, true));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn survive_disarms_guard_and_records_proof() {
        let dir = tmp_dir("survive");
        let f = Flags::new(&dir);
        f.arm().unwrap();
        assert!(f.attempt_active());
        assert!(!f.decide(true, true), "crash guard wins over consent");
        f.survive();
        assert!(!f.attempt_active());
        assert!(f.proven());
        // Proven device: NNAPI allowed without the consent flag.
        assert!(f.decide(true, false));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn clear_forces_retry_after_crash() {
        let dir = tmp_dir("clear");
        let f = Flags::new(&dir);
        f.arm().unwrap();
        assert!(!f.decide(true, true));
        f.clear();
        assert!(!f.attempt_active());
        assert!(f.decide(true, true));
        fs::remove_dir_all(&dir).unwrap();
    }
}
