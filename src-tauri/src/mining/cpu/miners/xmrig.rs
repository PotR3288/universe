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
use log::warn;
use std::path::PathBuf;
use tari_shutdown::Shutdown;
use tokio::sync::watch::Sender;
use uuid::Uuid;

use crate::LOG_TARGET_APP_LOGIC;
use crate::mining::CpuConnectionType;
use crate::mining::cpu::CpuMinerStatus;
use crate::mining::cpu::consts::{CpuMiningProfile, DEFAULT_DONATION_PERCENT};
use crate::mining::cpu::interface::CpuMinerInterfaceTrait;
use crate::mining::cpu::miners::status_api::StatusApiMonitor;
use crate::port_allocator::PortAllocator;
use crate::process_adapter::{ProcessAdapter, ProcessInstance, ProcessStartupSpec};

pub struct XmrigAdapter {
    connection_type: CpuConnectionType,
    address: String,
    http_api_token: String,
    http_api_port: u16,
    /// `None` means "let xmrig decide" (the historical Ludicrous behaviour).
    cpu_threads: Option<u32>,
    profile: CpuMiningProfile,
    donation_percent: u8,
    summary_broadcast: Sender<CpuMinerStatus>,
}

impl XmrigAdapter {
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

    /// xmrig's switches for the requested profile: the cache-only layout for Eco, the full dataset
    /// otherwise. These are xmrig's names — the next adapter maps the same profile to its own.
    fn profile_args(&self) -> Vec<String> {
        match self.profile {
            CpuMiningProfile::Eco => vec!["--randomx-mode=light".to_string()],
            CpuMiningProfile::Fast => vec!["--randomx-mode=fast".to_string()],
        }
    }
}

#[async_trait]
impl CpuMinerInterfaceTrait for XmrigAdapter {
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
        // Zero would mean "no threads"; the manager never asks for it, and
        // treating it as "let xmrig decide" keeps the Ludicrous path (`None`)
        // expressible without a second knob.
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

impl ProcessAdapter for XmrigAdapter {
    type StatusMonitor = StatusApiMonitor;
    type ProcessInstance = ProcessInstance;

    fn spawn_inner(
        &self,
        data_dir: PathBuf,
        _config_dir: PathBuf,
        log_dir: PathBuf,
        binary_version_path: PathBuf,
        _is_first_start: bool,
    ) -> Result<(ProcessInstance, Self::StatusMonitor), anyhow::Error> {
        let xmrig_shutdown = Shutdown::new();

        let mut args = vec![];

        let connection_type_args = match &self.connection_type {
            CpuConnectionType::LocalMMProxy { local_proxy_url } => {
                let extra_args = vec![
                    "--user".to_string(),
                    self.address.to_string(),
                    "--daemon".to_string(),
                    "--retry-pause=1".to_string(),
                    format!("--url={}", local_proxy_url),
                    "--coin=monero".to_string(), // is it needed? if yes then is it needed for pool mining?
                ];
                extra_args
            }
            CpuConnectionType::Pool {
                pool_url,
                worker_name,
            } => {
                let mut extra_args = vec![];
                let extended_user_address = match worker_name {
                    Some(worker_name) => format!("{}{}", self.address, worker_name),
                    None => self.address.to_string(),
                };
                extra_args.push(format!("--url={}", pool_url));
                extra_args.push("--user".to_string());
                extra_args.push(extended_user_address);
                extra_args
            }
        };

        args.extend(connection_type_args);

        let xmrig_log_file = log_dir.join("xmrig").join("xmrig.log");
        std::fs::create_dir_all(
            xmrig_log_file
                .parent()
                .expect("Could not get xmrig root log dir"),
        )?;

        let xmrig_log_file_parent = xmrig_log_file
            .parent()
            .ok_or_else(|| anyhow::anyhow!("Could not get parent directory of xmrig log file"))?;

        match xmrig_log_file.to_str() {
            Some(log_file) => {
                args.push(format!("--log-file={}", &log_file));
            }
            None => {
                warn!(target: LOG_TARGET_APP_LOGIC, "Could not convert xmrig log file path to string");
                warn!(target: LOG_TARGET_APP_LOGIC, "Logs argument will not be added to xmrig");
            }
        };

        std::fs::create_dir_all(xmrig_log_file_parent).unwrap_or_else(|error| {
            warn!(target: LOG_TARGET_APP_LOGIC, "Could not create xmrig log file parent directory - {error}");
        });

        args.push(format!("--http-port={}", self.http_api_port));
        args.push(format!("--http-access-token={}", self.http_api_token));
        args.push(format!("--donate-level={}", self.donation_percent));

        // don't specify threads for ludicrous mode
        if let Some(cpu_threads) = self.cpu_threads {
            args.push(format!("--threads={cpu_threads}"));
        }
        args.push("--verbose".to_string());
        // Profile switches are xmrig's business, not the manager's.
        args.extend(self.profile_args());

        Ok((
            ProcessInstance {
                shutdown: xmrig_shutdown,
                handle: None,
                startup_spec: ProcessStartupSpec {
                    file_path: binary_version_path,
                    envs: None,
                    args,
                    data_dir,
                    pid_file_name: self.pid_file_name().to_string(),
                    name: self.name().to_string(),
                    output_sink: None,
                },
            },
            StatusApiMonitor::new(
                "xmrig",
                self.http_api_port.to_string(),
                self.http_api_token.clone(),
                self.summary_broadcast.clone(),
            ),
        ))
    }

    fn name(&self) -> &str {
        "xmrig"
    }

    fn pid_file_name(&self) -> &str {
        "xmrig_pid"
    }
}
