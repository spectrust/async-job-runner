//! This library provides job-scheduling facilities that can be used in any
//! context.

mod config;
mod job;
mod runner;
mod scheduler;

pub use config::{ConfigError, ErrorHandling, IntervalConfig, SchedulingConfig, StandardConfig};
pub use job::{Job, JobSpec, ToSpec, ToWrappedJob};
pub use runner::JobRunner;
