#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexStatus {
    Idle,
    Running,
    Completed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexProgress {
    pub status: IndexStatus,
    pub total: usize,
    pub processed: usize,
}

impl IndexProgress {
    pub fn idle() -> Self {
        Self {
            status: IndexStatus::Idle,
            total: 0,
            processed: 0,
        }
    }

    pub fn initial(total: usize) -> Self {
        Self {
            status: IndexStatus::Running,
            total,
            processed: 0,
        }
    }

    pub fn partial(&self, processed: usize) -> Self {
        Self {
            status: IndexStatus::Running,
            total: self.total,
            processed: processed.min(self.total),
        }
    }

    pub fn completed(&self) -> Self {
        Self {
            status: IndexStatus::Completed,
            total: self.total,
            processed: self.total,
        }
    }

    pub fn cancelled(&self) -> Self {
        Self {
            status: IndexStatus::Cancelled,
            total: self.total,
            processed: self.processed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexLifecycle {
    progress: IndexProgress,
    cancellation_requested: bool,
}

impl Default for IndexLifecycle {
    fn default() -> Self {
        Self {
            progress: IndexProgress::idle(),
            cancellation_requested: false,
        }
    }
}

impl IndexLifecycle {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn start(&mut self, total: usize) -> IndexProgress {
        self.cancellation_requested = false;
        self.progress = IndexProgress::initial(total);
        self.progress.clone()
    }

    pub fn partial(&mut self, processed: usize) -> Option<IndexProgress> {
        if self.progress.status != IndexStatus::Running
            || self.cancellation_requested
        {
            return None;
        }
        self.progress = self.progress.partial(processed);
        Some(self.progress.clone())
    }

    pub fn complete(&mut self) -> Option<IndexProgress> {
        if self.progress.status != IndexStatus::Running
            || self.cancellation_requested
        {
            return None;
        }
        self.progress = self.progress.completed();
        Some(self.progress.clone())
    }

    pub fn cancel(&mut self) -> Option<IndexProgress> {
        if self.progress.status != IndexStatus::Running {
            return None;
        }
        self.cancellation_requested = true;
        self.progress = self.progress.cancelled();
        Some(self.progress.clone())
    }

    pub fn shutdown(&mut self) -> IndexProgress {
        self.cancellation_requested = true;
        self.progress = if self.progress.status == IndexStatus::Running {
            self.progress.cancelled()
        } else {
            IndexProgress::idle()
        };
        self.progress.clone()
    }

    pub fn progress(&self) -> &IndexProgress {
        &self.progress
    }

    pub fn is_running(&self) -> bool {
        self.progress.status == IndexStatus::Running
            && !self.cancellation_requested
    }
}

#[cfg(test)]
mod tests {
    use super::{IndexLifecycle, IndexStatus};

    #[test]
    fn lifecycle_emits_initial_partial_complete_and_cancellation() {
        let mut lifecycle = IndexLifecycle::new();
        let initial = lifecycle.start(10);
        assert_eq!(initial.status, IndexStatus::Running);
        assert_eq!(initial.processed, 0);

        let partial = lifecycle.partial(4).unwrap();
        assert_eq!(partial.processed, 4);

        let complete = lifecycle.complete().unwrap();
        assert_eq!(complete.status, IndexStatus::Completed);
        assert_eq!(complete.processed, 10);
    }

    #[test]
    fn cancellation_and_shutdown_leave_no_running_task() {
        let mut lifecycle = IndexLifecycle::new();
        lifecycle.start(100);
        let cancelled = lifecycle.cancel().unwrap();
        assert_eq!(cancelled.status, IndexStatus::Cancelled);
        assert!(!lifecycle.is_running());

        lifecycle.start(100);
        lifecycle.shutdown();
        assert_eq!(lifecycle.progress().status, IndexStatus::Cancelled);
        assert!(!lifecycle.is_running());
    }
}
