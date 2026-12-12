//! Engine behind `sparring`: loads scenarios, plays the server side of a
//! protocol session against each client and reports what the clients did.
//!
//! ```no_run
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! use sparring_core::Run;
//!
//! let run = Run::builder()
//!     .scenario("scenarios/orders.yaml")?
//!     .start()
//!     .await?;
//! let address = run.address("orders").unwrap();
//! // … connect the client under test to `address` …
//! let report = run.finished().await;
//! assert!(report.passed(), "{report}");
//! # Ok(())
//! # }
//! ```
//!
//! The engine runs on the caller's tokio runtime. A client using blocking I/O
//! inside a current-thread `#[tokio::test]` starves the run: use
//! `#[tokio::test(flavor = "multi_thread")]` or an async client.

mod bytes_fmt;
mod codec;
mod duration;
mod engine;
mod fix;
mod junit;
mod report;
mod run;
mod scenario;

pub use duration::{DurationError, parse_duration};
pub use report::{
    ActionKind, ActionResult, ConnectionResult, Detail, DetailKind, Direction, Report, RunOutcome,
    ScenarioFailure, ScenarioResult, SessionMessage, Status, Warning,
};
pub use run::{Run, RunBuilder, ScenarioSource, StartError, StopHandle};
pub use scenario::{Diagnostic, Scenario, ScenarioError};

/// Version of this crate, so front ends can report which engine they run.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
