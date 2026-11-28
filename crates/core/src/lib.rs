//! Engine for the Ableton Live auto-save companion.
//!
//! While an untitled Live set is open, the engine copies Live's own crash-recovery files
//! into a session folder. If Live exits without a save, it puts them back so that Live
//! offers to recover the set on its next launch. A manual save deletes the session, and
//! sessions older than the retention period (24 h by default) are deleted.
//!
//! See docs/architecture-plan.md and docs/phase0-test-procedure.md for the findings this
//! is based on.

pub mod config;
pub mod engine;
pub mod fingerprint;
pub mod janitor;
pub mod live;
pub mod logfile;
pub mod prefs;
pub mod restore;
pub mod savesignal;
pub mod session;
pub mod shadow;
pub mod snapshot;
