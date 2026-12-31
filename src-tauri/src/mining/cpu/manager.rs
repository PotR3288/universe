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

#[cfg(target_os = "windows")]
use windows_sys::Win32::System::Threading::{
    GetActiveProcessorCount, GetMaximumProcessorGroupCount,
};

use std::{sync::LazyLock, thread};

use log::{error, info};
use tari_shutdown::Shutdown;
use tauri::{AppHandle, Manager};
use tauri_plugin_sentry::sentry;
use tokio::{
    select,
    sync::{
        RwLock,
        watch::{Receiver, Sender},
    },
};

use crate::{
    LOG_TARGET_APP_LOGIC, LOG_TARGET_STATUSES, UniverseAppState,
    configs::{
        config_mining::{ConfigMining, ConfigMiningContent},
        config_pools::ConfigPools,
        config_wallet::ConfigWallet,
        pools::{PoolOrigin, cpu_pools::CpuPool},
        trait_config::ConfigImpl,
    },
    events_emitter::EventsEmitter,
    internal_wallet::InternalWallet,
    mining::{
        CpuConnectionType, MinerControlsState, MiningError,
        cpu::{
            CpuMinerStatus,
            consts::{CpuMinerType, CpuMiningProfile},
            interface::{CpuMinerInterface, CpuMinerInterfaceTrait},
            miners::{xmrig::XmrigAdapter, xtminer::XtminerAdapter},
        },
        pools::{PoolManagerInterfaceTrait, cpu_pool_manager::CpuPoolManager},
    },
    node::node_adapter::BaseNodeStatus,
    process_adapter::ProcessAdapter,
    process_watcher::{ProcessWatcher, ProcessWatcherStats},
    systemtray_manager::{SystemTrayEvents, SystemTrayManager},
    tasks_tracker::TasksTrackers,
};

static INSTANCE: LazyLock<RwLock<CpuManager>> = LazyLock::new(|| RwLock::new(CpuManager::new()));

pub struct CpuManager {
    app_handle: Option<AppHandle>,
    // ======= Process watcher =======
    process_watcher: ProcessWatcher<CpuMinerInterface>,
    /// The CPU miner currently loaded into the process watcher.
    selected_miner: CpuMinerType,
    // ======= Parameters tracking =======
    status_thread_shutdown: Shutdown,
    process_stats_collector: Sender<ProcessWatcherStats>,
    cpu_internal_status_channel: Sender<CpuMinerStatus>,
    cpu_external_status_channel: Sender<CpuMinerStatus>,
    node_status_channel: Option<Receiver<BaseNodeStatus>>, // Optional, only if connected to a node
    // ======= Cached config =======
    connection_type: CpuConnectionType,
    /// The mode the running process was started with. It differs from the
    /// config's `selected_mining_mode` while a new mode is being applied, and
    /// is what the scheduler uses to decide whether a restart is actually
    /// needed: the config only claims a mode, this records what the process
    /// really runs. `None` while no process is tracked.
    applied_mining_mode: Option<String>,
    #[allow(dead_code)]
    tari_address: Option<String>,
    #[allow(dead_code)]
    pool: Option<CpuPool>,
    #[allow(dead_code)]
    intensity_percentage: Option<u32>,
}

impl CpuManager {
    pub fn new() -> Self {
        // RandomX dataset init (minutes in fast mode) is handled by the
        // health check returning Initializing until the first nonzero
        // hashrate — the watcher never restarts an Initializing process.
        // This grace only covers the window before the HTTP API answers,
        // and bounds how fast a stalled miner is restarted.
        let mut process_watcher = ProcessWatcher::new(
            Self::resolve_miner_interface(&CpuMinerType::Xmrig),
            Sender::new(ProcessWatcherStats::default()),
        );
        process_watcher.expected_startup_time = std::time::Duration::from_secs(30);
        Self {
            app_handle: None,
            // ======= Process watcher =======
            process_watcher,
            selected_miner: CpuMinerType::Xmrig,
            // ======= Parameters tracking =======
            status_thread_shutdown: Shutdown::new(),
            process_stats_collector: Sender::new(ProcessWatcherStats::default()),
            cpu_external_status_channel: Sender::new(CpuMinerStatus::default()),
            cpu_internal_status_channel: Sender::new(CpuMinerStatus::default()),
            node_status_channel: None,
            // ======= Cached config =======
            connection_type: CpuConnectionType::default(),
            applied_mining_mode: None,
            tari_address: None,
            pool: None,
            intensity_percentage: None,
        }
    }

    #[allow(dead_code)]
    pub async fn read() -> tokio::sync::RwLockReadGuard<'static, CpuManager> {
        INSTANCE.read().await
    }

    pub async fn write() -> tokio::sync::RwLockWriteGuard<'static, CpuManager> {
        INSTANCE.write().await
    }

    pub async fn load_app_handle(&mut self, app_handle: AppHandle) {
        self.app_handle = Some(app_handle);
    }

    pub async fn initialize(
        process_stats_collector: Sender<ProcessWatcherStats>,
        status_channel: Sender<CpuMinerStatus>,
        node_status_channel: Option<Receiver<BaseNodeStatus>>,
    ) {
        let mut instance = INSTANCE.write().await;

        instance.process_stats_collector = process_stats_collector;
        instance.cpu_external_status_channel = status_channel;
        instance.node_status_channel = node_status_channel;

        let internal_status_channel = instance.cpu_internal_status_channel.clone();
        instance
            .process_watcher
            .adapter
            .set_summary_broadcast(internal_status_channel);
    }
    pub async fn start_mining(&mut self) -> Result<(), anyhow::Error> {
        info!(target: LOG_TARGET_APP_LOGIC, "Starting cpu miner");
        match self.start_mining_inner().await {
            Ok(started_mode) => {
                if let Some(mode) = started_mode {
                    // Record what this process actually runs with: the mode
                    // read together with the usage percentage at spawn time.
                    // The scheduler compares against this, not the config, so
                    // a restart that failed halfway cannot leave the miner
                    // stuck on an old mode the config already claims is gone.
                    self.applied_mining_mode = Some(mode);
                }
                info!(target: LOG_TARGET_APP_LOGIC, "Started cpu miner");
                EventsEmitter::emit_update_cpu_miner_state(MinerControlsState::Started).await;
                SystemTrayManager::send_event(SystemTrayEvents::CpuMiningActivity(true)).await;
                Ok(())
            }
            Err(e) => {
                let err_msg = format!("Could not start CPU mining: {e}");

                // Only report genuine operational failures to Sentry, not user-environment issues
                if MiningError::is_user_environment_error(&e) {
                    info!(target: LOG_TARGET_APP_LOGIC, "{err_msg}");
                } else {
                    error!(target: LOG_TARGET_APP_LOGIC, "{err_msg}");
                    sentry::capture_message(&err_msg, sentry::Level::Error);
                }

                EventsEmitter::emit_update_cpu_miner_state(MinerControlsState::Stopped).await;
                SystemTrayManager::send_event(SystemTrayEvents::CpuMiningActivity(false)).await;
                Err(anyhow::anyhow!(err_msg))
            }
        }
    }

    /// Restarts the miner so it picks up the currently configured mining mode.
    ///
    /// The miner reads its mode settings (thread count) only in
    /// `start_mining_inner`, and `start_mining` returns early when the miner
    /// is already running, so a mode change has no effect on a running miner
    /// until it is stopped and started again. A stopped miner is simply
    /// started, which already uses the configured mode.
    pub async fn restart_mining(&mut self) -> Result<(), anyhow::Error> {
        if self.is_running() {
            self.stop_mining().await?;
        }
        self.start_mining().await
    }

    /// Returns the mining mode a new process was started with. `None` means
    /// the miner was already running (and therefore still uses its previous
    /// mode) or that no app handle was available.
    async fn start_mining_inner(&mut self) -> Result<Option<String>, anyhow::Error> {
        let cpu_mining_enabled = *ConfigMining::content().await.cpu_mining_enabled();

        if !cpu_mining_enabled {
            return Err(MiningError::CpuMiningDisabled.into());
        }

        if self.process_watcher.is_running() {
            info!(target: LOG_TARGET_APP_LOGIC, "CPU miner is already running");
            return Ok(None);
        }

        EventsEmitter::emit_update_cpu_miner_state(MinerControlsState::Initiated).await;

        if let Some(app_handle) = &self.app_handle {
            let base_path = app_handle
                .path()
                .app_local_data_dir()
                .expect("Could not get data dir");
            let config_path = app_handle
                .path()
                .app_config_dir()
                .expect("Could not get config dir");
            let log_path = app_handle
                .path()
                .app_log_dir()
                .expect("Could not get log dir");

            let global_shutdown_signal =
                TasksTrackers::current().cpu_mining_phase.get_signal().await;
            self.status_thread_shutdown = Shutdown::new();
            let task_tracker = TasksTrackers::current()
                .cpu_mining_phase
                .get_task_tracker()
                .await;

            let app_state = app_handle.state::<UniverseAppState>();
            let mmproxy_manager = &app_state.mm_proxy_manager;

            if *ConfigPools::content().await.cpu_pool_enabled() {
                let pool_url = ConfigPools::content()
                    .await
                    .current_cpu_pool()
                    .pool_url
                    .clone();
                let tari_address = InternalWallet::tari_address().await?;

                // Worker name format depends on the pool
                // LuckyPool: .Tari-Universe
                // Kryptex: /Tari-Universe
                // SupportXTM: Not specified so we use None
                let worker_name = match ConfigPools::content().await.current_cpu_pool().pool_origin
                {
                    PoolOrigin::LuckyPool => Some(".Tari-universe"),
                    PoolOrigin::SupportXTM => None,
                    PoolOrigin::Kryptex => Some("/Tari-universe"),
                };

                self.process_watcher
                    .adapter
                    .load_connection(
                        CpuConnectionType::Pool {
                            pool_url,
                            worker_name: worker_name.map(|s| s.to_string()),
                        },
                        tari_address.to_base58(),
                    )
                    .await?;
            } else {
                let monero_address =
                    solo_mining_address(ConfigWallet::content().await.monero_address().clone())?;
                let host_name = "127.0.0.1".to_string();
                let mmproxy_port = mmproxy_manager.get_monero_port().await?;
                let local_proxy_url = format!("{host_name}:{mmproxy_port}");

                self.process_watcher
                    .adapter
                    .load_connection(
                        CpuConnectionType::LocalMMProxy { local_proxy_url },
                        monero_address.to_string(),
                    )
                    .await?;
            }

            // The binary follows the selected miner, as the GPU manager resolves its own.
            let binary = match &self.selected_miner {
                CpuMinerType::Xmrig => crate::binaries::Binaries::Xmrig,
                CpuMinerType::Xtminer => crate::binaries::Binaries::Xtminer,
            };

            let mining_config = ConfigMining::content().await;
            let cpu_usage_percentage = mining_config.get_selected_cpu_usage_percentage();
            let started_mode = mining_config.selected_mining_mode().clone();

            // Eco (<=1%): a small exact thread count in the low-footprint
            // layout. Anything else: the requested share of the machine with
            // the full dataset. The manager decides the numbers; the adapter
            // decides which switches express them.
            let (threads, profile) = if cpu_usage_percentage <= 1 {
                (
                    self.determine_number_of_cores_to_use(10).await,
                    CpuMiningProfile::Eco,
                )
            } else {
                (
                    self.determine_number_of_cores_to_use(cpu_usage_percentage)
                        .await,
                    CpuMiningProfile::Fast,
                )
            };

            self.process_watcher.adapter.load_threads(threads).await?;
            self.process_watcher
                .adapter
                .load_mining_profile(profile)
                .await?;
            self.process_watcher
                .adapter
                .load_donation_percent(mining_config.effective_donation_percent())
                .await?;

            self.process_watcher
                .start(
                    base_path,
                    config_path,
                    log_path,
                    binary,
                    global_shutdown_signal,
                    task_tracker,
                )
                .await?;

            if *ConfigPools::content().await.cpu_pool_enabled() {
                CpuPoolManager::start_stats_watcher().await;
            }

            self.initialize_status_updates().await;

            Ok(Some(started_mode))
        } else {
            info!(target: LOG_TARGET_APP_LOGIC, "CPU miner was not started because the app handle is not set");
            Ok(None)
        }
    }

    pub fn is_running(&self) -> bool {
        self.process_watcher.is_running()
    }

    /// The mining mode the running process was started with, if the process
    /// is tracked by this manager.
    pub fn applied_mining_mode(&self) -> Option<&str> {
        self.applied_mining_mode.as_deref()
    }

    /// Swaps the miner without touching the config — the path every automatic
    /// switch uses.
    pub async fn switch_miner(&mut self, new_miner: CpuMinerType) -> Result<(), anyhow::Error> {
        info!(target: LOG_TARGET_APP_LOGIC, "Switching cpu miner to: {new_miner}");
        // The binary for a miner the user has never run is not on disk yet; the
        // switch is the first place that needs it, and this is the only path that
        // changes the selected miner.
        let binary = match &new_miner {
            CpuMinerType::Xmrig => crate::binaries::Binaries::Xmrig,
            CpuMinerType::Xtminer => crate::binaries::Binaries::Xtminer,
        };
        crate::binaries::binaries_resolver::BinaryResolver::current()
            .initialize_binary(binary, None)
            .await?;
        let adapter = Self::resolve_miner_interface(&new_miner);

        self.stop_mining().await.ok();

        self.selected_miner = new_miner.clone();
        self.process_watcher.adapter = adapter;

        info!(target: LOG_TARGET_APP_LOGIC, "Switched cpu miner to: {new_miner}");
        Ok(())
    }

    /// Switches to the miner the user picked and remembers it as their choice.
    /// Only this path writes the config, so an automatic switch never rewrites
    /// what the user asked for and the saved choice is honoured again as soon
    /// as that miner works.
    pub async fn select_miner_by_user(
        &mut self,
        new_miner: CpuMinerType,
    ) -> Result<(), anyhow::Error> {
        self.switch_miner(new_miner.clone()).await?;
        ConfigMining::update_field(ConfigMiningContent::set_cpu_miner_type, new_miner).await?;
        Ok(())
    }

    fn resolve_miner_interface(miner_type: &CpuMinerType) -> CpuMinerInterface {
        let summary_broadcast = Sender::new(CpuMinerStatus::default());
        match miner_type {
            CpuMinerType::Xmrig => CpuMinerInterface::Xmrig(XmrigAdapter::new(summary_broadcast)),
            CpuMinerType::Xtminer => {
                CpuMinerInterface::Xtminer(XtminerAdapter::new(summary_broadcast))
            }
        }
    }

    async fn determine_number_of_cores_to_use(&self, cpu_usage_percentage: u32) -> u32 {
        let max_cpu_available =
            Self::max_logical_processors(self.selected_miner.spans_processor_groups());

        // LocalNet's difficulty is 1, so every hash is a block the node has to process. On a 64
        // core CI runner the Eco share alone is 6 threads, enough block submissions to swamp the
        // node whenever the host is busy. Test builds mine with a single thread.
        let cpu_cores_to_use = if cfg!(feature = "test-mode") {
            1
        } else {
            Self::cores_from_percentage(max_cpu_available, cpu_usage_percentage)
        };

        info!(target: LOG_TARGET_APP_LOGIC, "Using {cpu_cores_to_use} CPU cores for mining");

        cpu_cores_to_use
    }

    /// The requested percentage of the machine, never zero and never more than it has.
    fn cores_from_percentage(max_cpu_available: u32, cpu_usage_percentage: u32) -> u32 {
        let max_cpu_available = max_cpu_available.max(1);
        max_cpu_available
            .saturating_mul(cpu_usage_percentage)
            .saturating_div(100)
            .clamp(1, max_cpu_available)
    }

    /// How many threads the machine has, as far as the selected miner can use them.
    ///
    /// `std::thread::available_parallelism` reports the first Windows processor group only (64
    /// threads), so a group-aware miner is offered the sum across groups instead. The bundled worker
    /// keeps the capped count: its thread placement across groups is unverified, and asking it for
    /// more than one group's worth would oversubscribe the first.
    fn max_logical_processors(spans_processor_groups: bool) -> u32 {
        #[cfg(target_os = "windows")]
        if spans_processor_groups {
            let total = Self::processor_group_threads();
            if total > 0 {
                info!(target: LOG_TARGET_APP_LOGIC, "Available CPU cores: {total} (all processor groups)");
                return total;
            }
        }
        #[cfg(not(target_os = "windows"))]
        let _ = spans_processor_groups;

        match thread::available_parallelism() {
            Ok(available_cpus) => {
                info!(target:LOG_TARGET_APP_LOGIC, "Available CPU cores: {available_cpus}");
                u32::try_from(available_cpus.get()).unwrap_or(1)
            }
            Err(err) => {
                error!("Available CPU cores: Unknown, error: {err}");
                1
            }
        }
    }

    #[cfg(target_os = "windows")]
    fn processor_group_threads() -> u32 {
        let group_count = unsafe { GetMaximumProcessorGroupCount() };
        let mut total: u32 = 0;
        for group in 0..group_count {
            total = total.saturating_add(unsafe { GetActiveProcessorCount(group) });
        }
        total
    }

    pub async fn stop_mining(&mut self) -> Result<(), anyhow::Error> {
        info!(target: LOG_TARGET_APP_LOGIC, "Stopping cpu miner");
        {
            self.process_watcher.status_monitor = None;
            self.process_watcher.stop().await?;
            self.applied_mining_mode = None;
            self.status_thread_shutdown.trigger();
            let _res = self
                .cpu_external_status_channel
                .send(CpuMinerStatus::default());
        }
        info!(target: LOG_TARGET_APP_LOGIC, "Stopped cpu miner process");
        // Mark mining as stopped in pool manager
        // It will handle stopping the stats watcher after 1 hour of grace period
        CpuPoolManager::handle_mining_status_change(false).await;
        info!(target: LOG_TARGET_APP_LOGIC, "Marked mining as stopped in pool manager");
        EventsEmitter::emit_update_cpu_miner_state(MinerControlsState::Stopped).await;
        SystemTrayManager::send_event(SystemTrayEvents::CpuMiningActivity(false)).await;
        info!(target: LOG_TARGET_APP_LOGIC, "Stopped cpu miner");
        Ok(())
    }

    pub async fn on_app_exit(&self) {
        match self
            .process_watcher
            .adapter
            .ensure_no_hanging_processes_are_running()
            .await
        {
            Ok(_) => {
                info!(target: LOG_TARGET_APP_LOGIC, "CpuMiner processes cleaned up successfully on app exit");
            }
            Err(e) => {
                error!(target: LOG_TARGET_APP_LOGIC, "Failed to clean up CpuMiner processes on app exit: {}", e);
            }
        }
    }

    pub async fn initialize_status_updates(&mut self) {
        let mut cpu_internal_status_reciever = self.cpu_internal_status_channel.subscribe();
        let cpu_external_status_channel = self.cpu_external_status_channel.clone();
        let connection_type = self.connection_type.clone();

        let mut internal_shutdown_signal = self.status_thread_shutdown.to_signal();
        let mut global_shutdown_signal =
            TasksTrackers::current().cpu_mining_phase.get_signal().await;
        let task_tracker = TasksTrackers::current()
            .cpu_mining_phase
            .get_task_tracker()
            .await;

        task_tracker.spawn(async move {
            loop {
                select! {
                    _ = internal_shutdown_signal.wait() => {
                        info!(target: LOG_TARGET_STATUSES, "Shutting down cpu miner status updates");
                        EventsEmitter::emit_cpu_mining_update(CpuMinerStatus::default()).await;
                        SystemTrayManager::send_event(SystemTrayEvents::CpuHashrate(0.0)).await;
                        break;
                    },
                    _ = global_shutdown_signal.wait() => {
                        info!(target: LOG_TARGET_STATUSES, "Shutting down cpu miner status updates");
                        // Emit a final stopped status; otherwise frontends keep
                        // the last is_mining=true forever when a phase restart
                        // (e.g. exchange-miner switch) kills this loop.
                        EventsEmitter::emit_cpu_mining_update(CpuMinerStatus::default()).await;
                        SystemTrayManager::send_event(SystemTrayEvents::CpuHashrate(0.0)).await;
                        break;
                    },
                    updated_status = cpu_internal_status_reciever.changed() => {
                        info!(target: LOG_TARGET_STATUSES, "Received cpu miner status update");
                        if updated_status.is_ok() {
                            let status = cpu_internal_status_reciever.borrow().clone();
                            let paresd_status = match connection_type {
                                CpuConnectionType::LocalMMProxy { .. } => status.clone(),
                                CpuConnectionType::Pool { .. } => Self::handle_pool_connection_type_status_change(status.clone()).await,
                            };
                            let _res = cpu_external_status_channel.send(paresd_status.clone());
                            EventsEmitter::emit_cpu_mining_update(paresd_status.clone()).await;

                            SystemTrayManager::send_event(SystemTrayEvents::CpuHashrate(paresd_status.hash_rate)).await;
                        } else {
                            break;
                        }
                    }
                }
            }
        });
    }

    async fn handle_pool_connection_type_status_change(
        gpu_status: CpuMinerStatus,
    ) -> CpuMinerStatus {
        gpu_status
    }

    #[allow(dead_code)]
    pub async fn handle_selected_miner_not_available() {
        todo!()
    }
    #[allow(dead_code)]
    pub fn handle_mining_address_change(_new_address: &str) {
        todo!()
    }
    #[allow(dead_code)]
    pub fn handle_mining_pool_change(_enabled: bool) {
        todo!()
    }
}

/// Solo CPU mining pays out to the Monero address, which may be blank: refuse with a message the
/// "Could not start CPU mining" toast shows as is.
fn solo_mining_address(monero_address: String) -> Result<String, anyhow::Error> {
    if monero_address.trim().is_empty() {
        return Err(anyhow::anyhow!(
            "No Monero address is set. Add one under Settings > Advanced > Monero address to mine solo."
        ));
    }
    Ok(monero_address)
}

#[cfg(test)]
mod tests {
    use super::{CpuManager, solo_mining_address};
    use crate::mining::cpu::consts::CpuMinerType;

    #[test]
    fn test_cores_from_percentage_is_the_share_of_the_machine() {
        assert_eq!(CpuManager::cores_from_percentage(64, 50), 32);
        assert_eq!(CpuManager::cores_from_percentage(64, 100), 64);
        // The case the capped count could never express: more threads than one processor group.
        assert_eq!(CpuManager::cores_from_percentage(128, 100), 128);
        assert_eq!(CpuManager::cores_from_percentage(128, 10), 12);
    }

    #[test]
    fn test_cores_from_percentage_never_returns_zero() {
        assert_eq!(CpuManager::cores_from_percentage(1, 1), 1);
        assert_eq!(CpuManager::cores_from_percentage(128, 0), 1);
        assert_eq!(CpuManager::cores_from_percentage(0, 50), 1);
    }

    #[test]
    fn test_only_the_group_aware_miner_is_offered_every_group() {
        assert!(CpuMinerType::Xtminer.spans_processor_groups());
        assert!(!CpuMinerType::Xmrig.spans_processor_groups());
    }

    #[test]
    fn test_solo_mining_address_blank_address_errors_with_where_to_set_it() {
        let error = solo_mining_address(String::new())
            .expect_err("solo mining needs a Monero address")
            .to_string();
        assert!(error.contains("Monero address"), "{error}");
        assert!(error.contains("Settings"), "{error}");
        assert!(error.contains("Advanced"), "{error}");
    }

    #[test]
    fn test_solo_mining_address_set_address_is_passed_through() {
        let address = "4".repeat(95);
        assert_eq!(
            solo_mining_address(address.clone()).expect("a set address mines"),
            address
        );
    }
}
