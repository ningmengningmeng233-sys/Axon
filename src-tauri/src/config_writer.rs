use crate::config::AppConfig;
use crate::log_vault::LogVault;
use crate::AppError;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// 默认尾缘防抖窗口：高频窗口移动/缩放停止 400ms 后合并为单次原子落盘。
pub(crate) const DEFAULT_DEBOUNCE: Duration = Duration::from_millis(400);

#[derive(Debug)]
struct DebounceState {
    /// 每次延迟写递增的脏代数；仅当 `dirty_gen > persisted_gen` 时存在未落盘改动。
    dirty_gen: u64,
    /// 已确认成功落盘到磁盘的最大代数。
    persisted_gen: u64,
    /// 尾缘防抖截止时间；每次新改动都会向后顺延。
    deadline: Option<Instant>,
    /// 退出信号（由 `Drop` 触发）。
    shutdown: bool,
}

struct WriterShared {
    config: Arc<RwLock<AppConfig>>,
    config_file: Option<PathBuf>,
    log_vault: Option<LogVault>,
    debounce: Duration,
    state: Mutex<DebounceState>,
    cv: Condvar,
    write_count: AtomicU64,
}

impl WriterShared {
    fn is_dirty(&self) -> bool {
        let st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        st.dirty_gen > st.persisted_gen
    }

    /// 遵循全局锁序 `CONFIG_PERSIST_LOCK -> config(RwLock)`：
    /// 先持有持久化互斥锁，再读取当前最新内存 `config` 快照（绝不写旧克隆），
    /// 释放读锁后再原子写盘，彻底杜绝陈旧延迟快照覆盖后发生的同步写。
    fn persist_now(&self) -> Result<bool, AppError> {
        let Some(ref path) = self.config_file else {
            let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
            st.persisted_gen = st.dirty_gen;
            st.deadline = None;
            return Ok(false);
        };

        let _persist = crate::state::CONFIG_PERSIST_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());

        // 线性化要点：必须先读 target_gen，再读内存 config 快照。
        // 这样若读取快照之后有新改动到来，其 dirty_gen > target_gen，
        // 本次落盘只会把 persisted_gen 推进到 target_gen，不会吞掉更新的改动。
        let target_gen = {
            let st = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if st.dirty_gen <= st.persisted_gen {
                return Ok(false);
            }
            st.dirty_gen
        };

        let snapshot = self
            .config
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone();

        snapshot.save(path)?;
        self.write_count.fetch_add(1, Ordering::Relaxed);

        let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
        st.persisted_gen = st.persisted_gen.max(target_gen);
        if st.persisted_gen >= st.dirty_gen {
            st.deadline = None;
        }
        Ok(true)
    }
}

/// 轻量后台配置防抖写盘器（兼容有无 Tokio runtime 环境）：
/// - `schedule_save()` 仅做纳秒级内存状态标记与条件变量唤醒，绝不阻塞 UI 线程；
/// - 独立后台线程按尾缘防抖（默认 400ms）合并高频改动后原子落盘；
/// - `flush()` 在优雅退出或单测中同步确保所有未落盘修改立即写入磁盘。
pub(crate) struct ConfigWriter {
    shared: Arc<WriterShared>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl ConfigWriter {
    pub(crate) fn new(
        config: Arc<RwLock<AppConfig>>,
        config_file: Option<PathBuf>,
        log_vault: Option<LogVault>,
    ) -> Self {
        Self::with_debounce(config, config_file, log_vault, DEFAULT_DEBOUNCE)
    }

    pub(crate) fn with_debounce(
        config: Arc<RwLock<AppConfig>>,
        config_file: Option<PathBuf>,
        log_vault: Option<LogVault>,
        debounce: Duration,
    ) -> Self {
        let shared = Arc::new(WriterShared {
            config,
            config_file,
            log_vault,
            debounce,
            state: Mutex::new(DebounceState {
                dirty_gen: 0,
                persisted_gen: 0,
                deadline: None,
                shutdown: false,
            }),
            cv: Condvar::new(),
            write_count: AtomicU64::new(0),
        });
        Self {
            shared,
            worker: Mutex::new(None),
        }
    }

    /// 标记配置已变脏并向后顺延尾缘防抖截止时间；按需惰性拉起后台写盘线程。
    pub(crate) fn schedule_save(&self) {
        {
            let mut st = self.shared.state.lock().unwrap_or_else(|p| p.into_inner());
            st.dirty_gen = st.dirty_gen.saturating_add(1);
            st.deadline = Some(Instant::now() + self.shared.debounce);
            self.shared.cv.notify_one();
        }
        if self.shared.config_file.is_some() {
            self.ensure_worker_started();
        }
    }

    /// 获取当前最新脏代数，供同步 `try_update_config_if` 在持 `CONFIG_PERSIST_LOCK` 后记录。
    pub(crate) fn current_dirty_gen(&self) -> u64 {
        self.shared
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .dirty_gen
    }

    /// 同步 `try_update_config_if` 成功落盘后调用，标记 `gen` 及之前的延迟改动已一并落盘，
    /// 避免防抖到期后再执行多余的重复写盘。
    pub(crate) fn mark_persisted_up_to(&self, gen: u64) {
        let mut st = self.shared.state.lock().unwrap_or_else(|p| p.into_inner());
        st.persisted_gen = st.persisted_gen.max(gen);
        if st.persisted_gen >= st.dirty_gen {
            st.deadline = None;
        }
    }

    /// 若存在未落盘脏标记，立即同步落盘最新内存配置并清除脏标记；无脏标记时直接快速返回。
    pub(crate) fn flush(&self) -> Result<(), AppError> {
        if !self.shared.is_dirty() {
            return Ok(());
        }
        self.shared.persist_now().map(|_| ())
    }

    #[cfg(test)]
    pub(crate) fn write_count(&self) -> u64 {
        self.shared.write_count.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(crate) fn is_dirty(&self) -> bool {
        self.shared.is_dirty()
    }

    fn ensure_worker_started(&self) {
        let mut guard = self.worker.lock().unwrap_or_else(|p| p.into_inner());
        if guard.is_some() {
            return;
        }
        let shared = Arc::clone(&self.shared);
        match std::thread::Builder::new()
            .name("lingoball-config-writer".into())
            .spawn(move || worker_loop(shared))
        {
            Ok(handle) => {
                *guard = Some(handle);
            }
            Err(err) => {
                drop(guard);
                if let Some(ref vault) = self.shared.log_vault {
                    vault.emit_log(
                        "WARN",
                        "config",
                        &format!("拉起延迟配置写盘线程失败，回退同步落盘: {}", err),
                    );
                }
                let _ = self.shared.persist_now();
            }
        }
    }
}

impl Drop for ConfigWriter {
    fn drop(&mut self) {
        {
            let mut st = self.shared.state.lock().unwrap_or_else(|p| p.into_inner());
            st.shutdown = true;
            self.shared.cv.notify_all();
        }
        let handle = self
            .worker
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        if let Some(handle) = handle {
            if handle.thread().id() != std::thread::current().id() {
                let _ = handle.join();
            }
        } else if self.shared.is_dirty() {
            let _ = self.shared.persist_now();
        }
    }
}

fn worker_loop(shared: Arc<WriterShared>) {
    loop {
        let should_persist = {
            let mut st = shared.state.lock().unwrap_or_else(|p| p.into_inner());
            loop {
                if st.shutdown {
                    break false;
                }
                if st.dirty_gen > st.persisted_gen {
                    if let Some(deadline) = st.deadline {
                        let now = Instant::now();
                        if now >= deadline {
                            st.deadline = None;
                            break true;
                        }
                        let wait_for = deadline.saturating_duration_since(now);
                        let (guard, _) = shared
                            .cv
                            .wait_timeout(st, wait_for)
                            .unwrap_or_else(|p| p.into_inner());
                        st = guard;
                        continue;
                    }
                }
                st = shared.cv.wait(st).unwrap_or_else(|p| p.into_inner());
            }
        };

        if !should_persist {
            let _ = shared.persist_now();
            break;
        }

        if let Err(err) = shared.persist_now() {
            if let Some(ref vault) = shared.log_vault {
                vault.emit_log("WARN", "config", &format!("延迟保存配置失败: {}", err));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppDataPaths;
    use crate::state::AppRuntimeState;

    fn wait_until_clean(writer: &ConfigWriter, max_wait: Duration) {
        let start = Instant::now();
        while writer.is_dirty() {
            assert!(
                start.elapsed() < max_wait,
                "ConfigWriter 未能在 {:?} 内完成防抖落盘",
                max_wait
            );
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    #[test]
    fn trailing_edge_debounce_coalesces_20_rapid_updates_to_final_frame() {
        let dir = tempfile::tempdir().unwrap();
        let config_file = dir.path().join("config.json");
        let cfg = Arc::new(RwLock::new(AppConfig::default()));
        let writer = ConfigWriter::new(Arc::clone(&cfg), Some(config_file.clone()), None);

        for i in 1..=20i32 {
            {
                let mut guard = cfg.write().unwrap();
                guard.panel_bounds = Some([i, i * 10, 800 + i, 600 + i]);
            }
            writer.schedule_save();
            std::thread::sleep(Duration::from_millis(10));
        }

        // 高频连续拖动过程中（停手未满 400ms）不应提前刷盘
        assert_eq!(
            writer.write_count(),
            0,
            "尾缘防抖期内不应提前触发磁盘写入"
        );
        assert!(writer.is_dirty());

        wait_until_clean(&writer, Duration::from_secs(3));

        assert_eq!(
            writer.write_count(),
            1,
            "20 次高频改动应严格合并为 1 次落盘"
        );
        let on_disk = AppConfig::load_or_default(&config_file).unwrap();
        assert_eq!(
            on_disk.panel_bounds,
            Some([20, 200, 820, 620]),
            "磁盘内容必须严格等于第 20 次最后一帧坐标"
        );
    }

    #[test]
    fn immediate_flush_persists_before_debounce_deadline_without_losing_data() {
        let app_dir = tempfile::tempdir().unwrap();
        std::fs::write(app_dir.path().join("portable.flag"), b"").unwrap();
        let paths = AppDataPaths::resolve_from_exe_dir(app_dir.path()).unwrap();
        let config_file = paths.config_file.clone();

        let st = AppRuntimeState::init_for_app(paths).unwrap();
        st.update_config_deferred(|cfg| {
            cfg.panel_bounds = Some([123, 456, 910, 720]);
        });
        assert!(st.config_writer.is_dirty());

        // 立即 flush（远早于 400ms 防抖到期）必须同步落盘
        st.flush_deferred_config().unwrap();
        assert!(!st.config_writer.is_dirty());
        assert_eq!(st.config_writer.write_count(), 1);

        let on_disk = AppConfig::load_or_default(&config_file).unwrap();
        assert_eq!(on_disk.panel_bounds, Some([123, 456, 910, 720]));

        // 干净状态下重复 flush 应为空操作，不产生多余写盘
        st.flush_deferred_config().unwrap();
        assert_eq!(st.config_writer.write_count(), 1);
    }

    #[test]
    fn interleaved_deferred_and_sync_writes_never_overwrite_newer_value() {
        let app_dir = tempfile::tempdir().unwrap();
        std::fs::write(app_dir.path().join("portable.flag"), b"").unwrap();
        let paths = AppDataPaths::resolve_from_exe_dir(app_dir.path()).unwrap();
        let config_file = paths.config_file.clone();

        let st = AppRuntimeState::init_for_app(paths).unwrap();

        // 1. 先发生一次延迟写入，随后在 400ms 防抖期内发生同步 update_config
        st.update_config_deferred(|cfg| {
            cfg.panel_bounds = Some([11, 22, 888, 666]);
        });
        std::thread::sleep(Duration::from_millis(30));

        st.update_config(|cfg| {
            cfg.skin = "obsidian-sync-v1".to_string();
            cfg.port = 4321;
        })
        .unwrap();

        // 2. 紧接着再发生一次延迟写入，等待防抖后台真正写盘
        st.update_config_deferred(|cfg| {
            cfg.panel_bounds = Some([33, 44, 999, 777]);
        });
        wait_until_clean(&st.config_writer, Duration::from_secs(3));

        // 磁盘必须同时保留同步写的新 skin/port 与延迟写的新 panel_bounds
        let on_disk = AppConfig::load_or_default(&config_file).unwrap();
        assert_eq!(on_disk.skin, "obsidian-sync-v1");
        assert_eq!(on_disk.port, 4321);
        assert_eq!(on_disk.panel_bounds, Some([33, 44, 999, 777]));

        // 3. 多线程并发交叉压测：线程 A 高频延迟改 panel_bounds，线程 B 同步改 port
        let st_arc = Arc::new(st);
        let st_a = Arc::clone(&st_arc);
        let st_b = Arc::clone(&st_arc);

        let t_deferred = std::thread::spawn(move || {
            for i in 1..=15i32 {
                st_a.update_config_deferred(|cfg| {
                    cfg.panel_bounds = Some([100 + i, 200 + i, 900 + i, 700 + i]);
                });
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        let t_sync = std::thread::spawn(move || {
            for p in 4401..=4410u16 {
                st_b.update_config(|cfg| {
                    cfg.port = p;
                })
                .unwrap();
                std::thread::sleep(Duration::from_millis(6));
            }
        });

        t_deferred.join().unwrap();
        t_sync.join().unwrap();

        wait_until_clean(&st_arc.config_writer, Duration::from_secs(3));
        st_arc.flush_deferred_config().unwrap();

        let final_disk = AppConfig::load_or_default(&config_file).unwrap();
        assert_eq!(
            final_disk.port, 4410,
            "延迟写绝不可用旧快照覆盖后发生的同步写"
        );
        assert_eq!(
            final_disk.panel_bounds,
            Some([115, 215, 915, 715]),
            "并发同步写期间的延迟窗口坐标最后一帧不可丢失"
        );
    }
}
