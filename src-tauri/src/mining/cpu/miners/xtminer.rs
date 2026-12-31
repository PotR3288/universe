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
use async_trait::async_trait;
use std::collections::HashMap;
use std::path::PathBuf;
use tari_shutdown::Shutdown;
use tokio::sync::watch::Sender;
use uuid::Uuid;

use crate::mining::CpuConnectionType;
use crate::mining::cpu::CpuMinerStatus;
use crate::mining::cpu::consts::{CpuMiningProfile, DEFAULT_DONATION_PERCENT};
use crate::mining::cpu::interface::CpuMinerInterfaceTrait;
use crate::mining::cpu::miners::status_api::StatusApiMonitor;
use crate::port_allocator::PortAllocator;
use crate::process_adapter::{ProcessAdapter, ProcessInstance, ProcessStartupSpec};

pub struct XtminerAdapter {
    connection_type: CpuConnectionType,
    address: String,
    http_api_token: String,
    http_api_port: u16,
    cpu_threads: Option<u32>,
    profile: CpuMiningProfile,
    donation_percent: u8,
    summary_broadcast: Sender<CpuMinerStatus>,
}

impl XtminerAdapter {
    pub fn new(summary_broadcast: Sender<CpuMinerStatus>) -> Self {
        let http_api_port = PortAllocator::new().assign_port_with_fallback();
        let http_api_token = Uuid::new_v4().to_string();
        Self {
            connection_type: CpuConnectionType::default(),
            address: String::new(),
            http_api_token,
            http_api_port,
            cpu_threads: None,
            profile: CpuMiningProfile::default(),
            donation_percent: DEFAULT_DONATION_PERCENT,
            summary_broadcast,
        }
    }

    /// xtminer's switches for the requested profile: the cache-only layout for Eco, the full dataset
    /// otherwise.
    fn profile_args(&self) -> Vec<String> {
        match self.profile {
            CpuMiningProfile::Eco => vec!["--randomx-mode=light".to_string()],
            CpuMiningProfile::Fast => vec!["--randomx-mode=fast".to_string()],
        }
    }
}

#[async_trait]
impl CpuMinerInterfaceTrait for XtminerAdapter {
    async fn load_connection(
        &mut self,
        connection: CpuConnectionType,
        address: String,
    ) -> Result<(), anyhow::Error> {
        self.connection_type = connection;
        self.address = address;
        Ok(())
    }

    async fn load_threads(&mut self, threads: u32) -> Result<(), anyhow::Error> {
        self.cpu_threads = (threads > 0).then_some(threads);
        Ok(())
    }

    async fn load_mining_profile(
        &mut self,
        profile: CpuMiningProfile,
    ) -> Result<(), anyhow::Error> {
        self.profile = profile;
        Ok(())
    }

    async fn load_donation_percent(&mut self, percent: u8) -> Result<(), anyhow::Error> {
        self.donation_percent = percent;
        Ok(())
    }

    fn set_summary_broadcast(&mut self, sender: Sender<CpuMinerStatus>) {
        self.summary_broadcast = sender;
    }
}

impl ProcessAdapter for XtminerAdapter {
    type StatusMonitor = StatusApiMonitor;
    type ProcessInstance = ProcessInstance;

    fn spawn_inner(
        &self,
        data_dir: PathBuf,
        _config_dir: PathBuf,
        _log_dir: PathBuf,
        binary_version_path: PathBuf,
        _is_first_start: bool,
    ) -> Result<(ProcessInstance, Self::StatusMonitor), anyhow::Error> {
        let xtminer_shutdown = Shutdown::new();

        let mut args = vec![];
        let connection_type_args = match &self.connection_type {
            CpuConnectionType::LocalMMProxy { local_proxy_url } => vec![
                format!("--url={local_proxy_url}"),
                "--user".to_string(),
                self.address.to_string(),
                // The proxy URL carries no scheme, so the mode is declared.
                "--daemon".to_string(),
            ],
            CpuConnectionType::Pool {
                pool_url,
                worker_name,
            } => {
                let extended_user_address = match worker_name {
                    Some(worker_name) => format!("{}{}", self.address, worker_name),
                    None => self.address.to_string(),
                };
                vec![
                    format!("--url={pool_url}"),
                    "--user".to_string(),
                    extended_user_address,
                ]
            }
        };
        args.extend(connection_type_args);

        args.push(format!("--api-port={}", self.http_api_port));
        args.push("--api".to_string());
        // The miner documents that a token on its command line is readable by any local user.
        let mut envs = HashMap::new();
        envs.insert("XTMINER_API_TOKEN".to_string(), self.http_api_token.clone());
        args.push(format!("--donation-percent={}", self.donation_percent));

        if let Some(cpu_threads) = self.cpu_threads {
            args.push(format!("--threads={cpu_threads}"));
        }
        args.push("--verbose".to_string());
        args.extend(self.profile_args());

        Ok((
            ProcessInstance {
                shutdown: xtminer_shutdown,
                handle: None,
                startup_spec: ProcessStartupSpec {
                    file_path: binary_version_path,
                    envs: Some(envs),
                    args,
                    data_dir,
                    pid_file_name: self.pid_file_name().to_string(),
                    name: self.name().to_string(),
                    output_sink: None,
                },
            },
            StatusApiMonitor::new(
                "xtminer",
                self.http_api_port.to_string(),
                self.http_api_token.clone(),
                self.summary_broadcast.clone(),
            ),
        ))
    }

    fn name(&self) -> &str {
        "xtminer"
    }

    fn pid_file_name(&self) -> &str {
        "xtminer_pid"
    }
}
