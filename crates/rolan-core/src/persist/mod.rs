//! 持久化：路径 / 原子写 / 每日快照 / 仓库（PRD §5.8）。

pub mod atomic;
pub mod paths;
pub mod repository;
pub mod snapshot;

pub use atomic::{AtomicWrite, write_atomic, write_atomic_str};
pub use paths::DataPaths;
pub use repository::{
    Envelope, ExternalChange, ImportMode, ImportReport, LoadResult, LoadSource, Repository,
    import_from_str,
};
pub use snapshot::{KEEP_SNAPSHOTS, Snapshot};

use std::time::{Duration, Instant};

/// 变更防抖合并写入（PRD §5.8.2）。
///
/// 只做“是否该写了”的时间判定，不持有线程，方便在 UI 主循环里驱动。
#[derive(Debug, Clone)]
pub struct WriteDebouncer {
    delay: Duration,
    /// 最长等待：即便变更不断也要落盘
    max_delay: Duration,
    first_dirty_at: Option<Instant>,
    last_dirty_at: Option<Instant>,
}

impl Default for WriteDebouncer {
    fn default() -> Self {
        WriteDebouncer::new(Duration::from_millis(600), Duration::from_secs(5))
    }
}

impl WriteDebouncer {
    pub fn new(delay: Duration, max_delay: Duration) -> Self {
        WriteDebouncer {
            delay,
            max_delay,
            first_dirty_at: None,
            last_dirty_at: None,
        }
    }

    /// 是否有待写入的变更。
    pub fn is_dirty(&self) -> bool {
        self.first_dirty_at.is_some()
    }

    /// 记录一次变更。
    pub fn mark_dirty(&mut self) {
        self.mark_dirty_at(Instant::now());
    }

    /// 指定时间点记录变更（测试用）。
    pub fn mark_dirty_at(&mut self, now: Instant) {
        if self.first_dirty_at.is_none() {
            self.first_dirty_at = Some(now);
        }
        self.last_dirty_at = Some(now);
    }

    /// 现在是否应该落盘。
    pub fn should_flush(&self, now: Instant) -> bool {
        let (Some(first), Some(last)) = (self.first_dirty_at, self.last_dirty_at) else {
            return false;
        };
        now.duration_since(last) >= self.delay || now.duration_since(first) >= self.max_delay
    }

    /// 标记已落盘。
    pub fn clear(&mut self) {
        self.first_dirty_at = None;
        self.last_dirty_at = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_debouncer_never_flushes() {
        let d = WriteDebouncer::default();
        assert!(!d.is_dirty());
        assert!(!d.should_flush(Instant::now()));
    }

    #[test]
    fn flushes_after_quiet_period() {
        let mut d = WriteDebouncer::new(Duration::from_millis(600), Duration::from_secs(5));
        let t0 = Instant::now();
        d.mark_dirty_at(t0);
        assert!(d.is_dirty());
        assert!(!d.should_flush(t0 + Duration::from_millis(500)));
        assert!(d.should_flush(t0 + Duration::from_millis(600)));
        d.clear();
        assert!(!d.is_dirty());
    }

    #[test]
    fn continuous_changes_still_flush_at_max_delay() {
        let mut d = WriteDebouncer::new(Duration::from_millis(600), Duration::from_secs(5));
        let t0 = Instant::now();
        d.mark_dirty_at(t0);
        // 每 100ms 来一次变更，静默期永远不满足
        let mut t = t0;
        for _ in 0..49 {
            t += Duration::from_millis(100);
            d.mark_dirty_at(t);
        }
        assert!(t - t0 >= Duration::from_secs(4));
        assert!(d.should_flush(t0 + Duration::from_secs(5)), "最长等待必须兜底");
    }
}
