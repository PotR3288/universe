// Copyright 2024. The Tari Project
//
// Redistribution and use in source and binary forms, with or without modification, are permitted provided that the
// following conditions are met:
//
// 1. Redistributions of source code must retain the above copyright notice, this list of conditions and the following
// disclaimer.
//
// 2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the
// following disclaimer in the documentation and/or other materials provided with the distribution.
//
// 3. Neither the name of the copyright holder nor the names of its contributors may be used to endorse or promote
// products derived from this software without specific prior written permission.
//
// THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES,
// INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
// DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
// SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
// SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY,
// WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE
// USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

//! The edgecase GPU miner adapter.
//!
//! `--list-devices` supplies the inventory (schema `edgecase.devices/1`); `--probe-c29` supplies the
//! launch verdict (schema `edgecase.c29probe/1`), one graph per device, run here in
//! `detect_devices`, which the setup phase calls once per boot. A probe that cannot answer leaves
//! capability unknown, which [`GpuCommonInformation::can_mine`] reads as allowed.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use axum::async_trait;
use log::{info, warn};
use serde::Deserialize;
use tari_shutdown::Shutdown;
use tokio::sync::watch::Sender;

#[cfg(target_os = "windows")]
use crate::utils::windows_setup_utils::add_firewall_rule;

use crate::{
    APPLICATION_FOLDER_ID, LOG_TARGET_APP_LOGIC, LOG_TARGET_STATUSES,
    binaries::{Binaries, BinaryResolver},
    configs::{
        config_mining::{ConfigMining, ConfigMiningContent},
        trait_config::ConfigImpl,
    },
    events_emitter::EventsEmitter,
    mining::{
        GpuConnectionType,
        cpu::consts::DEFAULT_DONATION_PERCENT,
        gpu::{
            consts::{GpuMinerStatus, GpuMinerType},
            interface::{GpuMinerInterfaceTrait, GpuMinerStatusInterface},
            manager::GpuManager,
            miners::GpuCommonInformation,
        },
    },
    port_allocator::PortAllocator,
    process_adapter::{
        HandleUnhealthyResult, HealthStatus, ProcessAdapter, ProcessInstance, ProcessStartupSpec,
        StatusMonitor,
    },
    process_utils::launch_child_process,
};

/// Schema tags this adapter understands. A payload carrying any other tag is treated as
/// unreadable rather than parsed on the assumption that it still fits.
const DEVICES_SCHEMA: &str = "edgecase.devices/1";
const C29_PROBE_SCHEMA: &str = "edgecase.c29probe/1";

/// The probe payload inside edgecase's stdout.
///
/// The envelope is pretty-printed, and edgecase may print a warning line before it (a missing
/// `config.toml` is the normal case inside Universe, which launches it from its own directory).
/// Anchor on the first `{` that opens a line so the nested per-device object cannot be mistaken
/// for the envelope; fall back to the first `{` anywhere for compact output.
fn probe_payload_text(stdout: &str) -> Option<&str> {
    let line_start = stdout
        .match_indices('{')
        .map(|(index, _)| index)
        .find(|&index| index == 0 || stdout.as_bytes()[index - 1] == b'\n');
    line_start
        .or_else(|| stdout.find('{'))
        .map(|start| &stdout[start..])
}

/// Directory inside the published archive that holds the solver binaries.
const SOLVER_SUBDIR: &str = "bin";

/// The solver shipped as a multi-arch fatbin. It runs on every card the release supports, so it is
/// the safe choice whenever a per-arch binary is not known to be the right one.
const SOLVER_BASE_NAME: &str = "c29_solver";

/// How long to wait for `--list-devices`, which only shells out to the driver.
const DEVICE_LIST_TIMEOUT: Duration = Duration::from_secs(30);

/// How long to wait for `--probe-c29`. edgecase applies its own 180 s deadline per device, so this
/// only fires when the whole run is wedged.
const CAPABILITY_PROBE_TIMEOUT: Duration = Duration::from_secs(240);

/// How long a just-started miner may report no graphs/s before it is treated as stalled.
///
/// edgecase publishes an honest window rate: `hashrate.total` is `null` until the first
/// `mining.hashrate_windows` entry (30 s by default) has elapsed, and the solver has to
/// connect and initialise before that. The watcher restarts a miner on `Unhealthy`, which
/// would throw away the warm-up and start the same wait again, so zeros inside this window
/// are `Initializing`.
const STARTUP_GRACE_PERIOD: Duration = Duration::from_secs(120);

#[derive(Default)]
pub struct EdgecaseGpuMiner {
    pub tari_address: Option<String>,
    pub intensity_percentage: Option<u32>,
    pub worker_name: Option<String>,
    pub connection_type: Option<GpuConnectionType>,
    pub gpu_status_sender: Sender<GpuMinerStatus>,
    pub gpu_devices: Vec<GpuCommonInformation>,
    pub excluded_devices: Vec<u32>,
    /// What the user's donation dial asks for. edgecase takes `--donation-percent`, and unlike the
    /// bundled xmrig a value of 0 really does opt out, so the dial's lowest step is honoured.
    pub donation_percent: u8,
}

impl EdgecaseGpuMiner {
    pub fn new(gpu_status_sender: Sender<GpuMinerStatus>) -> Self {
        Self {
            tari_address: None,
            intensity_percentage: None,
            worker_name: None,
            connection_type: None,
            gpu_status_sender,
            gpu_devices: vec![],
            excluded_devices: vec![],
            donation_percent: DEFAULT_DONATION_PERCENT,
        }
    }

    /// The devices this miner would start on: everything detected, minus the user's exclusions and
    /// minus anything the probe refused.
    ///
    /// The refusal is the point of probing: a device the solver could not allocate on would fail
    /// at solver init inside `--device`, taking the whole miner down with it, so it is left out of
    /// the list instead. When nothing is left the solver's own line is what comes back, because
    /// "no GPU" plus "the solver said why" is the only actionable answer.
    fn devices_to_mine(&self) -> Result<Vec<u32>, anyhow::Error> {
        if self.gpu_devices.is_empty() {
            return Ok(vec![]);
        }
        let devices: Vec<u32> = self
            .gpu_devices
            .iter()
            .filter(|device| device.can_mine())
            .map(|device| device.device_id)
            .filter(|device_id| !self.excluded_devices.contains(device_id))
            .collect();
        if !devices.is_empty() {
            return Ok(devices);
        }

        let refusals: Vec<String> = self
            .gpu_devices
            .iter()
            .filter(|device| device.is_known_unmineable())
            .map(|device| {
                format!(
                    "device {}: {}",
                    device.device_id,
                    device.unsupported_reason.as_deref().unwrap_or("refused")
                )
            })
            .collect();
        if refusals.is_empty() {
            return Err(crate::mining::MiningError::AllDevicesExcluded.into());
        }
        Err(anyhow::anyhow!(
            "No GPU this miner can mine on: {}",
            refusals.join("; ")
        ))
    }
}

impl GpuMinerInterfaceTrait for EdgecaseGpuMiner {
    async fn load_tari_address(&mut self, tari_address: &str) -> Result<(), anyhow::Error> {
        self.tari_address = Some(tari_address.to_string());
        Ok(())
    }

    async fn load_worker_name(&mut self, worker_name: Option<&str>) -> Result<(), anyhow::Error> {
        self.worker_name = worker_name.map(|name| name.to_string());
        Ok(())
    }

    /// edgecase has no intensity dial. The equivalent tuning knob is `--ntrims`, whose value is a
    /// property of the solver's auto-selection on the card, not a percentage of a resource the
    /// supervisor can measure. The value is accepted and kept, but nothing is derived from it.
    async fn load_intensity_percentage(
        &mut self,
        intensity_percentage: u32,
    ) -> Result<(), anyhow::Error> {
        self.intensity_percentage = Some(intensity_percentage);
        Ok(())
    }

    async fn load_connection_type(
        &mut self,
        connection_type: GpuConnectionType,
    ) -> Result<(), anyhow::Error> {
        self.connection_type = Some(connection_type);
        Ok(())
    }

    async fn load_donation_percent(&mut self, donation_percent: u8) -> Result<(), anyhow::Error> {
        self.donation_percent = donation_percent;
        Ok(())
    }

    async fn load_excluded_devices(
        &mut self,
        excluded_devices: Vec<u32>,
    ) -> Result<(), anyhow::Error> {
        self.excluded_devices = excluded_devices;
        Ok(())
    }

    async fn detect_devices(&mut self) -> Result<(), anyhow::Error> {
        let config_path =
            dirs::config_dir().ok_or_else(|| anyhow::anyhow!("Failed to get config directory"))?;
        let config_dir = config_path.join(APPLICATION_FOLDER_ID);

        let binary = BinaryResolver::current()
            .get_binary_path(Binaries::Edgecase)
            .await?;
        crate::download_utils::set_permissions(&binary).await?;

        let inventory = self.run_list_devices(&binary, &config_dir).await?;
        if inventory.is_empty() {
            return Err(anyhow::anyhow!("No supported GPU devices found"));
        }

        let gpu_devices: Vec<GpuCommonInformation> =
            inventory.iter().map(GpuCommonInformation::from).collect();

        for device in &gpu_devices {
            info!(
                target: LOG_TARGET_APP_LOGIC,
                "Edgecase detected device {}: {} (vendor: {}, memory: {:?} MB)",
                device.device_id, device.name, device.vendor, device.memory_mb
            );
        }

        self.gpu_devices = gpu_devices;
        // Every device excluded means there is nothing to probe; the error belongs to the start
        // path, where the user can see it.
        let devices_to_probe = self.devices_to_mine().unwrap_or_default();
        if !devices_to_probe.is_empty() {
            self.probe_devices(&binary, &config_dir, &devices_to_probe)
                .await;
        }

        let device_indexes: Vec<u32> = self
            .gpu_devices
            .iter()
            .map(|device| device.device_id)
            .collect();
        let detected_devices = self.gpu_devices.clone();
        EventsEmitter::emit_detected_devices(detected_devices).await;
        ConfigMining::update_field(
            ConfigMiningContent::populate_gpu_devices_settings,
            (GpuMinerType::Edgecase, device_indexes),
        )
        .await?;

        EventsEmitter::emit_update_gpu_devices_settings(
            ConfigMining::content()
                .await
                .gpu_devices_settings_by_miner()
                .clone(),
        )
        .await;

        Ok(())
    }

    fn get_gpu_devices(&self) -> &[GpuCommonInformation] {
        &self.gpu_devices
    }
}

impl EdgecaseGpuMiner {
    /// Runs `edgecase --list-devices` and returns what the driver reported.
    ///
    /// The command needs no config file and never touches the wallet, the pool or the solver, so it
    /// is safe to run on a fresh box before anything is set up. A non-zero exit is not by itself a
    /// failure: edgecase exits 1 when the *probe* could not run (no `nvidia-smi`, no driver) and
    /// still prints a payload explaining why, which is the interesting part.
    async fn run_list_devices(
        &self,
        binary: &Path,
        config_dir: &Path,
    ) -> Result<Vec<InventoryDevice>, anyhow::Error> {
        let args = vec!["--list-devices".to_string()];
        let child = launch_child_process(binary, config_dir, None, &args, true)?;
        let output = tokio::time::timeout(DEVICE_LIST_TIMEOUT, child.wait_with_output())
            .await
            .map_err(|_| anyhow::anyhow!("edgecase did not answer --list-devices in time"))??;

        let stdout = String::from_utf8_lossy(&output.stdout);
        let payload: DevicesPayload = serde_json::from_str(stdout.trim()).map_err(|error| {
            anyhow::anyhow!("edgecase --list-devices did not print a device inventory: {error}")
        })?;

        if payload.schema != DEVICES_SCHEMA {
            return Err(anyhow::anyhow!(
                "edgecase --list-devices reported schema '{}', this build reads '{DEVICES_SCHEMA}'",
                payload.schema
            ));
        }

        for device in &payload.devices {
            if device.c29_supported == Some(false) {
                info!(
                    target: LOG_TARGET_APP_LOGIC,
                    "Edgecase reports device {} ({}) below its hardware floor: {}",
                    device.device_id,
                    device.name,
                    device
                        .unsupported_reason
                        .as_deref()
                        .unwrap_or("no reason given")
                );
            }
        }

        if payload.devices.is_empty()
            && let Some(error) = payload.error
        {
            warn!(target: LOG_TARGET_APP_LOGIC, "Edgecase found no GPU devices: {error}");
        }

        Ok(payload.devices)
    }

    /// Asks the solver itself whether each device can mine, by running one graph on it.
    ///
    /// Failure here is deliberately not fatal: capability is left as the inventory reported it, so a
    /// miner without the flag (or a payload this build cannot read) still mines rather than
    /// disappearing from the miner list.
    async fn probe_devices(&mut self, binary: &Path, config_dir: &Path, devices: &[u32]) {
        let solver = solver_path(binary);
        let args = vec![
            "--probe-c29".to_string(),
            "--device".to_string(),
            devices
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(","),
            "--solver".to_string(),
            solver.to_string_lossy().to_string(),
        ];

        let probe = self.run_probe(binary, config_dir, &args).await;
        let payload = match probe {
            Ok(payload) => payload,
            Err(error) => {
                warn!(
                    target: LOG_TARGET_APP_LOGIC,
                    "Could not establish whether these devices can mine C29, keeping the inventory's \
                     advisory verdict: {error}"
                );
                return;
            }
        };

        if let Some(error) = &payload.error {
            warn!(target: LOG_TARGET_APP_LOGIC, "Edgecase C29 probe reported: {error}");
        }

        for device in &mut self.gpu_devices {
            let Some(verdict) = payload
                .devices
                .iter()
                .find(|verdict| verdict.device_id == device.device_id)
            else {
                // Not probed (excluded, or the solver stopped before reaching it).
                continue;
            };
            apply_probe_verdict(device, verdict);

            if verdict.ok {
                info!(
                    target: LOG_TARGET_APP_LOGIC,
                    "Edgecase solver mined device {} ({}): layout {}, {} MB held, {:?} graphs/s",
                    device.device_id,
                    device.name,
                    verdict.layout_label(),
                    verdict
                        .memory_required_mb
                        .map(|mb| mb.to_string())
                        .unwrap_or_else(|| "unknown".into()),
                    verdict.graphs_per_sec
                );
                if verdict.layout_is_chunked() {
                    info!(
                        target: LOG_TARGET_APP_LOGIC,
                        "Device {} is below the full-size layout and runs the chunked one; it mines \
                         at a reduced rate rather than refusing",
                        device.device_id
                    );
                }
            } else {
                warn!(
                    target: LOG_TARGET_APP_LOGIC,
                    "Edgecase solver refuses device {} ({}): {}",
                    device.device_id,
                    device.name,
                    device.unsupported_reason.as_deref().unwrap_or("no reason given")
                );
            }
        }
    }

    async fn run_probe(
        &self,
        binary: &Path,
        config_dir: &Path,
        args: &[String],
    ) -> Result<C29ProbePayload, anyhow::Error> {
        let child = launch_child_process(binary, config_dir, None, args, true)?;
        let output = tokio::time::timeout(CAPABILITY_PROBE_TIMEOUT, child.wait_with_output())
            .await
            .map_err(|_| anyhow::anyhow!("edgecase did not answer --probe-c29 in time"))??;

        let stdout = String::from_utf8_lossy(&output.stdout);
        // The envelope is a pretty-printed object that may be preceded by a warning line, so
        // anchor on the first line that opens one. Taking the last `{` instead lands on the
        // nested per-device object, which has no `schema` field.
        let payload_text = probe_payload_text(&stdout)
            .ok_or_else(|| anyhow::anyhow!("edgecase --probe-c29 printed no JSON payload"))?;
        let payload: C29ProbePayload = serde_json::from_str(payload_text).map_err(|error| {
            anyhow::anyhow!("edgecase --probe-c29 did not print a probe verdict: {error}")
        })?;

        if payload.schema != C29_PROBE_SCHEMA {
            return Err(anyhow::anyhow!(
                "edgecase --probe-c29 reported schema '{}', this build reads '{C29_PROBE_SCHEMA}'",
                payload.schema
            ));
        }

        Ok(payload)
    }
}

/// Where the solver binaries sit inside the extracted release: `bin/` beside the `edgecase`
/// executable.
fn solver_dir(edgecase_binary: &Path) -> PathBuf {
    edgecase_binary
        .parent()
        .map(|dir| dir.join(SOLVER_SUBDIR))
        .unwrap_or_else(|| PathBuf::from(SOLVER_SUBDIR))
}

/// The solver to run. The multi-arch fatbin is chosen on purpose: picking a per-arch build needs the
/// device's compute capability, which the device inventory does not carry into this adapter, and
/// the fatbin runs correctly on every supported card.
pub fn solver_path(edgecase_binary: &Path) -> PathBuf {
    solver_dir(edgecase_binary).join(format!(
        "{SOLVER_BASE_NAME}{}",
        std::env::consts::EXE_SUFFIX
    ))
}

#[derive(Debug, Deserialize)]
struct DevicesPayload {
    schema: String,
    #[serde(default)]
    devices: Vec<InventoryDevice>,
    #[serde(default)]
    error: Option<String>,
}

/// One device as `--list-devices` reports it.
#[derive(Debug, Clone, Deserialize)]
struct InventoryDevice {
    device_id: u32,
    name: String,
    #[serde(default)]
    vendor: Option<String>,
    #[serde(default)]
    memory_mb: Option<u64>,
    #[serde(default)]
    c29_supported: Option<bool>,
    #[serde(default)]
    unsupported_reason: Option<String>,
}

impl From<&InventoryDevice> for GpuCommonInformation {
    /// The inventory's verdict is advisory (a capability-and-VRAM floor), so it seeds
    /// `is_mineable` and is replaced by the probe's verdict when the probe can run.
    fn from(device: &InventoryDevice) -> Self {
        Self {
            name: device.name.clone(),
            device_id: device.device_id,
            vendor: device
                .vendor
                .clone()
                .unwrap_or_else(|| "unknown".to_string()),
            memory_mb: device.memory_mb,
            is_mineable: device.c29_supported,
            unsupported_reason: device.unsupported_reason.clone(),
        }
    }
}

/// Applies one probe verdict to a device.
///
/// The layout is a rate, not a gate. A chunked verdict is still `ok: true` because the
/// solver degraded instead of refusing, and the card mines at a reduced rate: it stays
/// `is_mineable` with no `unsupported_reason`. Only a refusal (`ok: false`) makes a
/// device unmineable, and then the solver's own line is the reason.
fn apply_probe_verdict(device: &mut GpuCommonInformation, verdict: &ProbeDevice) {
    device.is_mineable = Some(verdict.ok);
    device.unsupported_reason = if verdict.ok {
        None
    } else {
        Some(
            verdict
                .error
                .clone()
                .unwrap_or_else(|| "the solver could not mine C29 on this device".into()),
        )
    };
}

#[derive(Debug, Deserialize)]
struct C29ProbePayload {
    schema: String,
    #[serde(default)]
    devices: Vec<ProbeDevice>,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct ProbeDevice {
    device_id: u32,
    ok: bool,
    #[serde(default)]
    layout: Option<String>,
    #[serde(default)]
    memory_required_mb: Option<u64>,
    #[serde(default)]
    graphs_per_sec: Option<f64>,
    #[serde(default)]
    error: Option<String>,
}

impl ProbeDevice {
    fn layout_label(&self) -> &str {
        self.layout.as_deref().unwrap_or("unknown")
    }

    /// The degraded multi-pass layout, chosen by the solver when free VRAM is below the full-size
    /// need. Worth saying out loud, since the card mines at a reduced rate.
    fn layout_is_chunked(&self) -> bool {
        self.layout.as_deref() == Some("chunked")
    }
}

impl ProcessAdapter for EdgecaseGpuMiner {
    type ProcessInstance = ProcessInstance;
    type StatusMonitor = GpuMinerStatusInterface;

    fn spawn_inner(
        &self,
        base_folder: std::path::PathBuf,
        _config_folder: std::path::PathBuf,
        _log_folder: std::path::PathBuf,
        binary_version_path: std::path::PathBuf,
        _is_first_start: bool,
    ) -> Result<(Self::ProcessInstance, Self::StatusMonitor), anyhow::Error> {
        let inner_shutdown = Shutdown::new();
        let api_port = PortAllocator::new().assign_port_with_fallback();
        let api_token = uuid::Uuid::new_v4().to_string();

        let mut args: Vec<String> = vec![
            "--api".to_string(),
            "--api-port".to_string(),
            api_port.to_string(),
            "--api-token".to_string(),
            api_token.clone(),
        ];

        match &self.connection_type {
            Some(GpuConnectionType::Pool { pool_url }) => {
                args.push("--pool-url".to_string());
                args.push(pool_url.clone());
            }
            Some(GpuConnectionType::Node { .. }) => {
                return Err(anyhow::anyhow!(
                    "Edgecase does not support node mining in this build"
                ));
            }
            None => {
                return Err(anyhow::anyhow!(
                    "Connection type must be set before starting the EdgecaseGpuMiner"
                ));
            }
        }

        let tari_address = self.tari_address.as_ref().ok_or_else(|| {
            anyhow::anyhow!("Tari address must be set before starting the EdgecaseGpuMiner")
        })?;
        args.push("--wallet-address".to_string());
        args.push(tari_address.clone());
        if let Some(worker_name) = &self.worker_name {
            // The manager carries the pool's own login separator with the name (".Tari-universe"
            // on LuckyPool, "/Tari-universe" on Kryptex) because lolMiner takes
            // `<wallet><worker>` as one string. edgecase wants the bare name and refuses a
            // `--worker-id` containing '.', exiting 1 before it ever opens the pool.
            let worker_id = worker_name.trim_start_matches(['.', '/']);
            if !worker_id.is_empty() {
                args.push("--worker-id".to_string());
                args.push(worker_id.to_string());
            }
        }

        let devices_to_use = self.devices_to_mine()?;
        if !devices_to_use.is_empty() {
            args.push("--device".to_string());
            args.push(
                devices_to_use
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(","),
            );
            info!(
                target: LOG_TARGET_APP_LOGIC,
                "Edgecase using devices: {} (excluded: {:?})",
                devices_to_use
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(","),
                self.excluded_devices
            );
        }

        args.push(format!("--donation-percent={}", self.donation_percent));

        // The solver path is resolved against the installed release, not the working directory: the
        // process runs with its config folder as cwd, where `bin/` does not exist.
        let solver = solver_path(&binary_version_path);
        args.push("--solver".to_string());
        args.push(solver.to_string_lossy().to_string());
        info!(
            target: LOG_TARGET_APP_LOGIC,
            "Edgecase donation: {}%",
            self.donation_percent
        );
        info!(
            target: LOG_TARGET_APP_LOGIC,
            "Edgecase solver: {}",
            solver.display()
        );

        #[cfg(target_os = "windows")]
        add_firewall_rule("edgecase.exe".to_string(), binary_version_path.clone());

        Ok((
            ProcessInstance {
                shutdown: inner_shutdown.clone(),
                startup_spec: ProcessStartupSpec {
                    file_path: binary_version_path,
                    envs: None,
                    args,
                    data_dir: base_folder,
                    pid_file_name: self.pid_file_name().to_string(),
                    name: self.name().to_string(),
                    output_sink: None,
                },
                handle: None,
            },
            GpuMinerStatusInterface::Edgecase(EdgecaseGpuMinerStatusMonitor {
                http_api_port: api_port,
                access_token: Arc::new(api_token),
                gpu_status_sender: self.gpu_status_sender.clone(),
                has_hashed: Arc::new(AtomicBool::new(false)),
            }),
        ))
    }

    fn name(&self) -> &str {
        "edgecase"
    }

    fn pid_file_name(&self) -> &str {
        "edgecase_pid"
    }
}

#[derive(Clone)]
pub struct EdgecaseGpuMinerStatusMonitor {
    http_api_port: u16,
    access_token: Arc<String>,
    gpu_status_sender: Sender<GpuMinerStatus>,
    /// Whether this miner instance has ever reported a positive rate. Before that, a zero
    /// reading means the first window is still filling; after it, zero means the miner stalled.
    has_hashed: Arc<AtomicBool>,
}

/// Same rule as the other GPU miners: fall back to another miner after three minutes of
/// unhealthiness, once per session.
static WAS_FALLBACK_TO_OTHER_MINER_TRIGGERED: AtomicBool = AtomicBool::new(false);

#[async_trait]
impl StatusMonitor for EdgecaseGpuMinerStatusMonitor {
    async fn handle_unhealthy(
        &self,
        duration_since_last_healthy_status: Duration,
    ) -> Result<HandleUnhealthyResult, anyhow::Error> {
        // The watcher reuses this monitor across restarts, so a fresh miner starts its
        // first-window wait again; without the reset its first zeros read as a stall.
        self.has_hashed.store(false, Ordering::Relaxed);
        info!(
            target: LOG_TARGET_STATUSES,
            "Handling unhealthy status for Edgecase | Duration since last healthy status: {:?}",
            duration_since_last_healthy_status.as_secs()
        );
        if duration_since_last_healthy_status.as_secs() > 60 * 3
            && !WAS_FALLBACK_TO_OTHER_MINER_TRIGGERED.load(Ordering::SeqCst)
        {
            match GpuManager::write().await.handle_unhealthy_miner().await {
                Ok(_) => {
                    info!(
                        target: LOG_TARGET_STATUSES,
                        "Edgecase: GPU Pool feature turned off due to prolonged unhealthiness."
                    );
                    WAS_FALLBACK_TO_OTHER_MINER_TRIGGERED.store(true, Ordering::SeqCst);
                    return Ok(HandleUnhealthyResult::Stop);
                }
                Err(error) => {
                    warn!(
                        target: LOG_TARGET_STATUSES,
                        "Edgecase: Failed to turn off GPU Pool feature: {error} | Continuing to monitor."
                    );
                    return Ok(HandleUnhealthyResult::Continue);
                }
            }
        }
        Ok(HandleUnhealthyResult::Continue)
    }

    async fn check_health(&self, uptime: Duration, timeout_duration: Duration) -> HealthStatus {
        let summary = match tokio::time::timeout(timeout_duration, self.fetch_summary()).await {
            Ok(Ok(summary)) => summary,
            Ok(Err(error)) => {
                warn!(target: LOG_TARGET_STATUSES, "Edgecase summary unreachable: {error}");
                self.send_default_status();
                return HealthStatus::Unhealthy;
            }
            Err(_) => {
                warn!(target: LOG_TARGET_STATUSES, "Timeout error in Edgecase check_health");
                self.send_default_status();
                return HealthStatus::Unhealthy;
            }
        };

        // `None` while the first window is still filling, which is not a zero rate.
        let rate = summary.hashrate.total_rate();
        let _ = self.gpu_status_sender.send(GpuMinerStatus {
            is_mining: true,
            estimated_earnings: 0,
            hash_rate: round_rate(rate.unwrap_or(0.0)),
            algorithm: GpuMinerType::Edgecase.main_algorithm(),
            donation_percent: summary
                .donation
                .as_ref()
                .and_then(|donation| donation.percent),
        });

        let health = resolve_health_status(uptime, rate, self.has_hashed.load(Ordering::Relaxed));
        if health == HealthStatus::Healthy {
            self.has_hashed.store(true, Ordering::Relaxed);
            if !GpuManager::read().await.is_current_miner_healthy().await {
                info!(target: LOG_TARGET_STATUSES, "Marking current miner as healthy again");
                let _unused = GpuManager::write().await.handle_healthy_miner().await;
            }
        }
        health
    }
}

/// What a health check should report, given how long the miner has been up, the rate the
/// summary carried (`None` until the first window closes) and whether it has ever hashed.
/// Split out from `check_health` so the policy can be tested without a miner.
fn resolve_health_status(uptime: Duration, rate: Option<f64>, has_hashed: bool) -> HealthStatus {
    if matches!(rate, Some(rate) if rate > 0.0) {
        return HealthStatus::Healthy;
    }
    if !has_hashed && uptime < STARTUP_GRACE_PERIOD {
        return HealthStatus::Initializing;
    }
    HealthStatus::Unhealthy
}

impl EdgecaseGpuMinerStatusMonitor {
    fn send_default_status(&self) {
        let _ = self
            .gpu_status_sender
            .send(GpuMinerStatus::default_with_algorithm(
                GpuMinerType::Edgecase.main_algorithm(),
            ));
    }

    /// Polls edgecase's xmrig-shaped `GET /2/summary`.
    async fn fetch_summary(&self) -> Result<EdgecaseHttpApiSummary, anyhow::Error> {
        let client = reqwest::Client::new();
        let url = format!("http://127.0.0.1:{}/2/summary", self.http_api_port);
        let response = client
            .get(url)
            .header("Authorization", format!("Bearer {}", self.access_token))
            .send()
            .await?;
        let text = response.text().await?;
        Ok(serde_json::from_str(&text)?)
    }
}

#[allow(clippy::cast_possible_truncation)]
fn round_rate(rate: f64) -> f64 {
    (rate * 100.0).round() / 100.0
}

#[derive(Debug, Deserialize)]
struct EdgecaseHttpApiSummary {
    hashrate: EdgecaseHttpApiHashrate,
    #[serde(default)]
    donation: Option<EdgecaseHttpApiDonation>,
}

#[derive(Debug, Deserialize)]
struct EdgecaseHttpApiDonation {
    /// What the miner says is in force, in percent of mining time.
    #[serde(default)]
    percent: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct EdgecaseHttpApiHashrate {
    /// One window rate per backend, `null` until the first window closes.
    #[serde(default)]
    total: Vec<Option<f64>>,
}

impl EdgecaseHttpApiHashrate {
    /// Sum of the per-backend windows, or `None` while every slot is still `null`: edgecase
    /// reports no rate rather than 0 until the first window has fully elapsed.
    fn total_rate(&self) -> Option<f64> {
        let rates: Vec<f64> = self.total.iter().flatten().copied().collect();
        (!rates.is_empty()).then(|| rates.iter().sum())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real payload from a host with no NVIDIA driver: edgecase still prints the envelope, which
    /// is exactly the case a supervisor has to tell apart from "the miner is broken".
    const NO_GPU_PAYLOAD: &str = r#"{
  "schema": "edgecase.devices/1",
  "miner": "edgecase",
  "source": "nvidia-smi",
  "count": 0,
  "devices": [],
  "error": "nvidia-smi could not be run: No such file or directory (os error 2)"
}"#;

    const TWO_DEVICE_PAYLOAD: &str = r#"{
  "schema": "edgecase.devices/1",
  "miner": "edgecase",
  "source": "nvidia-smi",
  "count": 2,
  "devices": [
    {"device_id": 0, "name": "NVIDIA GeForce RTX 3060", "vendor": "nvidia", "memory_mb": 12288,
     "compute_capability": "8.6", "pci_bus_id": "00000000:01:00.0", "uuid": "GPU-aaa",
     "c29_supported": true, "unsupported_reason": null},
    {"device_id": 1, "name": "NVIDIA GeForce GTX 1650", "vendor": "nvidia", "memory_mb": 4096,
     "compute_capability": "7.5", "pci_bus_id": "00000000:02:00.0", "uuid": "GPU-bbb",
     "c29_supported": false, "unsupported_reason": "compute capability 7.5 is below the sm_86 floor"}
  ]
}"#;

    fn parse_devices(payload: &str) -> Vec<InventoryDevice> {
        let payload: DevicesPayload = serde_json::from_str(payload).expect("valid payload");
        assert_eq!(payload.schema, DEVICES_SCHEMA);
        payload.devices
    }

    #[test]
    fn an_empty_inventory_is_a_verdict_not_an_error() {
        let devices = parse_devices(NO_GPU_PAYLOAD);
        assert!(devices.is_empty());
    }

    #[test]
    fn the_inventory_maps_into_the_supervisors_device_shape() {
        let devices: Vec<GpuCommonInformation> = parse_devices(TWO_DEVICE_PAYLOAD)
            .iter()
            .map(Into::into)
            .collect();

        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].device_id, 0);
        assert_eq!(devices[0].name, "NVIDIA GeForce RTX 3060");
        assert_eq!(devices[0].vendor, "nvidia");
        assert_eq!(devices[0].memory_mb, Some(12288));
        assert_eq!(devices[0].is_mineable, Some(true));
        assert_eq!(devices[0].unsupported_reason, None);
        assert!(devices[0].can_mine());
    }

    #[test]
    fn a_device_below_the_floor_keeps_the_inventorys_reason() {
        let devices: Vec<GpuCommonInformation> = parse_devices(TWO_DEVICE_PAYLOAD)
            .iter()
            .map(Into::into)
            .collect();

        assert_eq!(devices[1].is_mineable, Some(false));
        assert!(devices[1].is_known_unmineable());
        assert!(
            devices[1]
                .unsupported_reason
                .as_deref()
                .unwrap_or_default()
                .contains("sm_86")
        );
    }

    #[test]
    fn a_payload_from_another_schema_is_refused_rather_than_guessed() {
        let payload = NO_GPU_PAYLOAD.replace(DEVICES_SCHEMA, "edgecase.devices/2");
        let parsed: DevicesPayload = serde_json::from_str(&payload).expect("valid json");
        assert_ne!(parsed.schema, DEVICES_SCHEMA);
    }

    /// Shapes checked against edgecase v0.5.4's own `--probe-c29` output, produced with a stub
    /// solver so no GPU is needed: a chunked device reports `layout: "chunked"` with
    /// `alloc_bytes`, a refusal reports `ok: false`, `layout: "unknown"` and the solver's own
    /// line (with the `[chunkalloc] ` prefix already stripped).
    const PROBE_PAYLOAD: &str = r#"{
  "schema": "edgecase.c29probe/1",
  "miner": "edgecase",
  "solver": "bin/c29_solver",
  "ntrims": -1,
  "count": 3,
  "all_ok": false,
  "devices": [
    {"device_id": 0, "ok": true, "layout": "static", "alloc_bytes": 5692080128,
     "memory_required_mb": 5428, "free_bytes": 11811160064, "total_bytes": 12884901888,
     "graphs_per_sec": 7.812, "error": null, "elapsed_ms": 3120},
    {"device_id": 1, "ok": true, "layout": "chunked", "alloc_bytes": 4939212390,
     "memory_required_mb": 4710, "free_bytes": 5368709120, "total_bytes": 6442450944,
     "graphs_per_sec": 2.302, "error": null, "elapsed_ms": 4410},
    {"device_id": 2, "ok": false, "layout": "unknown", "alloc_bytes": null,
     "memory_required_mb": null, "free_bytes": 8388608000, "total_bytes": 8589934592,
     "graphs_per_sec": null,
     "error": "refusing cleanly: no memory layout fits 8589934592 bytes",
     "elapsed_ms": 812}
  ]
}"#;

    #[test]
    fn the_probe_payload_decodes_every_verdict() {
        let payload: C29ProbePayload = serde_json::from_str(PROBE_PAYLOAD).expect("valid payload");
        assert_eq!(payload.schema, C29_PROBE_SCHEMA);
        assert_eq!(payload.devices.len(), 3);
        assert!(payload.devices[0].ok);
        assert!(!payload.devices[0].layout_is_chunked());
        assert_eq!(payload.devices[0].memory_required_mb, Some(5428));
        assert!(payload.devices[1].ok);
        assert!(payload.devices[1].layout_is_chunked());
        assert!(!payload.devices[2].ok);
        assert!(
            payload.devices[2]
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("refusing cleanly")
        );
    }

    /// The routing rule this adapter exists for: the probe's verdict replaces the inventory's
    /// advisory one, including when it is *more* permissive.
    #[test]
    fn the_probe_verdict_overrides_the_inventory_verdict() {
        let payload: C29ProbePayload = serde_json::from_str(PROBE_PAYLOAD).expect("valid payload");
        let mut devices: Vec<GpuCommonInformation> = parse_devices(TWO_DEVICE_PAYLOAD)
            .iter()
            .map(Into::into)
            .collect();
        // Pretend the inventory refused device 0: the solver is the authority.
        devices[0].is_mineable = Some(false);
        devices[0].unsupported_reason = Some("below the floor".into());

        for device in &mut devices {
            let Some(verdict) = payload
                .devices
                .iter()
                .find(|verdict| verdict.device_id == device.device_id)
            else {
                continue;
            };
            apply_probe_verdict(device, verdict);
        }

        assert_eq!(devices[0].is_mineable, Some(true));
        assert_eq!(devices[0].unsupported_reason, None);
        assert_eq!(devices[1].is_mineable, Some(true));
        assert!(devices[1].unsupported_reason.is_none());
    }

    /// Real `--probe-c29` output from an RTX 3060 12 GB with ~5 GiB held by another
    /// process (edgecase v0.5.4, 2026-12-31): the solver chose its degraded layout and
    /// still mined, which is the verdict this adapter must keep minable.
    const CHUNKED_PROBE_PAYLOAD: &str = r#"{
  "schema": "edgecase.c29probe/1",
  "miner": "edgecase",
  "solver": "/root/leg/bin/c29_solver",
  "ntrims": -1,
  "count": 1,
  "all_ok": true,
  "devices": [
    {"device_id": 0, "ok": true, "layout": "chunked", "alloc_bytes": 4915724288,
     "memory_required_mb": 4688, "free_bytes": 479985664, "total_bytes": 12488343552,
     "graphs_per_sec": 2.857, "error": null, "elapsed_ms": 602}
  ]
}"#;

    #[test]
    fn a_chunked_probe_verdict_is_still_a_minable_device() {
        let payload: C29ProbePayload =
            serde_json::from_str(CHUNKED_PROBE_PAYLOAD).expect("valid payload");
        let verdict = &payload.devices[0];
        assert!(verdict.ok);
        assert!(verdict.layout_is_chunked());

        let inventory = parse_devices(TWO_DEVICE_PAYLOAD);
        let mut device: GpuCommonInformation = (&inventory[0]).into();
        apply_probe_verdict(&mut device, verdict);

        // Degraded layout is a rate, not a refusal: the card stays offered for mining.
        assert_eq!(device.is_mineable, Some(true));
        assert_eq!(device.unsupported_reason, None);
        assert!(device.can_mine());
        assert!(device.is_recommended_for_mining());
    }

    #[test]
    fn only_a_refused_verdict_makes_a_device_unmineable() {
        let payload: C29ProbePayload = serde_json::from_str(PROBE_PAYLOAD).expect("valid payload");
        let mut devices: Vec<GpuCommonInformation> = parse_devices(TWO_DEVICE_PAYLOAD)
            .iter()
            .map(Into::into)
            .collect();

        // Device 0: static ok.
        apply_probe_verdict(&mut devices[0], &payload.devices[0]);
        assert_eq!(devices[0].is_mineable, Some(true));
        assert_eq!(devices[0].unsupported_reason, None);
        assert!(!payload.devices[0].layout_is_chunked());

        // Device 2: the solver refused it; its own line becomes the reason.
        let refused = GpuCommonInformation {
            device_id: 2,
            ..devices[1].clone()
        };
        let mut refused = refused;
        apply_probe_verdict(&mut refused, &payload.devices[2]);
        assert_eq!(refused.is_mineable, Some(false));
        assert!(
            refused
                .unsupported_reason
                .as_deref()
                .unwrap_or_default()
                .contains("refusing cleanly")
        );
    }

    #[test]
    fn the_solver_lives_beside_the_executable() {
        let exe = PathBuf::from("/opt/universe/edgecase-v0.5.4-linux-x86_64/edgecase");
        let solver = solver_path(&exe);
        assert_eq!(
            solver,
            PathBuf::from("/opt/universe/edgecase-v0.5.4-linux-x86_64/bin/c29_solver")
        );
    }

    #[test]
    fn every_detected_device_can_be_excluded() {
        let (sender, _receiver) = tokio::sync::watch::channel(GpuMinerStatus::default());
        let mut miner = EdgecaseGpuMiner::new(sender);
        miner.gpu_devices = parse_devices(TWO_DEVICE_PAYLOAD)
            .iter()
            .map(Into::into)
            .collect();
        miner.excluded_devices = vec![0, 1];

        assert!(miner.devices_to_mine().is_err());
    }

    #[test]
    fn a_refused_device_is_not_handed_to_the_miner() {
        let (sender, _receiver) = tokio::sync::watch::channel(GpuMinerStatus::default());
        let mut miner = EdgecaseGpuMiner::new(sender);
        miner.gpu_devices = parse_devices(TWO_DEVICE_PAYLOAD)
            .iter()
            .map(Into::into)
            .collect();
        // The solver refused device 1 for its own reason.
        miner.gpu_devices[1].is_mineable = Some(false);
        miner.gpu_devices[1].unsupported_reason =
            Some("refusing cleanly: no free memory".to_string());

        assert_eq!(miner.devices_to_mine().expect("devices"), vec![0]);
    }

    #[test]
    fn only_unknown_devices_when_every_device_was_refused_reports_the_solver_line() {
        let (sender, _receiver) = tokio::sync::watch::channel(GpuMinerStatus::default());
        let mut miner = EdgecaseGpuMiner::new(sender);
        miner.gpu_devices = parse_devices(TWO_DEVICE_PAYLOAD)
            .iter()
            .map(Into::into)
            .collect();
        for device in &mut miner.gpu_devices {
            device.is_mineable = Some(false);
            device.unsupported_reason =
                Some(format!("refusing cleanly: device {}", device.device_id));
        }

        let error = miner
            .devices_to_mine()
            .expect_err("no mineable device left");
        let text = error.to_string();
        assert!(
            text.contains("device 0: refusing cleanly: device 0"),
            "{text}"
        );
        assert!(
            text.contains("device 1: refusing cleanly: device 1"),
            "{text}"
        );
    }

    #[test]
    fn an_unprobed_device_is_still_attempted() {
        let (sender, _receiver) = tokio::sync::watch::channel(GpuMinerStatus::default());
        let mut miner = EdgecaseGpuMiner::new(sender);
        miner.gpu_devices = parse_devices(TWO_DEVICE_PAYLOAD)
            .iter()
            .map(Into::into)
            .collect();
        // No probe answer: capability unknown, which reads as allowed.
        for device in &mut miner.gpu_devices {
            device.is_mineable = None;
        }

        assert_eq!(miner.devices_to_mine().expect("devices"), vec![0, 1]);
    }

    #[test]
    fn the_devices_to_mine_are_the_unexcluded_ones() {
        let (sender, _receiver) = tokio::sync::watch::channel(GpuMinerStatus::default());
        let mut miner = EdgecaseGpuMiner::new(sender);
        miner.gpu_devices = parse_devices(TWO_DEVICE_PAYLOAD)
            .iter()
            .map(Into::into)
            .collect();
        miner.excluded_devices = vec![1];

        assert_eq!(miner.devices_to_mine().expect("devices"), vec![0]);
    }

    #[test]
    fn the_reported_donation_is_carried_into_the_status() {
        let summary: EdgecaseHttpApiSummary = serde_json::from_str(
            r#"{"hashrate": {"unit": "graphs/s", "total": [4.7]}, "donation": {"percent": 0.0}}"#,
        )
        .expect("valid payload");
        assert_eq!(
            summary
                .donation
                .as_ref()
                .and_then(|donation| donation.percent),
            Some(0.0)
        );

        // A miner that reports no donation block must not be presented as donating nothing.
        let summary: EdgecaseHttpApiSummary =
            serde_json::from_str(r#"{"hashrate": {"unit": "graphs/s", "total": []}}"#)
                .expect("valid payload");
        assert_eq!(
            summary
                .donation
                .as_ref()
                .and_then(|donation| donation.percent),
            None
        );
    }

    #[test]
    fn the_summary_payload_sums_every_backend_window() {
        let summary: EdgecaseHttpApiSummary = serde_json::from_str(
            r#"{"hashrate": {"unit": "graphs/s", "total": [7.5, null, 2.25],
                 "cycles_per_s": {"unit": "cycles/s", "total": [315.0]}}}"#,
        )
        .expect("valid summary");
        assert_eq!(summary.hashrate.total_rate(), Some(9.75));
    }

    #[tokio::test]
    async fn the_donation_dial_reaches_the_command_line() {
        let (status_sender, _status_receiver) = tokio::sync::watch::channel(
            GpuMinerStatus::default_with_algorithm(GpuMinerType::Edgecase.main_algorithm()),
        );
        let mut miner = EdgecaseGpuMiner::new(status_sender);
        assert_eq!(miner.donation_percent, DEFAULT_DONATION_PERCENT);
        // edgecase honours 0 as "off", which is why the dial's lowest step is passed through
        // rather than being replaced by a floor.
        miner
            .load_donation_percent(0)
            .await
            .expect("the dial is accepted");
        miner
            .load_tari_address("1211test")
            .await
            .expect("the address is accepted");
        miner
            .load_connection_type(GpuConnectionType::Pool {
                pool_url: "pool.example:1".to_string(),
            })
            .await
            .expect("a pool connection is accepted");

        let (instance, _monitor) = miner
            .spawn_inner(
                PathBuf::from("/tmp/edgecase-test"),
                PathBuf::from("/tmp/edgecase-test/config"),
                PathBuf::from("/tmp/edgecase-test/logs"),
                PathBuf::from("/tmp/edgecase-test/edgecase"),
                true,
            )
            .expect("the spawn spec is built");

        let args = &instance.startup_spec.args;
        assert!(
            args.iter().any(|arg| arg == "--donation-percent=0"),
            "{args:?}"
        );
    }

    #[tokio::test]
    async fn the_worker_id_is_passed_without_the_pool_separator() {
        let (status_sender, _status_receiver) = tokio::sync::watch::channel(
            GpuMinerStatus::default_with_algorithm(GpuMinerType::Edgecase.main_algorithm()),
        );
        let mut miner = EdgecaseGpuMiner::new(status_sender);
        miner
            .load_tari_address("1211test")
            .await
            .expect("the address is accepted");
        miner
            .load_connection_type(GpuConnectionType::Pool {
                pool_url: "pool.example:1".to_string(),
            })
            .await
            .expect("a pool connection is accepted");
        // What the manager hands over for LuckyPool: the separator is part of the string
        // because lolMiner takes `<wallet><worker>` as one argument.
        miner
            .load_worker_name(Some(".Tari-universe"))
            .await
            .expect("the worker name is accepted");

        let (instance, _monitor) = miner
            .spawn_inner(
                PathBuf::from("/tmp/edgecase-test"),
                PathBuf::from("/tmp/edgecase-test/config"),
                PathBuf::from("/tmp/edgecase-test/logs"),
                PathBuf::from("/tmp/edgecase-test/edgecase"),
                true,
            )
            .expect("the spawn spec is built");

        let args = &instance.startup_spec.args;
        let index = args
            .iter()
            .position(|arg| arg == "--worker-id")
            .unwrap_or_else(|| panic!("no --worker-id in {args:?}"));
        assert_eq!(args[index + 1], "Tari-universe", "{args:?}");
        assert!(
            !args
                .iter()
                .any(|arg| arg.starts_with('.') && arg.contains("Tari")),
            "{args:?}"
        );
    }

    #[test]
    fn a_summary_before_the_first_window_reports_no_rate() {
        let summary: EdgecaseHttpApiSummary =
            serde_json::from_str(r#"{"hashrate": {"unit": "graphs/s", "total": [null]}}"#)
                .expect("valid summary");
        assert_eq!(summary.hashrate.total_rate(), None);
    }

    #[test]
    fn the_first_window_is_initializing_not_stalled() {
        // window still filling, and a 0 that arrived before any rate did
        for rate in [None, Some(0.0)] {
            assert_eq!(
                resolve_health_status(Duration::from_secs(10), rate, false),
                HealthStatus::Initializing
            );
        }
        assert_eq!(
            resolve_health_status(Duration::from_secs(10), Some(3.1), false),
            HealthStatus::Healthy
        );
    }

    #[test]
    fn a_silent_miner_past_the_grace_period_is_unhealthy() {
        for rate in [None, Some(0.0)] {
            assert_eq!(
                resolve_health_status(STARTUP_GRACE_PERIOD, rate, false),
                HealthStatus::Unhealthy
            );
            assert_eq!(
                resolve_health_status(Duration::from_secs(10), rate, true),
                HealthStatus::Unhealthy
            );
        }
    }

    #[test]
    fn the_probe_envelope_is_read_past_a_warning_and_a_nested_device_object() {
        // Captured from edgecase v0.5.4 on Windows with an RTX 3060 passed through: the warning
        // line comes first because Universe launches the miner without a config.toml, and the
        // payload nests a device object whose own `{` must not be taken for the envelope.
        let stdout = r#"WARNING: default config file './config.toml' not found; running with built-in defaults.
{
  "schema": "edgecase.c29probe/1",
  "miner": "edgecase",
  "solver": "C:\\bin/c29_solver.exe",
  "ntrims": -1,
  "count": 1,
  "all_ok": true,
  "devices": [
    {
      "device_id": 0,
      "ok": true,
      "layout": "static",
      "alloc_bytes": 5704253440,
      "memory_required_mb": 5440,
      "free_bytes": 6097469440,
      "total_bytes": 12884377600,
      "graphs_per_sec": 2.137,
      "error": null,
      "elapsed_ms": 900
    }
  ]
}"#;

        let text = probe_payload_text(stdout).expect("a payload was found");
        let payload: C29ProbePayload = serde_json::from_str(text).expect("the envelope parses");
        assert_eq!(payload.schema, C29_PROBE_SCHEMA);
        assert_eq!(payload.devices.len(), 1);
        assert!(payload.devices[0].ok);
        assert_eq!(payload.devices[0].memory_required_mb, Some(5440));
        assert!(!payload.devices[0].layout_is_chunked());
    }

    #[test]
    fn a_compact_probe_payload_still_parses() {
        let stdout = r#"{"schema":"edgecase.c29probe/1","devices":[{"device_id":0,"ok":false,"error":"no CUDA device 0"}]}"#;
        let text = probe_payload_text(stdout).expect("a payload was found");
        let payload: C29ProbePayload = serde_json::from_str(text).expect("the envelope parses");
        assert_eq!(payload.devices.len(), 1);
        assert!(!payload.devices[0].ok);
        assert_eq!(
            payload.devices[0].error.as_deref(),
            Some("no CUDA device 0")
        );
    }
}
