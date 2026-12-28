use crate::db::repository::Repository;
use crate::error::AppError;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone)]
pub struct RetentionCleaner {
    pub history_days: u32,
    repository: Option<Arc<Mutex<Repository>>>,
}

impl RetentionCleaner {
    pub fn new(history_days: u32) -> Self {
        Self {
            history_days: history_days.max(1),
            repository: None,
        }
    }

    pub fn with_repository(history_days: u32, repository: Arc<Mutex<Repository>>) -> Self {
        Self {
            history_days: history_days.max(1),
            repository: Some(repository),
        }
    }

    pub fn cleanup_repository(
        &self,
        repository: &Arc<Mutex<Repository>>,
    ) -> Result<usize, AppError> {
        let guard = repository
            .lock()
            .map_err(|error| AppError::Validation(error.to_string()))?;
        guard.cleanup_old_history(self.history_days.max(1))
    }

    pub fn cleanup_old_history(&self) -> Result<usize, AppError> {
        if let Some(repository) = &self.repository {
            return self.cleanup_repository(repository);
        }
        Ok(0)
    }
}
