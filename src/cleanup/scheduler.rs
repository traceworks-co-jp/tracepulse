use crate::cleanup::retention::RetentionCleaner;
use crate::config::AppConfig;
use crate::db::repository::Repository;
use crate::error::AppError;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const INITIAL_CLEANUP_DELAY: Duration = Duration::from_secs(60);
const CLEANUP_INTERVAL: Duration = Duration::from_secs(3600);

#[derive(Debug, Clone)]
pub struct CleanupScheduler {
    cleaner: RetentionCleaner,
}

impl CleanupScheduler {
    pub fn new(history_days: u32) -> Self {
        Self {
            cleaner: RetentionCleaner::new(history_days),
        }
    }

    pub fn with_repository(history_days: u32, repository: Arc<Mutex<Repository>>) -> Self {
        Self {
            cleaner: RetentionCleaner::with_repository(history_days, repository),
        }
    }

    pub fn run(&self) -> Result<(), AppError> {
        self.cleaner.cleanup_old_history()?;
        Ok(())
    }

    pub fn spawn_background(
        config: Arc<Mutex<AppConfig>>,
        repository: Arc<Mutex<Repository>>,
        shutdown: Arc<AtomicBool>,
    ) -> std::thread::JoinHandle<()> {
        std::thread::spawn(move || {
            let sleep_interruptible = |duration: Duration| -> bool {
                let total_secs = duration.as_secs().max(1);
                for _ in 0..total_secs {
                    if shutdown.load(Ordering::Acquire) {
                        return false;
                    }
                    std::thread::sleep(Duration::from_secs(1));
                }
                !shutdown.load(Ordering::Acquire)
            };

            if !sleep_interruptible(INITIAL_CLEANUP_DELAY) {
                return;
            }

            loop {
                let history_days = config
                    .lock()
                    .map(|cfg| cfg.retention.history_days.max(1))
                    .unwrap_or(30);
                let cleaner =
                    RetentionCleaner::with_repository(history_days, Arc::clone(&repository));
                if let Err(error) = cleaner.cleanup_old_history() {
                    tracing::warn!(%error, history_days, "Scheduled retention cleanup failed");
                }
                if !sleep_interruptible(CLEANUP_INTERVAL) {
                    break;
                }
            }
        })
    }
}
