//! Engine behind `sparring`: loads scenarios, plays the server side of a
//! protocol session and reports what the client did.
//!
//! Front ends (the `sparring` CLI, the Python package) are thin wrappers
//! around this crate.

/// Version of this crate, so front ends can report which engine they run.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
