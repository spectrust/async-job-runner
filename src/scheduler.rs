//! Scheduling utilities for jobs
//!
//! A scheduler allows one of several scheduling input types and then provides
//! a method to wait until the next scheduled slot.

use rand::Rng;
use tracing::debug;

use crate::config::SchedulingConfig;

#[derive(Debug)]
pub(crate) struct Scheduler {
    implementer: ScheduleImplementer,
}
impl Scheduler {
    fn new(implementer: ScheduleImplementer) -> Self {
        Self { implementer }
    }

    pub(crate) async fn wait(&mut self) {
        match &mut self.implementer {
            ScheduleImplementer::Interval(implementer) => implementer.wait().await,
            ScheduleImplementer::Cron(implementer) => implementer.wait().await,
        }
    }

    pub(crate) fn from_config(conf: &SchedulingConfig) -> Self {
        match conf {
            SchedulingConfig::Interval(conf) => {
                let mut interval =
                    tokio::time::interval(std::time::Duration::from_secs(conf.interval));

                interval.set_missed_tick_behavior(conf.missed_interval_behavior);

                Self::new(ScheduleImplementer::Interval(IntervalImplementer::new(
                    interval,
                    conf.max_offset_factor,
                )))
            }
            SchedulingConfig::Cron(conf) => Self::new(ScheduleImplementer::Cron(CronImplementer(
                conf.schedule.clone().into(),
            ))),
        }
    }
}

#[derive(Debug)]
enum ScheduleImplementer {
    Interval(IntervalImplementer),
    Cron(CronImplementer),
}

#[derive(Debug)]
// Box it to make the ScheduleImplementer enum variants closer in size. Box here
// rather than in the enum b/c it is more convenient for unpacking.
struct CronImplementer(Box<cron::Schedule>);
impl CronImplementer {
    pub async fn wait(&self) {
        debug!(
            schedule = tracing::field::display(&self.0),
            "lib_scheduling::scheduler::CronImplementer::wait()"
        );
        if let Some(execution_time) = self.0.upcoming(chrono::Utc).next() {
            let now = chrono::Utc::now();
            let until_execution = execution_time - now;
            debug!(
                now = %now,
                execution_time = %execution_time,
                // displays number of seconds as PT<seconds-as-float>S
                until_execution = %until_execution,
                "lib_scheduling::CronImplementer::wait"
            );

            // It's theoretically possible that with the minimal
            // difference between when we called `schedule.upcoming()`
            // and Utc::now(), we could wind up with a negative
            // Duration. Converting to stdlib Duration in that case
            // errors. We do nothing in that case, so that we'll go
            // ahead and return from this function and indicate the
            // time has come to do whatever thing is scheduled.
            if let Ok(duration) = until_execution.to_std() {
                tokio::time::sleep(duration).await;
            }
        }
    }
}

#[derive(Debug)]
struct IntervalImplementer {
    interval: tokio::time::Interval,
    offset_factor: u8,
    first_call: bool,
}
impl IntervalImplementer {
    fn new(interval: tokio::time::Interval, offset_factor: u8) -> Self {
        Self {
            interval,
            offset_factor,
            first_call: true,
        }
    }

    async fn wait(&mut self) {
        debug!(
            first_call = self.first_call,
            interval = ?&self.interval,
            offset_factor = ?&self.offset_factor,
            "lib_scheduling::scheduler::IntervalImplementer::wait()",
        );
        if self.first_call {
            // Generate a random offset somewhere between 0 and (offset factor * interval)
            let offset = Self::get_offset(self.interval.period().as_secs(), self.offset_factor);

            debug!(
                offset = offset,
                "lib_scheduling::scheduler::IntervalImplementer::wait()",
            );
            tokio::time::sleep(std::time::Duration::from_secs(offset)).await;
            // Ensure subsequent ticks will start from the end of the offset
            // period, instead of the time of construction of the Interval.
            self.interval.reset();
            // Ensure subsequent ticks will not trigger the offset again.
            self.first_call = false;
            // Since we reset, if we move on to tick(), we would now wait
            // offset PLUS original tick time before executing. We don't
            // want to do that, so we return from the wait here.
            return;
        }
        self.interval.tick().await;
    }

    fn get_offset(interval: u64, offset_factor: u8) -> u64 {
        (
            // the interval period
            interval as f64
                // times something between [0, 1)
                * rand::thread_rng().r#gen::<f64>()
                // times max offset factor
                * offset_factor as f64
        )
            .min(u64::MAX as f64) as u64
    }
}

#[cfg(test)]
mod test {
    use crate::IntervalConfig;

    use super::*;
    use proptest::{prop_assert, proptest};

    proptest! {
        #[test]
        fn test_offset(interval: u64, offset_factor: u8) {
            let offset = IntervalImplementer::get_offset(interval, offset_factor);
            // The offset should always be between [0, max(offset_factor * interval, u64::MAX)).
            // We know it _has_ to be >= 0 b/c it's a u64. So we just test the
            // upper bound.
            prop_assert!(offset <= (offset_factor as u64).saturating_mul(interval));
        }
    }

    // gotta be in tokio test b/c interval can't be constructed w/out a tokio
    // runtime runnin
    #[tokio::test]
    async fn new_interval_implementer_first_call() {
        let impler =
            IntervalImplementer::new(tokio::time::interval(std::time::Duration::from_secs(10)), 1);
        assert!(impler.first_call);
    }

    // gotta be in tokio test b/c interval can't be constructed w/out a tokio
    // runtime runnin
    #[tokio::test]
    async fn from_interval_config() {
        let conf = SchedulingConfig::interval(IntervalConfig {
            interval: 12,
            max_offset_factor: 2,
            missed_interval_behavior: tokio::time::MissedTickBehavior::Delay,
        });

        let scheduler = Scheduler::from_config(&conf);

        if let Scheduler {
            implementer: ScheduleImplementer::Interval(implementer),
        } = scheduler
        {
            assert_eq!(implementer.interval.period().as_secs(), 12);
            assert!(matches!(
                implementer.interval.missed_tick_behavior(),
                tokio::time::MissedTickBehavior::Delay
            ));
            assert_eq!(implementer.offset_factor, 2);
        } else {
            panic!("expected interval scheduler")
        }
    }

    #[test]
    fn from_cron_config() {
        let conf = SchedulingConfig::cron("* 5 * * * *").expect("valid cron");

        let scheduler = Scheduler::from_config(&conf);

        if let Scheduler {
            implementer: ScheduleImplementer::Cron(CronImplementer(sched)),
        } = scheduler
        {
            assert_eq!(*sched, "* 5 * * * *".parse().expect("valid cron"));
        } else {
            panic!("expected cron scheduler")
        }
    }

    // Just a place to throw crons to make sure they parse
    #[test]
    fn crons() {
        let cases = ["0 0 5 1-7 * Thu *"];
        for cron_str in cases {
            dbg!(cron_str);
            SchedulingConfig::cron(cron_str).expect("valid cron");
        }
    }
}
