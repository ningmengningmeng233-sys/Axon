use super::config_gen::{self, ProxyNodeSpec};
use super::dto::{EnvShieldError, EnvShieldSnapshotDto, SaveNodeChainReq};
use super::persist::{persist_sealed_secrets, persist_topology};
use super::slots::{allocate_dedicated_slot_port, ShieldTierGroup};
use super::EnvShieldManager;
use crate::AppError;

impl EnvShieldManager {
    /// Saves a static residential/relay node or updates the inter-node `front -> landing` chain,
    /// validating cycle/dangling-hop/loopback/credential topology before persisting.
    /// Never overwrites existing per-slot `bound_node_id` assignments unless `req.slot_id` is explicitly specified.
    pub fn save_node_or_chain(
        &self,
        req: SaveNodeChainReq,
        preferred_physical_iface: Option<&str>,
    ) -> Result<EnvShieldSnapshotDto, AppError> {
        let mut st = self
            .state
            .write()
            .map_err(|_| AppError::State("可信环境状态锁异常".into()))?;
        let mut secrets = self
            .node_secrets
            .write()
            .map_err(|_| AppError::State("可信环境凭据锁异常".into()))?;

        let action = req.action.as_deref().unwrap_or("bind_chain").trim();
        match action {
            "add_static_node" => {
                let name = req
                    .node_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| AppError::Config("请填写节点名称（如：美西静态住宅）".into()))?
                    .to_string();
                let server = req
                    .server
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| AppError::Config("请填写代理服务器地址".into()))?
                    .to_string();
                let port = req
                    .port
                    .filter(|&p| p > 0)
                    .ok_or_else(|| AppError::Config("请填写有效的代理端口号（1..65535）".into()))?;
                let protocol = req
                    .protocol
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("socks5")
                    .to_ascii_lowercase();
                let node_id = format!("node_{}", &uuid::Uuid::new_v4().simple().to_string()[..10]);
                // Stage secret into a candidate map so validation failures NEVER pollute in-memory secrets!
                let mut candidate_secrets = secrets.clone();
                let secret_ref = req
                    .secret
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|pw| {
                        let sref = format!("sec_{}", node_id);
                        candidate_secrets.insert(sref.clone(), pw.to_string());
                        sref
                    });
                let front_hop = req
                    .front_node_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let expected_country = req
                    .expected_country
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_ascii_uppercase());

                let candidate = ProxyNodeSpec {
                    id: node_id.clone(),
                    name,
                    protocol,
                    server,
                    port,
                    username: req
                        .username
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                    secret_ref,
                    dialer_proxy_id: front_hop.clone(),
                    expected_country,
                    is_residential: req.is_residential.unwrap_or(true),
                    tls: req.tls,
                    sni: req
                        .sni
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                    network: req
                        .network
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                    ws_path: req
                        .ws_path
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                    ws_host: req
                        .ws_host
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                    flow: req
                        .flow
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                    skip_cert_verify: req.skip_cert_verify,
                };
                let mut next_nodes = st.nodes.clone();
                next_nodes.push(candidate);
                // Validate topology via config_gen BEFORE mutating `st` or `secrets`
                let _ = config_gen::generate_mihomo_config_yaml(
                    19090,
                    "validate_only",
                    "Ethernet",
                    false,
                    &next_nodes,
                    &candidate_secrets,
                    &[],
                )?;
                st.nodes = next_nodes;
                *secrets = candidate_secrets;
                st.active_landing_node_id = Some(node_id.clone());
                if front_hop.is_some() {
                    st.active_front_node_id = front_hop;
                }
                if let Some(target_slot) = req
                    .slot_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if let Some(slot) = st.slots.iter_mut().find(|s| s.slot_id == target_slot) {
                        slot.bound_node_id = Some(node_id);
                    }
                }
                st.enabled = true;
            }
            "bind_chain" => {
                // Only update inter-node `dialer_proxy_id` and default chain selectors;
                // NEVER overwrite existing per-slot `bound_node_id` unless `req.slot_id` is explicitly provided!
                let front = req
                    .front_node_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let landing = req
                    .landing_node_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);

                if let Some(ref land_id) = landing {
                    let mut next_nodes = st.nodes.clone();
                    if let Some(land_node) = next_nodes.iter_mut().find(|n| &n.id == land_id) {
                        land_node.dialer_proxy_id = front.clone();
                    } else {
                        return Err(EnvShieldError::DanglingDialerHop(format!(
                            "未找到落地节点 {}",
                            land_id
                        ))
                        .into());
                    }
                    let _ = config_gen::generate_mihomo_config_yaml(
                        19090,
                        "validate_only",
                        "Ethernet",
                        false,
                        &next_nodes,
                        &secrets,
                        &[],
                    )?;
                    st.nodes = next_nodes;

                    if let Some(target_slot) = req
                        .slot_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        if let Some(slot) = st.slots.iter_mut().find(|s| s.slot_id == target_slot) {
                            slot.bound_node_id = Some(land_id.clone());
                        }
                    }
                }
                st.active_front_node_id = front;
                st.active_landing_node_id = landing;
                st.enabled = true;
            }
            "import_subscription" => {
                return Err(AppError::Config(
                    "请通过异步订阅导入入口加载远程订阅或代理节点列表".into(),
                ));
            }
            other => {
                return Err(AppError::Config(format!(
                    "不支持的环境防护操作类型：{}",
                    other
                )));
            }
        }

        // Ensure all slots have unique dedicated ports in 17901..=17960
        let mut assigned_ports: Vec<u16> = Vec::with_capacity(st.slots.len());
        for slot in st.slots.iter_mut() {
            if !(17901..=17960).contains(&slot.dedicated_port)
                || assigned_ports.contains(&slot.dedicated_port)
            {
                slot.dedicated_port =
                    allocate_dedicated_slot_port(&assigned_ports).map_err(AppError::Config)?;
            }
            assigned_ports.push(slot.dedicated_port);
        }

        persist_topology(&self.shield_dir, &st).map_err(AppError::Io)?;
        persist_sealed_secrets(&self.shield_dir, &secrets).map_err(AppError::Io)?;
        drop(secrets);
        drop(st);

        Ok(self.snapshot(preferred_physical_iface))
    }

    pub(super) fn import_parsed_nodes(
        &self,
        parsed: Vec<(ProxyNodeSpec, Option<String>)>,
        subscription_url_to_seal: Option<&str>,
        preferred_physical_iface: Option<&str>,
    ) -> Result<EnvShieldSnapshotDto, AppError> {
        if parsed.is_empty() {
            return Err(AppError::Config(
                "未从订阅内容中识别到支持的节点（支持 Clash YAML、Base64 或 socks5/http/trojan/ss/vmess/vless 链接）"
                    .into(),
            ));
        }
        let mut st = self
            .state
            .write()
            .map_err(|_| AppError::State("可信环境状态锁异常".into()))?;
        let mut secrets = self
            .node_secrets
            .write()
            .map_err(|_| AppError::State("可信环境凭据锁异常".into()))?;

        let mut next_nodes = st.nodes.clone();
        let mut next_secrets = secrets.clone();
        let mut first_imported_id: Option<String> = None;
        for (node, sec_opt) in parsed {
            if first_imported_id.is_none() {
                first_imported_id = Some(node.id.clone());
            }
            if let (Some(ref sref), Some(pw)) = (&node.secret_ref, sec_opt) {
                next_secrets.insert(sref.clone(), pw);
            }
            next_nodes.push(node);
        }
        if let Some(sub_u) = subscription_url_to_seal
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            next_secrets.insert("sub_url_latest".to_string(), sub_u.to_string());
        }

        // Validate full topology before persisting
        let _ = config_gen::generate_mihomo_config_yaml(
            19090,
            "validate_only",
            "Ethernet",
            false,
            &next_nodes,
            &next_secrets,
            &[],
        )?;

        st.nodes = next_nodes;
        *secrets = next_secrets;
        if st.active_front_node_id.is_none() && st.nodes.len() >= 2 {
            if let Some(fid) = first_imported_id {
                if st.active_landing_node_id.as_deref() != Some(fid.as_str()) {
                    st.active_front_node_id = Some(fid);
                }
            }
        }
        st.enabled = true;

        persist_topology(&self.shield_dir, &st).map_err(AppError::Io)?;
        persist_sealed_secrets(&self.shield_dir, &secrets).map_err(AppError::Io)?;
        drop(secrets);
        drop(st);
        Ok(self.snapshot(preferred_physical_iface))
    }

    pub(super) fn delete_node_state(&self, target_id: &str) -> Result<bool, AppError> {
        let mut has_any_bound = false;
        let mut st = self
            .state
            .write()
            .map_err(|_| AppError::State("可信环境状态锁异常".into()))?;
        let mut secrets = self
            .node_secrets
            .write()
            .map_err(|_| AppError::State("可信环境凭据锁异常".into()))?;
        let Some(pos) = st.nodes.iter().position(|n| n.id == target_id) else {
            return Err(AppError::Config("未找到要删除的节点".into()));
        };
        let removed = st.nodes.remove(pos);
        if let Some(sref) = removed.secret_ref {
            secrets.remove(&sref);
        }
        for n in st.nodes.iter_mut() {
            if n.dialer_proxy_id.as_deref() == Some(target_id) {
                n.dialer_proxy_id = None;
            }
        }
        if st.active_front_node_id.as_deref() == Some(target_id) {
            st.active_front_node_id = None;
        }
        if st.active_landing_node_id.as_deref() == Some(target_id) {
            st.active_landing_node_id = None;
        }
        // NEVER silently rebind affected slots to another country/node! Set to None.
        for slot in st.slots.iter_mut() {
            if slot.bound_node_id.as_deref() == Some(target_id) {
                slot.bound_node_id = None;
            }
            if slot.bound_node_id.is_some() {
                has_any_bound = true;
            }
        }
        if !has_any_bound {
            st.enabled = false;
        }
        persist_topology(&self.shield_dir, &st).map_err(AppError::Io)?;
        persist_sealed_secrets(&self.shield_dir, &secrets).map_err(AppError::Io)?;
        Ok(has_any_bound)
    }

    pub(super) fn unfreeze_slot_state(&self, sid: &str) -> Result<(), AppError> {
        let mut st = self
            .state
            .write()
            .map_err(|_| AppError::State("可信环境状态锁异常".into()))?;
        let Some(slot) = st.slots.iter_mut().find(|s| s.slot_id == sid) else {
            return Err(AppError::Config(format!("未找到账号槽位：{}", sid)));
        };
        slot.active_alert = None;
        slot.last_known_tier = ShieldTierGroup::Unknown;
        slot.expected_account_fingerprint = None;
        persist_topology(&self.shield_dir, &st).map_err(AppError::Io)?;
        Ok(())
    }

    pub(super) fn bind_slot_node_state(
        &self,
        sid: &str,
        node_id: Option<String>,
    ) -> Result<(), AppError> {
        let mut st = self
            .state
            .write()
            .map_err(|_| AppError::State("可信环境状态锁异常".into()))?;
        if let Some(ref nid) = node_id {
            if !st.nodes.iter().any(|n| &n.id == nid) {
                return Err(AppError::Config("所选节点不存在".into()));
            }
        }
        let Some(slot) = st.slots.iter_mut().find(|s| s.slot_id == sid) else {
            return Err(AppError::Config(format!("未找到账号槽位：{}", sid)));
        };
        slot.bound_node_id = node_id;
        persist_topology(&self.shield_dir, &st).map_err(AppError::Io)?;
        Ok(())
    }

    pub(super) fn prepare_start_channels_state(&self, req: &SaveNodeChainReq) -> Result<(), AppError> {
        let mut st = self
            .state
            .write()
            .map_err(|_| AppError::State("可信环境状态锁异常".into()))?;
        let any_bound = st.slots.iter().any(|s| s.bound_node_id.is_some());
        if !any_bound {
            if let Some(land_id) = req
                .landing_node_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if !st.nodes.iter().any(|n| n.id == land_id) {
                    return Err(AppError::Config("所选落地节点不存在".into()));
                }
                if let Some(target_sid) = req
                    .slot_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if let Some(slot) = st.slots.iter_mut().find(|s| s.slot_id == target_sid) {
                        slot.bound_node_id = Some(land_id.to_string());
                    }
                } else if let Some(first_slot) = st.slots.first_mut() {
                    // Only when ALL slots are empty, bind the first slot so one-account-one-IP is preserved
                    first_slot.bound_node_id = Some(land_id.to_string());
                }
            } else {
                return Err(AppError::Config(
                    "请先给至少一个账号槽位选择节点后再启动通道".into(),
                ));
            }
        }
        st.enabled = true;
        persist_topology(&self.shield_dir, &st).map_err(AppError::Io)?;
        Ok(())
    }
}
