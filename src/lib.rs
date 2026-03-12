//! This library provides job-scheduling facilities that can be used in any
//! context.
// ::START CLIPPY LINTS::
// -------------------------------------------------------------------
// Non-default Lints
// -------------------------------------------------------------------
// This block is auto-generated. Please do not edit it directly! If you would
// like to make changes, either adjust the global lint settings in the
// root-level Cargo.toml, override at your own package's Cargo.toml,
// or, where you need build-level config, update in `scripts/insert-clippy-lints.sh`.
// -------------------------------------------------------------------
// Always allow printing in test code
#![cfg_attr(test, allow(clippy::dbg_macro))]
#![cfg_attr(test, allow(clippy::print_stdout))]
#![cfg_attr(test, allow(clippy::print_stderr))]
// -------------------------------------------------------------------
// ::END CLIPPY LINTS::

mod config;
mod job;
mod runner;
mod scheduler;

pub use config::{ConfigError, ErrorHandling, IntervalConfig, SchedulingConfig, StandardConfig};
pub use job::{Job, JobSpec, ToSpec, ToWrappedJob};
pub use runner::JobRunner;
