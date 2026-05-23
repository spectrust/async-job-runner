//! Common Job definition, and traits that Jobs must implement.

use std::{marker::PhantomData, str::FromStr, sync::Arc};

use futures::future::BoxFuture;
use otel_metric_utils::PersistentMetricTimer;

use crate::{
    config::{ConfigError, StandardConfig},
    runner::RunnerJob,
};

/// Simple type alias to avoid excessive type complexity in signatures.
pub(crate) type BoxedWrappedJob<Context, Meta> = Box<dyn WrappedJob<Context, Meta>>;

/// A trait that indicates a type can be converted to a RunJob implementer.
pub trait ToWrappedJob<Context, Meta, Error> {
    /// Returns the object as a wrapped job.
    ///
    /// Returns None if the job is not enabled, otherwise the result of
    /// loading the job's configuration from the environment and instantiating
    /// the job wrapper.
    fn try_as_job(&self) -> Option<Result<BoxedWrappedJob<Context, Meta>, Error>>;

    fn meta(&self) -> &'static Meta;
}

/// A wrapper doing that does the basic job loop and handles scheduling.
pub trait WrappedJob<Context, Meta>: Send + Sync {
    /// Runs the job according to its schedule.
    fn run(&mut self, ctx: Arc<Context>, timer: PersistentMetricTimer) -> BoxFuture<'_, ()>;

    /// Returns the name of the job.
    fn name(&self) -> &'static str;

    /// Returns the job's configuration
    fn conf(&self) -> &StandardConfig;

    /// Returns the job's metadata
    fn meta() -> &'static Meta
    where
        Self: Sized;
}

/// A zero-sized generic type whose const instantiation provides a handle for
/// constructing a job at runtime.
///
/// A JobSpec implements `ToWrappedJob`, constructing the generically associated
/// job type via the environment.
///
/// A JobSpec can be used as a dyn type to accumulate jobs to be instantiated,
/// either at runtime or as statics/consts.
pub struct JobSpec<T> {
    _phantom: PhantomData<T>,
}
impl<T> Default for JobSpec<T> {
    fn default() -> Self {
        Self::new()
    }
}
impl<T> JobSpec<T> {
    /// Constructs an instance of our zero-sized type.
    pub const fn new() -> Self {
        Self {
            _phantom: PhantomData,
        }
    }
}
impl<T> ToWrappedJob<T::Context, T::Metadata, T::Error> for JobSpec<T>
where
    T: Job + Send + Sync,
    T: std::fmt::Debug + Default,
    T: 'static,
{
    /// Converts the spec to a JobWrapper and returns as a trait object.
    fn try_as_job(&self) -> Option<Result<BoxedWrappedJob<T::Context, T::Metadata>, T::Error>> {
        RunnerJob::<T>::try_from_env_boxed()
    }

    fn meta(&self) -> &'static T::Metadata {
        T::meta()
    }
}

pub trait ToSpec<T: Job> {
    fn spec() -> Box<dyn ToWrappedJob<T::Context, T::Metadata, T::Error>>;
}
impl<T> ToSpec<T> for T
where
    T: Job + Send + Sync,
    T: std::fmt::Debug + Default,
    T: 'static,
{
    fn spec() -> Box<dyn ToWrappedJob<T::Context, T::Metadata, T::Error>> {
        Box::new(JobSpec::<T>::new())
    }
}

/// A trait that must be implemented by any background jobs.
pub trait Job {
    type Context: Send + Sync;
    type Metadata: Send + Sync;
    type Error: From<ConfigError> + std::fmt::Display;

    /// A name for the job, used to determine environment variables for job configuration
    /// and to construct log/error messages for the job.
    ///
    /// The job name should be ASCII-only.
    fn name() -> &'static str;

    fn meta() -> &'static Self::Metadata;

    /// A method to construct the job from the environment, which should include
    /// loading any job configuration from environment variables.
    fn try_from_env() -> Result<Self, Self::Error>
    where
        Self: Sized;

    /// A method to execute the job.
    ///
    /// The execute method should run a single invocation of the job. Looping
    /// and scheduling is all taken care of by the job runner.
    fn execute<'a>(&'a self, ctx: &'a Arc<Self::Context>)
    -> BoxFuture<'a, Result<(), Self::Error>>;

    /// Method to construct an environment variable name for the job, given
    /// the job name.
    ///
    /// For example, for a job whose name is `eat_tacos`, and a configuration key
    /// `count`, the generated environment variable would be `JOB_EAT_TACOS_COUNT`.
    ///
    /// Env var keys should be ASCII-only.
    fn env_var_name(key: &str) -> String {
        format!(
            "JOB_{}_{}",
            // Apparently the POSIX standard doesn't require that env var names
            // be ASCII, but in practice, shells require something like
            // [a-zA-Z_]+[a-zA-Z0-9_]*, i.e. the rules for C variable names.
            // If we're trying to do anything else, we're already doomed.
            Self::name().to_ascii_uppercase(),
            key.to_ascii_uppercase()
        )
    }

    /// Construct an env var from the key for the job (see `Job::env_var_name`),
    /// and then parse a value of the desired type from the environment.
    ///
    /// The return value will be an Err if the env var is present and its value
    /// cannot not be parsed. Otherwise, it will be an Ok containing an
    /// Option. The Option will be None if the env var is not present or if its
    /// value is the empty string, otherwise it will be Some with the parsed
    /// value.
    fn parse_env_var<T>(key: &str) -> std::result::Result<Option<T>, <T as FromStr>::Err>
    where
        T: FromStr,
    {
        std::env::var(Self::env_var_name(key))
            .ok()
            .filter(|v| !v.is_empty())
            .map(|var| var.parse())
            .transpose()
    }

    /// Whether the job should be enabled by default.
    ///
    /// Most jobs need to be explicitly enabled by setting the
    /// `JOB_<JOB_NAME>_ENABLED` environment variables to `true` or `1`.
    /// Jobs that are default enabled, on the other hand, are enabled _unless_
    /// the `JOB_<JOB_NAME>_ENABLED` environment variable is set to `false` or
    /// `0`.
    fn default_enabled() -> bool {
        false
    }

    /// Default configuration for the job.
    ///
    /// Default configuration values returned by this method will be used when
    /// environment variables for a given job are not set.
    fn default_config() -> StandardConfig {
        Default::default()
    }
}
