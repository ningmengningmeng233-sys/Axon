use crate::webquota::relay::RelayRuntime;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WebQuotaMode {
    Legacy,
    Attached,
    Managed,
    #[default]
    Unavailable,
}

impl WebQuotaMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Legacy => "legacy",
            Self::Attached => "attached",
            Self::Managed => "managed",
            Self::Unavailable => "unavailable",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadyRole {
    Gateway,
    Relay,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadyV1 {
    pub schema: u32,
    pub instance_id: String,
    pub epoch: u64,
    pub role: ReadyRole,
    pub seq: u64,
    pub port: u16,
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadyAcceptOutcome {
    Accepted,
    DroppedStaleSchema,
    DroppedWrongInstance,
    DroppedStaleEpoch,
    DroppedOutOfOrderSeq,
    DroppedInvalidPort,
}

pub struct ReadyChannelState {
    expected_instance_id: String,
    expected_epoch: u64,
    last_seq: HashMap<ReadyRole, u64>,
    latest: HashMap<ReadyRole, ReadyV1>,
}

impl ReadyChannelState {
    pub fn new(instance_id: impl Into<String>, epoch: u64) -> Self {
        Self {
            expected_instance_id: instance_id.into(),
            expected_epoch: epoch,
            last_seq: HashMap::new(),
            latest: HashMap::new(),
        }
    }

    pub fn reset_epoch(&mut self, instance_id: impl Into<String>, epoch: u64) {
        self.expected_instance_id = instance_id.into();
        self.expected_epoch = epoch;
        self.last_seq.clear();
        self.latest.clear();
    }

    pub fn ingest(&mut self, msg: ReadyV1) -> ReadyAcceptOutcome {
        if msg.schema != 1 {
            return ReadyAcceptOutcome::DroppedStaleSchema;
        }
        if msg.instance_id != self.expected_instance_id {
            return ReadyAcceptOutcome::DroppedWrongInstance;
        }
        if msg.epoch != self.expected_epoch {
            return ReadyAcceptOutcome::DroppedStaleEpoch;
        }
        if msg.port == 0 {
            return ReadyAcceptOutcome::DroppedInvalidPort;
        }
        if let Some(&prev_seq) = self.last_seq.get(&msg.role) {
            if msg.seq <= prev_seq {
                return ReadyAcceptOutcome::DroppedOutOfOrderSeq;
            }
        }
        self.last_seq.insert(msg.role, msg.seq);
        self.latest.insert(msg.role, msg);
        ReadyAcceptOutcome::Accepted
    }

    pub fn latest_for(&self, role: ReadyRole) -> Option<&ReadyV1> {
        self.latest.get(&role)
    }
}

#[derive(Clone)]
pub struct ActiveRoute {
    pub instance_id: String,
    pub epoch: u64,
    pub mode: WebQuotaMode,
    pub relay: Arc<RelayRuntime>,
    pub gateway_port: Option<u16>,
    pub relay_port: u16,
    pub capabilities: Vec<String>,
    pub cancel: CancellationToken,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteRejectReason {
    Unavailable,
    Disconnected,
}

pub struct PinnedRoute {
    pub instance_id: String,
    pub epoch: u64,
    pub mode: WebQuotaMode,
    pub relay: Arc<RelayRuntime>,
    pub cancel: CancellationToken,
    inflight_map: Arc<Mutex<HashMap<u64, usize>>>,
}

impl Drop for PinnedRoute {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.inflight_map.lock() {
            if let Some(cnt) = guard.get_mut(&self.epoch) {
                if *cnt <= 1 {
                    guard.remove(&self.epoch);
                } else {
                    *cnt -= 1;
                }
            }
        }
    }
}

pub struct RouteTable {
    epoch: AtomicU64,
    mode: RwLock<WebQuotaMode>,
    disconnected: RwLock<bool>,
    active: RwLock<Option<ActiveRoute>>,
    inflight_by_epoch: Arc<Mutex<HashMap<u64, usize>>>,
}

impl Default for RouteTable {
    fn default() -> Self {
        Self::new()
    }
}

impl RouteTable {
    pub fn new() -> Self {
        Self {
            epoch: AtomicU64::new(0),
            mode: RwLock::new(WebQuotaMode::Unavailable),
            disconnected: RwLock::new(false),
            active: RwLock::new(None),
            inflight_by_epoch: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn current_epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    pub fn next_epoch(&self) -> u64 {
        self.epoch.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn mode(&self) -> WebQuotaMode {
        *self.mode.read().unwrap_or_else(|p| p.into_inner())
    }

    pub fn set_mode(&self, mode: WebQuotaMode) {
        *self.mode.write().unwrap_or_else(|p| p.into_inner()) = mode;
    }

    pub fn is_disconnected(&self) -> bool {
        *self.disconnected.read().unwrap_or_else(|p| p.into_inner())
    }

    pub fn active_route(&self) -> Option<ActiveRoute> {
        self.active.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn has_verified_capability(&self, cap: &str) -> bool {
        if self.is_disconnected() {
            return false;
        }
        self.active
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .is_some_and(|r| {
                r.mode != WebQuotaMode::Unavailable && r.capabilities.iter().any(|c| c == cap)
            })
    }

    pub fn has_verified_managed_route(&self) -> bool {
        if self.is_disconnected() {
            return false;
        }
        self.active
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .is_some_and(|r| {
                r.mode == WebQuotaMode::Managed
                    && r.capabilities.iter().any(|c| c == "web_channel")
                    && r.capabilities
                        .iter()
                        .any(|c| c == "auto_delete_conversation")
            })
    }

    /// Publishes a newly ready instance route at a new epoch.
    /// Existing in-flight requests pinned to previous epochs continue against their
    /// original `Arc<RelayRuntime>` until completion or cancellation.
    pub fn publish_route(
        &self,
        instance_id: String,
        mode: WebQuotaMode,
        relay: Arc<RelayRuntime>,
        gateway_port: Option<u16>,
        relay_port: u16,
        capabilities: Vec<String>,
    ) -> u64 {
        let new_epoch = self.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        let route = ActiveRoute {
            instance_id,
            epoch: new_epoch,
            mode,
            relay,
            gateway_port,
            relay_port,
            capabilities,
            cancel: CancellationToken::new(),
        };
        *self.disconnected.write().unwrap_or_else(|p| p.into_inner()) = false;
        *self.mode.write().unwrap_or_else(|p| p.into_inner()) = mode;
        *self.active.write().unwrap_or_else(|p| p.into_inner()) = Some(route);
        new_epoch
    }

    /// Clears the active route and bumps epoch without cancelling in-flight requests
    /// (used for graceful switch / stop).
    pub fn clear_route(&self, mode: WebQuotaMode) -> u64 {
        let new_epoch = self.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        *self.mode.write().unwrap_or_else(|p| p.into_inner()) = mode;
        *self.active.write().unwrap_or_else(|p| p.into_inner()) = None;
        new_epoch
    }

    /// Emergency KillSwitch: immediately bumps epoch, marks route disconnected/unavailable,
    /// clears active route so all new requests are rejected immediately, and cancels
    /// active route cancellation token.
    pub fn emergency_disconnect(&self) -> u64 {
        let new_epoch = self.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        *self.disconnected.write().unwrap_or_else(|p| p.into_inner()) = true;
        *self.mode.write().unwrap_or_else(|p| p.into_inner()) = WebQuotaMode::Unavailable;
        let prev = self.active.write().unwrap_or_else(|p| p.into_inner()).take();
        if let Some(route) = prev {
            route.cancel.cancel();
        }
        new_epoch
    }

    pub fn pin_request(&self) -> Result<PinnedRoute, RouteRejectReason> {
        if self.is_disconnected() {
            return Err(RouteRejectReason::Disconnected);
        }
        let guard = self.active.read().unwrap_or_else(|p| p.into_inner());
        let Some(ref route) = *guard else {
            return Err(RouteRejectReason::Unavailable);
        };
        if matches!(route.mode, WebQuotaMode::Unavailable) {
            return Err(RouteRejectReason::Unavailable);
        }
        let mut inflight = self
            .inflight_by_epoch
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        *inflight.entry(route.epoch).or_insert(0) += 1;
        Ok(PinnedRoute {
            instance_id: route.instance_id.clone(),
            epoch: route.epoch,
            mode: route.mode,
            relay: Arc::clone(&route.relay),
            cancel: route.cancel.clone(),
            inflight_map: Arc::clone(&self.inflight_by_epoch),
        })
    }

    pub fn inflight_for_epoch(&self, epoch: u64) -> usize {
        self.inflight_by_epoch
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&epoch)
            .copied()
            .unwrap_or(0)
    }

    pub fn total_inflight(&self) -> usize {
        self.inflight_by_epoch
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .values()
            .sum()
    }

    pub async fn wait_epoch_drained(&self, epoch: u64, timeout: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if self.inflight_for_epoch(epoch) == 0 {
                return true;
            }
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::webquota::usage::WebQuotaUsageStore;

    fn dummy_relay(upstream: &str) -> Arc<RelayRuntime> {
        Arc::new(
            RelayRuntime::new(
                upstream.to_string(),
                "gw".into(),
                "adm".into(),
                "loc".into(),
                Arc::new(WebQuotaUsageStore::load_or_init(None)),
                None,
            )
            .unwrap(),
        )
    }

    #[test]
    fn ready_v1_drops_stale_epoch_and_out_of_order_seq() {
        let mut state = ReadyChannelState::new("inst-1", 5);
        assert_eq!(
            state.ingest(ReadyV1 {
                schema: 2,
                instance_id: "inst-1".into(),
                epoch: 5,
                role: ReadyRole::Gateway,
                seq: 1,
                port: 18083,
                capabilities: vec![],
            }),
            ReadyAcceptOutcome::DroppedStaleSchema
        );
        assert_eq!(
            state.ingest(ReadyV1 {
                schema: 1,
                instance_id: "inst-other".into(),
                epoch: 5,
                role: ReadyRole::Gateway,
                seq: 1,
                port: 18083,
                capabilities: vec![],
            }),
            ReadyAcceptOutcome::DroppedWrongInstance
        );
        assert_eq!(
            state.ingest(ReadyV1 {
                schema: 1,
                instance_id: "inst-1".into(),
                epoch: 4,
                role: ReadyRole::Gateway,
                seq: 1,
                port: 18083,
                capabilities: vec![],
            }),
            ReadyAcceptOutcome::DroppedStaleEpoch
        );

        assert_eq!(
            state.ingest(ReadyV1 {
                schema: 1,
                instance_id: "inst-1".into(),
                epoch: 5,
                role: ReadyRole::Gateway,
                seq: 10,
                port: 18083,
                capabilities: vec!["web_channel".into()],
            }),
            ReadyAcceptOutcome::Accepted
        );
        assert_eq!(
            state.ingest(ReadyV1 {
                schema: 1,
                instance_id: "inst-1".into(),
                epoch: 5,
                role: ReadyRole::Gateway,
                seq: 9,
                port: 18084,
                capabilities: vec![],
            }),
            ReadyAcceptOutcome::DroppedOutOfOrderSeq
        );
        assert_eq!(state.latest_for(ReadyRole::Gateway).unwrap().port, 18083);
    }

    #[test]
    fn route_table_pins_inflight_requests_across_switch_and_rejects_on_emergency_disconnect() {
        let rt = RouteTable::new();
        assert!(matches!(rt.pin_request(), Err(RouteRejectReason::Unavailable)));

        let r1 = dummy_relay("http://127.0.0.1:18083");
        let ep1 = rt.publish_route(
            "inst-a".into(),
            WebQuotaMode::Managed,
            r1,
            Some(18083),
            18084,
            vec!["web_channel".into()],
        );
        let pinned_old = rt.pin_request().unwrap();
        assert_eq!(pinned_old.epoch, ep1);
        assert_eq!(pinned_old.relay.upstream(), "http://127.0.0.1:18083");
        assert_eq!(rt.inflight_for_epoch(ep1), 1);

        // Switch instance -> new epoch, new requests go to inst-b while pinned_old stays on ep1
        let r2 = dummy_relay("http://127.0.0.1:19083");
        let ep2 = rt.publish_route(
            "inst-b".into(),
            WebQuotaMode::Attached,
            r2,
            None,
            19084,
            vec![],
        );
        assert!(ep2 > ep1);
        let pinned_new = rt.pin_request().unwrap();
        assert_eq!(pinned_new.epoch, ep2);
        assert_eq!(pinned_new.instance_id, "inst-b");
        assert_eq!(pinned_old.epoch, ep1);
        assert_eq!(pinned_old.relay.upstream(), "http://127.0.0.1:18083");

        // Emergency disconnect -> increments epoch, immediately rejects new requests
        let ep_disc = rt.emergency_disconnect();
        assert!(ep_disc > ep2);
        assert_eq!(rt.mode(), WebQuotaMode::Unavailable);
        assert!(matches!(
            rt.pin_request(),
            Err(RouteRejectReason::Disconnected)
        ));
        assert!(pinned_new.cancel.is_cancelled());

        drop(pinned_old);
        drop(pinned_new);
        assert_eq!(rt.total_inflight(), 0);
    }
}
