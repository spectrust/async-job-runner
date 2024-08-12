//! This library provides job-scheduling facilities that can be used in any
//! context.
// ::START CLIPPY LINTS::
// This block is auto-generated. Please do not edit it directly! If you would
// like to make changes, make them in `scripts/insert-clippy-lints.sh`.
#![deny(clippy::future_not_send)]
#![deny(clippy::float_cmp)]
#![deny(clippy::float_cmp_const)]
#![deny(clippy::float_equality_without_abs)]
#![deny(clippy::lossy_float_literal)]
#![cfg_attr(not(debug_assertions), deny(clippy::todo))]
#![cfg_attr(debug_assertions, warn(clippy::todo))]
#![warn(clippy::uninlined_format_args)]
// ::END CLIPPY LINTS::

mod config;
mod job;
mod runner;
mod scheduler;

pub use config::{ConfigError, ErrorHandling, IntervalConfig, SchedulingConfig, StandardConfig};
pub use job::{Job, JobSpec, ToSpec, ToWrappedJob};
pub use runner::JobRunner;
