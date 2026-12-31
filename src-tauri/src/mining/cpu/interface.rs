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

use std::path::PathBuf;
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::watch::Sender;

use crate::{
    mining::{
        CpuConnectionType,
        cpu::{
            CpuMinerStatus,
            consts::CpuMiningProfile,
            miners::{status_api::StatusApiMonitor, xmrig::XmrigAdapter, xtminer::XtminerAdapter},
        },
    },
    process_adapter::{
        HandleUnhealthyResult, HealthStatus, ProcessAdapter, ProcessInstance, StatusMonitor,
    },
};

/// What the supervisor asks of a CPU miner, in terms every CPU miner can answer.
///
/// Deliberately not a flag list: the miners behind this interface do not share a command line
/// (`--url`/`--user` vs a pool table in a config file), so each adapter turns these calls into its
/// own switches.
#[async_trait]
pub trait CpuMinerInterfaceTrait: Send + Sync {
    async fn load_connection(
        &mut self,
        connection: CpuConnectionType,
        address: String,
    ) -> Result<(), anyhow::Error>;
    async fn load_threads(&mut self, threads: u32) -> Result<(), anyhow::Error>;
    async fn load_mining_profile(&mut self, profile: CpuMiningProfile)
    -> Result<(), anyhow::Error>;
    async fn load_donation_percent(&mut self, percent: u8) -> Result<(), anyhow::Error>;
    fn set_summary_broadcast(&mut self, sender: Sender<CpuMinerStatus>);
}

pub enum CpuMinerInterface {
    Xmrig(XmrigAdapter),
    Xtminer(XtminerAdapter),
}

#[async_trait]
impl CpuMinerInterfaceTrait for CpuMinerInterface {
    async fn load_connection(
        &mut self,
        connection: CpuConnectionType,
        address: String,
    ) -> Result<(), anyhow::Error> {
        match self {
            CpuMinerInterface::Xmrig(miner) => miner.load_connection(connection, address).await,
            CpuMinerInterface::Xtminer(miner) => miner.load_connection(connection, address).await,
        }
    }
    async fn load_threads(&mut self, threads: u32) -> Result<(), anyhow::Error> {
        match self {
            CpuMinerInterface::Xmrig(miner) => miner.load_threads(threads).await,
            CpuMinerInterface::Xtminer(miner) => miner.load_threads(threads).await,
        }
    }
    async fn load_mining_profile(
        &mut self,
        profile: CpuMiningProfile,
    ) -> Result<(), anyhow::Error> {
        match self {
            CpuMinerInterface::Xmrig(miner) => miner.load_mining_profile(profile).await,
            CpuMinerInterface::Xtminer(miner) => miner.load_mining_profile(profile).await,
        }
    }
    async fn load_donation_percent(&mut self, percent: u8) -> Result<(), anyhow::Error> {
        match self {
            CpuMinerInterface::Xmrig(miner) => miner.load_donation_percent(percent).await,
            CpuMinerInterface::Xtminer(miner) => miner.load_donation_percent(percent).await,
        }
    }
    fn set_summary_broadcast(&mut self, sender: Sender<CpuMinerStatus>) {
        match self {
            CpuMinerInterface::Xmrig(miner) => miner.set_summary_broadcast(sender),
            CpuMinerInterface::Xtminer(miner) => miner.set_summary_broadcast(sender),
        }
    }
}

#[derive(Clone)]
pub enum CpuMinerStatusInterface {
    Xmrig(StatusApiMonitor),
    Xtminer(StatusApiMonitor),
}

#[async_trait]
impl StatusMonitor for CpuMinerStatusInterface {
    async fn handle_unhealthy(
        &self,
        duration_since_last_healthy_status: Duration,
    ) -> Result<HandleUnhealthyResult, anyhow::Error> {
        match self {
            CpuMinerStatusInterface::Xmrig(monitor) => {
                monitor
                    .handle_unhealthy(duration_since_last_healthy_status)
                    .await
            }
            CpuMinerStatusInterface::Xtminer(monitor) => {
                monitor
                    .handle_unhealthy(duration_since_last_healthy_status)
                    .await
            }
        }
    }
    async fn check_health(&self, uptime: Duration, timeout_duration: Duration) -> HealthStatus {
        match self {
            CpuMinerStatusInterface::Xmrig(monitor) => {
                monitor.check_health(uptime, timeout_duration).await
            }
            CpuMinerStatusInterface::Xtminer(monitor) => {
                monitor.check_health(uptime, timeout_duration).await
            }
        }
    }
}

impl ProcessAdapter for CpuMinerInterface {
    type ProcessInstance = ProcessInstance;
    type StatusMonitor = CpuMinerStatusInterface;
    fn spawn_inner(
        &self,
        base_folder: PathBuf,
        config_folder: PathBuf,
        log_folder: PathBuf,
        binary_version_path: PathBuf,
        is_first_start: bool,
    ) -> Result<(Self::ProcessInstance, Self::StatusMonitor), anyhow::Error> {
        match self {
            CpuMinerInterface::Xmrig(miner) => miner
                .spawn_inner(
                    base_folder,
                    config_folder,
                    log_folder,
                    binary_version_path,
                    is_first_start,
                )
                .map(|(instance, monitor)| (instance, CpuMinerStatusInterface::Xmrig(monitor))),
            CpuMinerInterface::Xtminer(miner) => miner
                .spawn_inner(
                    base_folder,
                    config_folder,
                    log_folder,
                    binary_version_path,
                    is_first_start,
                )
                .map(|(instance, monitor)| (instance, CpuMinerStatusInterface::Xtminer(monitor))),
        }
    }
    fn name(&self) -> &str {
        match self {
            CpuMinerInterface::Xmrig(miner) => miner.name(),
            CpuMinerInterface::Xtminer(miner) => miner.name(),
        }
    }
    fn pid_file_name(&self) -> &str {
        match self {
            CpuMinerInterface::Xmrig(miner) => miner.pid_file_name(),
            CpuMinerInterface::Xtminer(miner) => miner.pid_file_name(),
        }
    }
}
