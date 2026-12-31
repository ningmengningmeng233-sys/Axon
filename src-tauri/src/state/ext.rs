#[cfg(feature = "private-ext")]
mod imp {
    use crate::config::{AppConfig, AppDataPaths, SecretsBundle};
    use crate::mcp::{auth::AuthContext, server::HttpExtension, tools::AxonMcpService};
    use crate::monitor::MonitorEngine;
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;

    pub struct StateExt {
        pub(crate) webquota_remote: Arc<crate::webquota::relay::WebQuotaRemoteGate>,
        pub(crate) webquota: Arc<crate::webquota::WebQuotaManager>,
        pub(crate) env_shield: Arc<crate::env_shield::EnvShieldManager>,
    }

    impl StateExt {
        pub(crate) fn for_test(tmp_dir: &Path) -> Self {
            let webquota_remote = Arc::new(crate::webquota::relay::WebQuotaRemoteGate::default());
            let webquota = Arc::new(crate::webquota::WebQuotaManager::new(
                None,
                None,
                Arc::clone(&webquota_remote),
            ));
            let env_shield = Arc::new(crate::env_shield::EnvShieldManager::new(
                tmp_dir.join("env_shield"),
            ));
            Self {
                webquota_remote,
                webquota,
                env_shield,
            }
        }

        pub(crate) fn for_app(
            cfg: &AppConfig,
            bundle: &SecretsBundle,
            exe_dir: Option<&Path>,
            paths: &AppDataPaths,
        ) -> Self {
            let webquota_remote_key = bundle.webquota_remote_key.clone().unwrap_or_default();
            let webquota_remote = Arc::new(crate::webquota::relay::WebQuotaRemoteGate::new(
                cfg.webquota.remote_enabled,
                webquota_remote_key,
            ));
            let webquota = Arc::new(crate::webquota::WebQuotaManager::new(
                exe_dir.map(Path::to_path_buf),
                Some(paths.root.clone()),
                Arc::clone(&webquota_remote),
            ));
            let env_shield = Arc::new(crate::env_shield::EnvShieldManager::new(
                paths.env_shield_dir(),
            ));
            Self {
                webquota_remote,
                webquota,
                env_shield,
            }
        }

        pub(crate) fn attach_monitor(&self, monitor: &MonitorEngine) {
            monitor.set_webquota_usage(self.webquota.usage_store());
        }

        pub(crate) fn build_mcp_http_extension(
            &self,
            auth: Arc<AuthContext>,
            mcp_service: Arc<AxonMcpService>,
        ) -> Option<Arc<dyn HttpExtension>> {
            Some(Arc::new(
                crate::webquota::relay::WebQuotaRemoteExtension::new(
                    Arc::clone(&self.webquota_remote),
                    auth,
                    mcp_service,
                ),
            ))
        }

        pub(crate) async fn stop_watchdogs(&self) {
            self.env_shield.watchdog().stop().await;
        }

        pub(crate) async fn shutdown_services(&self) {
            let _ = tokio::time::timeout(Duration::from_secs(2), self.webquota.shutdown()).await;
        }

        pub fn env_shield(&self) -> &Arc<crate::env_shield::EnvShieldManager> {
            &self.env_shield
        }

        pub(crate) fn webquota_live_rate_tok_per_min(&self) -> u64 {
            self.webquota.live_rate_tok_per_min()
        }

        pub(crate) fn set_webquota_live_pulse_callback(
            &self,
            cb: Arc<dyn Fn(u64, u64) + Send + Sync>,
        ) {
            self.webquota.usage_store().set_live_pulse_callback(cb);
        }
    }
}

#[cfg(not(feature = "private-ext"))]
mod imp {
    use crate::config::{AppConfig, AppDataPaths, SecretsBundle};
    use crate::mcp::{auth::AuthContext, server::HttpExtension, tools::AxonMcpService};
    use crate::monitor::MonitorEngine;
    use std::path::Path;
    use std::sync::Arc;

    pub struct StateExt;

    impl StateExt {
        pub(crate) fn for_test(_tmp_dir: &Path) -> Self {
            Self
        }

        pub(crate) fn for_app(
            _cfg: &AppConfig,
            _bundle: &SecretsBundle,
            _exe_dir: Option<&Path>,
            _paths: &AppDataPaths,
        ) -> Self {
            Self
        }

        pub(crate) fn attach_monitor(&self, _monitor: &MonitorEngine) {}

        pub(crate) fn build_mcp_http_extension(
            &self,
            _auth: Arc<AuthContext>,
            _mcp_service: Arc<AxonMcpService>,
        ) -> Option<Arc<dyn HttpExtension>> {
            None
        }

        pub(crate) async fn stop_watchdogs(&self) {}

        pub(crate) async fn shutdown_services(&self) {}

        pub(crate) fn webquota_live_rate_tok_per_min(&self) -> u64 {
            0
        }

        pub(crate) fn set_webquota_live_pulse_callback(
            &self,
            _cb: Arc<dyn Fn(u64, u64) + Send + Sync>,
        ) {
        }
    }
}

pub use imp::StateExt;
