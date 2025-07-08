//! Job-related configuration

use strum_macros::{AsRefStr, EnumString, IntoStaticStr};
use tokio::time::MissedTickBehavior;
use tracing::info;

use crate::{Job, scheduler::Scheduler};

/// An enumeration of errors that can occur during instantiation of a job config.
#[derive(thiserror::Error, Debug)]
pub enum ConfigError {
    #[error("failed to parse environment variable for job '{0}': {1}: {2}")]
    ParseEnvInt(String, String, #[source] std::num::ParseIntError),
    #[error("failed to parse environment variable for job '{0}': {1}: {2}")]
    ParseEnvStr(String, String, #[source] strum::ParseError),
    #[error("failed to parse environment variable for job '{0}': {1}: {2}")]
    ParseEnv(String, String, String),
    #[error("failed to retrieve environment variable for job '{0}': {1}: {2}")]
    MissingEnvVar(String, String, #[source] std::env::VarError),
    #[error("invalid cron specification for job '{0}': {1}: {2}")]
    CronEnvVar(String, String, #[source] cron::error::Error),
    #[error("invalid cron specification: {0}")]
    CronSpec(#[source] cron::error::Error),
}

/// Error handling strategies for jobs.
#[derive(Copy, Clone, Debug, EnumString, IntoStaticStr, AsRefStr)]
#[strum(serialize_all = "snake_case")]
pub enum ErrorHandling {
    /// Log the failure and try again at the next interval
    LogAndContinue,
    /// Log the failure and do not attempt to run again at any future intervals
    LogAndCancel,
    /// Ignore the failure completely
    Ignore,
}
impl Default for ErrorHandling {
    fn default() -> Self {
        Self::LogAndContinue
    }
}
impl ErrorHandling {
    /// Returns whether the job should emit a log event if it returns an error.
    pub(crate) fn should_log(&self) -> bool {
        match self {
            ErrorHandling::LogAndContinue => true,
            ErrorHandling::LogAndCancel => true,
            ErrorHandling::Ignore => false,
        }
    }
}

/// Common job configuration for every job.
///
/// Jobs may parse additional environment data on instantiation for custom
/// configuration, but this standard config is automatically parsed and
/// loaded for every job.
#[derive(Debug)]
pub struct StandardConfig {
    /// How often the job should be run, in seconds.
    pub schedule: SchedulingConfig,

    /// Specification for what to do if the job returns an error.
    pub error_handling: ErrorHandling,
}
impl StandardConfig {
    const ENABLE_ENV_VAR_SUFFIX: &'static str = "ENABLE";
    const ERROR_HANDLING_ENV_VAR_SUFFIX: &'static str = "ERROR_HANDLING";

    /// Loads a job config from the environment.
    ///
    /// If the job is disabled, returns None and immediately stops parsing
    /// environment variables, so that missing or invalid env vars for a
    /// disabled job don't lead to an error.
    pub(crate) fn try_from_env<T: Job>() -> Option<Result<Self, T::Error>> {
        let default_enabled = T::default_enabled();

        let enabled = std::env::var(T::env_var_name(Self::ENABLE_ENV_VAR_SUFFIX))
            .ok()
            // If the env var is the empty string, use our default instead of
            // trying to parse
            .filter(|v| !v.is_empty())
            // Convert value to lowercase so we handle stuff like TRUE
            .map(|val| val.trim().to_ascii_lowercase())
            // Allow either `true` or `1` to signify enabled
            .map(|val| {
                if !default_enabled {
                    matches!(val.as_str(), "true" | "1")
                } else {
                    !matches!(val.as_str(), "false" | "0")
                }
            })
            // If not specified, use the default
            .unwrap_or(default_enabled);

        enabled
            .then(|| {
                Self::try_from_env_enabled::<T>().inspect(|_| {
                    info!("lib_scheduler: {} is enabled", T::name());
                })
            })
            .or_else(|| {
                info!("lib_scheduler: {} is disabled", T::name());
                None
            })
    }

    /// For an enabled job, parse the rest of the env vars.
    fn try_from_env_enabled<T: Job>() -> Result<Self, T::Error> {
        let name = T::name();
        let default_config = T::default_config();

        let schedule = SchedulingConfig::try_from_env::<T>()?;

        Ok(Self {
            schedule,
            error_handling: std::env::var(T::env_var_name(Self::ERROR_HANDLING_ENV_VAR_SUFFIX))
                // if this is absent or empty, that's fine, we'll use a default
                .ok()
                .filter(|v| !v.is_empty())
                .map(|val| {
                    ErrorHandling::try_from(val.to_ascii_lowercase().as_ref()).map_err(|e| {
                        ConfigError::ParseEnvStr(
                            name.to_owned(),
                            T::env_var_name(Self::ERROR_HANDLING_ENV_VAR_SUFFIX),
                            e,
                        )
                    })
                })
                .transpose()?
                .unwrap_or(default_config.error_handling),
        })
    }

    pub fn with_scheduling_config(mut self, schedule: SchedulingConfig) -> Self {
        self.schedule = schedule;
        self
    }
}
impl Default for StandardConfig {
    /// Defines default job config.
    fn default() -> Self {
        Self {
            schedule: SchedulingConfig::default(),
            error_handling: ErrorHandling::default(),
        }
    }
}

/// Configuration for job scheduling.
#[derive(Clone, Debug)]
pub enum SchedulingConfig {
    Interval(IntervalConfig),
    Cron(Box<CronConfig>),
}
impl SchedulingConfig {
    /// Constructs a cron scheduling config from a cron schedule.
    pub fn cron(schedule: &str) -> Result<Self, ConfigError> {
        let schedule = CronConfig {
            schedule: schedule.parse().map_err(ConfigError::CronSpec)?,
        };

        Ok(Self::Cron(schedule.into()))
    }

    pub fn interval(conf: IntervalConfig) -> Self {
        Self::Interval(conf)
    }

    /// Attempts to parse a scheduling config from the environment.
    ///
    /// Looks for both CRON and INTERVAL configs. If neither are found, the
    /// default config for the job will be used. If both are found, CRON will
    /// be preferred.
    pub(crate) fn try_from_env<T: Job>() -> Result<Self, T::Error> {
        let default_config = T::default_config();

        // We have multiple cases to consider:
        // - No env vars set, use default config
        // - Just CRON env var set, use cron
        // - Just INTERVAL env var set, use interval
        // - Both CRON & INTERVAL set, prefer CRON

        if let Some(conf) = CronConfig::try_from_env::<T>() {
            // Cron config was specified in env var. Error if anything about
            // it was unparseable.
            Ok(Self::Cron(conf?.into()))
        } else {
            // uninitialized b/c we might not need it, but defined here to scope ownership
            let new_default_conf: IntervalConfig;
            let default_interval_config = match &default_config.schedule {
                SchedulingConfig::Interval(conf) => conf,
                SchedulingConfig::Cron(_) => {
                    new_default_conf = IntervalConfig::default();
                    &new_default_conf
                }
            };
            if let Some(conf) = IntervalConfig::try_from_env::<T>(default_interval_config) {
                // Interval config was specified in env var. Error if anything about
                // it was unparseable.
                Ok(Self::Interval(conf?))
            } else {
                Ok(default_config.schedule)
            }
        }
    }

    pub(crate) fn to_scheduler(&self) -> Scheduler {
        Scheduler::from_config(self)
    }
}
impl Default for SchedulingConfig {
    fn default() -> Self {
        // Use Interval scheduling as a default, since the offset will prevent
        // multiple jobs with default scheduling from running at the same time.
        // However, most jobs should probably define their own scheduling.
        Self::Interval(IntervalConfig::default())
    }
}

#[derive(Debug, Clone)]
pub struct IntervalConfig {
    /// How often the job should be run, in seconds.
    pub interval: u64,

    /// Maximum offset time before starting a job.
    ///
    /// Prior to a job's first run, it is delayed by up to `max_offset_factor`
    /// times `interval` seconds, in order to attempt to ensure that multiple
    /// jobs on the same tick cycle are slightly offset from one another.
    pub max_offset_factor: u8,

    /// What to do if a job run is missed due to a job taking longer than the
    /// interval time.
    ///
    /// Default is "burst", which will run jobs as quickly as possible in
    /// sequence until "caught up" with the expected interval.
    ///
    /// Other options are "delay", which will start a new interval from the
    /// time that a delayed job finishes, and "skip", which will wait until
    /// the next originally scheduled interval after a delayed job completes
    /// before running the job again.
    pub missed_interval_behavior: tokio::time::MissedTickBehavior,
}
impl IntervalConfig {
    const INTERVAL_ENV_VAR_SUFFIX: &'static str = "INTERVAL";
    const MAX_OFFSET_FACTOR_ENV_VAR_SUFFIX: &'static str = "MAX_OFFSET_FACTOR";
    const MISSED_INTERVAL_BEHAVIOR_ENV_VAR_SUFFIX: &'static str = "MISSED_INTERVAL_BEHAVIOR";

    /// Attempts to construct an interval config from the environment.
    ///
    /// If no interval is specified in the environment, returns None. Otherwise
    /// attempts to parse other interval-related env vars.
    pub(crate) fn try_from_env<T: Job>(
        default_config: &IntervalConfig,
    ) -> Option<Result<Self, T::Error>> {
        let name = T::name();

        let interval_var = T::env_var_name(Self::INTERVAL_ENV_VAR_SUFFIX);
        let interval = std::env::var(&interval_var)
            .ok()
            .filter(|v| !v.is_empty())
            .map(|val| {
                val.parse::<u64>()
                    .map_err(|e| ConfigError::ParseEnvInt(name.to_owned(), interval_var, e))
            })?;

        Some(Self::try_from_env_inner::<T>(
            name,
            interval,
            default_config,
        ))
    }

    fn try_from_env_inner<T: Job>(
        name: &str,
        interval: Result<u64, ConfigError>,
        default_config: &IntervalConfig,
    ) -> Result<Self, T::Error> {
        let interval = interval?;

        let missed_interval_behavior = std::env::var(T::env_var_name(
            Self::MISSED_INTERVAL_BEHAVIOR_ENV_VAR_SUFFIX,
        ))
        .ok()
        .map(|val| match val.to_lowercase().as_str() {
            "burst" => Ok(tokio::time::MissedTickBehavior::Burst),
            "delay" => Ok(tokio::time::MissedTickBehavior::Delay),
            "skip" => Ok(tokio::time::MissedTickBehavior::Skip),
            _ => Err(ConfigError::ParseEnv(
                name.to_owned(),
                T::env_var_name(Self::MISSED_INTERVAL_BEHAVIOR_ENV_VAR_SUFFIX),
                "must be one of 'burst', 'delay', or 'skip'".to_owned(),
            )),
        })
        .transpose()?
        .unwrap_or(default_config.missed_interval_behavior);

        Ok(Self {
            interval,
            missed_interval_behavior,
            max_offset_factor: std::env::var(T::env_var_name(
                Self::MAX_OFFSET_FACTOR_ENV_VAR_SUFFIX,
            ))
            .ok()
            .map(|val| {
                val.parse().map_err(|e| {
                    ConfigError::ParseEnvInt(
                        name.to_owned(),
                        T::env_var_name(Self::MAX_OFFSET_FACTOR_ENV_VAR_SUFFIX),
                        e,
                    )
                })
            })
            .transpose()?
            .unwrap_or(default_config.max_offset_factor),
        })
    }

    pub fn with_interval_secs(mut self, interval: u64) -> Self {
        self.interval = interval;
        self
    }
}
impl Default for IntervalConfig {
    fn default() -> Self {
        Self {
            interval: 600,
            max_offset_factor: 1,
            missed_interval_behavior: MissedTickBehavior::default(),
        }
    }
}

#[derive(Clone)]
pub struct CronConfig {
    pub(crate) schedule: cron::Schedule,
}
impl std::fmt::Debug for CronConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // use the Display impl for representing the Cron more compactly
        f.write_fmt(format_args!(
            "CronConfig {{ schedule: {} }}",
            &self.schedule
        ))
    }
}
impl CronConfig {
    const CRON_ENV_VAR_SUFFIX: &'static str = "CRON";

    /// Attempts to parse a cron config from the environment.
    ///
    /// If there is no cron env var, returns None. Otherwise attempts to parse
    /// the cron schedule.
    pub(crate) fn try_from_env<T: Job>() -> Option<Result<Self, T::Error>> {
        let name = T::name();

        let cron_var = T::env_var_name(Self::CRON_ENV_VAR_SUFFIX);
        let schedule = std::env::var(&cron_var)
            .ok()
            .filter(|v| !v.is_empty())
            .map(|var| {
                var.parse()
                    .map_err(|e| ConfigError::CronEnvVar(name.to_owned(), cron_var.clone(), e))
            })?;

        Some(Self::try_from_env_inner::<T>(schedule))
    }

    fn try_from_env_inner<T: Job>(
        schedule: Result<cron::Schedule, ConfigError>,
    ) -> Result<Self, T::Error> {
        let schedule = schedule?;

        Ok(Self { schedule })
    }
}
