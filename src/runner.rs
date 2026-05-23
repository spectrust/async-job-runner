//! General-purpose job runner

use std::sync::Arc;

use futures::{FutureExt, future::BoxFuture};
use otel_metric_utils::{KeyValue, PersistentMetricTimer, TimerGeneratingMetric};
use tracing::{Instrument, error_span, info};

use crate::{
    StandardConfig,
    config::ErrorHandling,
    job::{BoxedWrappedJob, Job, ToWrappedJob, WrappedJob},
};

/// The job runner itself.
///
/// Provides a method to construct the runner from the environment, with jobs
/// pulled from the `JOB_SPECS` const, along with a method to start running
/// all specified jobs in the background.
pub struct JobRunner<'a, Context, Meta> {
    ctx: &'a Arc<Context>,
    jobs: Vec<BoxedWrappedJob<Context, Meta>>,
    timer: PersistentMetricTimer,
}
impl<'a, Context, Meta: 'static> JobRunner<'a, Context, Meta> {
    /// Constructs a runner from the environment.
    ///
    /// Grabs individual job configs from the env for any job defined in the
    /// `Job` enum. Jobs that aren't enabled are ignored. If any job has
    /// missing required config vars or invalid config vars, an error is
    /// returned.
    pub fn for_jobs<
        'b,
        E,
        V: AsRef<dyn ToWrappedJob<Context, Meta, E>> + 'b,
        I: IntoIterator<Item = V>,
    >(
        job_specs: I,
        ctx: &'a Arc<Context>,
        timer: PersistentMetricTimer,
    ) -> Result<JobRunner<'a, Context, Meta>, E> {
        let runner = Self {
            ctx,
            timer,
            jobs: job_specs
                .into_iter()
                .filter_map(|spec| spec.as_ref().try_as_job())
                .collect::<Result<Vec<Box<dyn WrappedJob<Context, Meta>>>, E>>()?,
        };

        info!(
            jobs = ?runner.jobs.iter().map(|job| job.name()).collect::<Vec<_>>(),
            "lib_scheduling: constructed job runner",
        );

        Ok(runner)
    }

    /// Runs all jobs in the background, consuming the runner.
    ///
    /// The jobs will be farmed out via `tokio::spawn()` to whatever the default
    /// executor is.
    pub fn run(self)
    where
        Context: 'static + Send + Sync,
    {
        self.jobs.into_iter().for_each(|mut job| {
            info!(
                name = job.name(),
                conf = ?job.conf(),
                "lib_scheduling: starting job loop"
            );

            // Clone the Arc around the RwLock so that we can move it into the future.
            let ctx = self.ctx.clone();
            // Clone the timing metric to pass in to the job context.
            let timer = self.timer.clone();
            tokio::spawn(
                async move {
                    info!(name = job.name(), "lib_scheduling: running job loop");
                    job.run(ctx, timer).in_current_span().await
                }
                // ensure any exterior spans applied to the run don't get lost
                // when we spawn a new task
                .in_current_span(),
            );
        });
    }
}

/// A wrapper around a background job that provides common job configuration and
/// a method to run the background job with the appropriate scheduling.
#[derive(Debug)]
pub(crate) struct RunnerJob<T>
where
    T: std::fmt::Debug,
{
    /// Common job configuration.
    conf: StandardConfig,

    /// The wrapped background job.
    job: T,

    /// A common span for the job.
    span: tracing::Span,
}
impl<T> RunnerJob<T>
where
    T: std::fmt::Debug,
    T: Job,
    // The background job must be thread-safe and owned so we can spawn a task with it.
    T: Send + Sync + 'static,
{
    /// Constructs a JobConfig for the job from the environment, if possible.
    ///
    /// Returns None if the job is not specified to be enabled in the environment.
    /// If enabled, returns a result of parsing the job's configuration from the
    /// environment.
    pub(crate) fn try_from_env() -> Option<Result<Self, T::Error>> {
        StandardConfig::try_from_env::<T>().map(|res| {
            res.and_then(|conf| {
                let job = T::try_from_env()?;
                Ok(Self {
                    span: Self::make_span(&conf),
                    conf,
                    job,
                })
            })
        })
    }

    /// Constructs the job config from the environment and returns it as a
    /// boxed `RunJob` trait object so that it can be a part of a dynamic vec
    /// of jobs.
    #[expect(clippy::type_complexity)]
    pub(crate) fn try_from_env_boxed()
    -> Option<Result<BoxedWrappedJob<T::Context, T::Metadata>, T::Error>> {
        Self::try_from_env().map(|res| {
            res.map(|job| -> Box<dyn WrappedJob<T::Context, T::Metadata>> { Box::new(job) })
        })
    }

    /// Runs the job.
    ///
    /// In a loop, waits for the job's specified interval, and then calls the
    /// job's runner function. If the job errors, handles errors appropriately
    /// given the job's configuration. Otherwise, just waits for the next tick
    /// and then calls the runner again.
    async fn run(&mut self, ctx: Arc<T::Context>, timer: PersistentMetricTimer) {
        let mut scheduler = self.conf.schedule.to_scheduler();

        loop {
            // Wait until the job's next scheduled execution time.
            scheduler.wait().await;

            // Start the job timer.
            let t = timer.timer_owned_attributes(vec![KeyValue::new("job", T::name())]);

            // Run the job, handling errors according to its config
            match self.job.execute(&ctx).inspect(move |_| t.record()).await {
                // If the job succeeded, move on to the next iteration,
                // which will wait for the next tick and then execute
                // the job again
                Ok(_) => continue,
                // If the job failed, check its error-handling config
                // for how to proceed.
                err @ Err(_) => {
                    if self.conf.error_handling.should_log() {
                        // Log the error and then toss the result,
                        // since none of our error-handling strategies
                        // require the result to still exist.
                        err.inspect_err(|e| {
                            tracing::error!(
                                parent: &self.span,
                                error = e.to_string(),
                                "lib_scheduling: error when running job: {}",
                                self.name(),
                            )
                        })
                        .ok();
                    }
                    match self.conf.error_handling {
                        ErrorHandling::LogAndContinue => continue,
                        // Break the loop, which will be the end of this
                        // background task until spec-proxy restarts.
                        ErrorHandling::LogAndCancel => break,
                        ErrorHandling::Ignore => continue,
                    }
                }
            }
        }
    }

    fn make_span(conf: &StandardConfig) -> tracing::Span {
        error_span!(
            "lib_scheduling::job",
            name = T::name(),
            conf = ?conf,
        )
    }
}
impl<T> WrappedJob<T::Context, T::Metadata> for RunnerJob<T>
where
    T: Job + Send + Sync,
    T: std::fmt::Debug,
    T: 'static,
{
    /// Returns a boxed future that will run the job when polled.
    fn run(&mut self, ctx: Arc<T::Context>, timer: PersistentMetricTimer) -> BoxFuture<'_, ()> {
        let span = self.span.clone();
        async move { Self::run(self, ctx, timer).instrument(span).await }.boxed()
    }

    /// Returns the name of the wrapped job.
    fn name(&self) -> &'static str {
        T::name()
    }

    fn conf(&self) -> &StandardConfig {
        &self.conf
    }

    fn meta() -> &'static T::Metadata {
        T::meta()
    }
}
