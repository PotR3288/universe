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
use log::{info, warn};
use serde::Deserialize;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;
use tokio::sync::watch::Sender;

use crate::LOG_TARGET_STATUSES;
use crate::mining::cpu::{CpuMinerConnectionStatus, CpuMinerStatus};
use crate::process_adapter::{HandleUnhealthyResult, HealthStatus, StatusMonitor};
use crate::setup::setup_manager::SetupManager;

// This is a flag to indicate if the fallback to solo mining has been triggered
// We want to avoid triggering it multiple times per session
static WAS_FALLBACK_TO_SOLO_MINING_TRIGGERED: AtomicBool = AtomicBool::new(false);

/// The xmrig-compatible HTTP status API both CPU miners serve, so one monitor reads either.
#[derive(Clone)]
pub struct StatusApiMonitor {
    miner: &'static str,
    http_api_port: String,
    access_token: String,
    summary_broadcast: Sender<CpuMinerStatus>,
    /// Whether this instance has ever reported a nonzero hashrate.
    /// Before that, a 0 reading means the RandomX dataset is still
    /// initializing (minutes in fast mode) — Initializing, not Unhealthy.
    /// After it, a sustained 0 means the miner stalled and needs a restart.
    has_hashed: Arc<AtomicBool>,
    /// Consecutive zero-hashrate readings after having hashed; a single
    /// zero sample is a normal transient (e.g. around a mode change).
    zero_streak: Arc<AtomicU32>,
}

impl StatusApiMonitor {
    pub fn new(
        miner: &'static str,
        http_api_port: String,
        access_token: String,
        summary_broadcast: Sender<CpuMinerStatus>,
    ) -> Self {
        Self {
            miner,
            http_api_port,
            access_token,
            summary_broadcast,
            has_hashed: Arc::new(AtomicBool::new(false)),
            zero_streak: Arc::new(AtomicU32::new(0)),
        }
    }
}

#[async_trait]
impl StatusMonitor for StatusApiMonitor {
    async fn handle_unhealthy(
        &self,
        duration_since_last_healthy_status: Duration,
    ) -> Result<HandleUnhealthyResult, anyhow::Error> {
        // The watcher reuses this monitor across restarts and calls this
        // right before restarting the miner. The fresh instance begins with
        // dataset init again — reset the hashing state so its zeros read
        // as Initializing, not as a stall of the previous instance.
        self.has_hashed.store(false, Ordering::Relaxed);
        self.zero_streak.store(0, Ordering::Relaxed);
        // Fallback to solo mining if the miner has been unhealthy for more than 30 minutes
        let miner = self.miner;
        info!(target: LOG_TARGET_STATUSES, "Handling unhealthy status for {miner} | Duration since last healthy status: {:?}", duration_since_last_healthy_status.as_secs());
        if duration_since_last_healthy_status.as_secs().gt(&(60 * 30))
            && !WAS_FALLBACK_TO_SOLO_MINING_TRIGGERED.load(Ordering::SeqCst)
        {
            match SetupManager::get_instance()
                .turn_off_cpu_pool_feature()
                .await
            {
                Ok(_) => {
                    info!(target: LOG_TARGET_STATUSES, "{miner}: CPU Pool feature turned off due to prolonged unhealthiness.");
                    WAS_FALLBACK_TO_SOLO_MINING_TRIGGERED.store(true, Ordering::SeqCst);
                    return Ok(HandleUnhealthyResult::Stop);
                }
                Err(error) => {
                    warn!(target: LOG_TARGET_STATUSES, "{miner}: Failed to turn off CPU Pool feature: {error} | Continuing to monitor.");
                    return Ok(HandleUnhealthyResult::Continue);
                }
            }
        } else {
            return Ok(HandleUnhealthyResult::Continue);
        }
    }

    async fn check_health(&self, uptime: Duration, timeout_duration: Duration) -> HealthStatus {
        let miner = self.miner;
        match tokio::time::timeout(timeout_duration, self.status()).await {
            Ok(status) => match status {
                Ok(status) => {
                    let _result = self.summary_broadcast.send(status.clone());

                    if status.hash_rate.le(&0.0) {
                        if !self.has_hashed.load(Ordering::Relaxed) {
                            // RandomX dataset init reports 0 until complete —
                            // minutes in fast mode. Restarting here restarts
                            // the init from scratch, forever. Degrade to
                            // Unhealthy only past a generous cap so a truly
                            // wedged init still recovers eventually.
                            if uptime < Duration::from_secs(600) {
                                warn!(target: LOG_TARGET_STATUSES, "{miner} hash rate is 0 (still initializing)");
                                return HealthStatus::Initializing;
                            }
                            warn!(target: LOG_TARGET_STATUSES, "{miner} never produced a hashrate within 10 minutes — treating as wedged");
                            return HealthStatus::Unhealthy;
                        }
                        let streak = self.zero_streak.fetch_add(1, Ordering::Relaxed) + 1;
                        if streak < 3 {
                            // Single zero samples are normal transients
                            // (e.g. around a mode change) — don't restart.
                            warn!(target: LOG_TARGET_STATUSES, "{miner} hash rate is 0 (transient, streak {streak})");
                            return HealthStatus::Warning;
                        }
                        warn!(target: LOG_TARGET_STATUSES, "{miner} hash rate is 0 after having hashed (streak {streak}) — miner stalled");
                        return HealthStatus::Unhealthy;
                    }

                    self.has_hashed.store(true, Ordering::Relaxed);
                    self.zero_streak.store(0, Ordering::Relaxed);
                    HealthStatus::Healthy
                }
                Err(e) => {
                    warn!(target: LOG_TARGET_STATUSES, "Failed to get {miner} summary: {e}");
                    let _result = self.summary_broadcast.send(CpuMinerStatus::default());
                    HealthStatus::Unhealthy
                }
            },
            Err(_timeout_error) => {
                warn!(target: LOG_TARGET_STATUSES, "Timeout while getting {miner} summary");
                let _result = self.summary_broadcast.send(CpuMinerStatus::default());
                HealthStatus::Unhealthy
            }
        }
    }
}

#[derive(Deserialize, Debug, Clone)]
pub(crate) struct Summary {
    pub(crate) connection: Connection,
    pub(crate) hashrate: Hashrate,
    #[serde(default)]
    pub(crate) donation: Option<Donation>,
}

#[derive(Deserialize, Debug, Clone)]
pub struct Donation {
    pub(crate) percent: f64,
}

#[derive(Deserialize, Debug, Clone)]
pub struct Connection {
    pub(crate) uptime: u64,
}

#[derive(Deserialize, Debug, Clone)]
pub struct Hashrate {
    pub(crate) total: Vec<Option<f64>>,
}

impl StatusApiMonitor {
    pub async fn status(&self) -> Result<CpuMinerStatus, anyhow::Error> {
        let miner = self.miner;
        let client = reqwest::Client::new();
        let response = match client
            .get(format!("http://127.0.0.1:{}/2/summary", self.http_api_port))
            .header("Authorization", format!("Bearer {}", self.access_token))
            .send()
            .await
        {
            Ok(response) => response,
            Err(e) => {
                warn!(target: LOG_TARGET_STATUSES, "Error in getting response from {miner} status: {e}");
                if e.is_connect() {
                    return Ok(CpuMinerStatus::default());
                }
                return Ok(CpuMinerStatus::default());
            }
        };
        let text = response.text().await?;
        let body: Summary = match serde_json::from_str(&text) {
            Ok(body) => body,
            Err(e) => {
                warn!(target: LOG_TARGET_STATUSES, "Error decoding body from in {miner} status: {e}");
                return Ok(CpuMinerStatus::default());
            }
        };

        info!(target: LOG_TARGET_STATUSES, "{miner} status: {:?}", body);

        // body.hashrate.total is a vector of Option<f64> which elements are:
        // index 0: 10 seconds avarage hashrate
        // index 1: 60 seconds avarage hashrate
        // index 2: 15 minutes avarage hashrate

        let (ten_second_hash_rate, sixty_second_hash_rate, fifteen_minute_hash_rate) = (
            body.hashrate.total.first().and_then(|v| *v),
            body.hashrate.total.get(1).and_then(|v| *v),
            body.hashrate.total.get(2).and_then(|v| *v),
        );
        let avarage_hash_rate = fifteen_minute_hash_rate
            .or(sixty_second_hash_rate)
            .or(ten_second_hash_rate);

        Ok(CpuMinerStatus {
            is_mining: true,
            estimated_earnings: 0,
            hash_rate: avarage_hash_rate.unwrap_or(0.0),
            connection: CpuMinerConnectionStatus {
                is_connected: body.connection.uptime > 0,
            },
            donation_percent: body.donation.map(|donation| donation.percent),
        })
    }
}
