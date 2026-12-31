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

use serde::{Deserialize, Serialize};

/// Universe's own cap on what a CPU miner may donate, in percent. The miners accept more; the dial
/// never offers it.
pub const MAX_DONATION_PERCENT: u8 = 5;
/// The donation percentage when the user has never touched the dial.
pub const DEFAULT_DONATION_PERCENT: u8 = 1;

#[derive(Eq, Hash, PartialEq, Clone, Deserialize, Serialize, Debug, Default)]
pub enum CpuMinerType {
    /// The RandomX miner that ships with Universe: <https://github.com/xmrig/xmrig>
    #[default]
    Xmrig,
    /// xtminer: <https://github.com/PotR3288/xtminer>
    Xtminer,
}

impl CpuMinerType {
    /// Resolves a miner type from its persisted name.
    /// Unknown names return `None` so callers can fall back to the default instead of failing, as
    /// [`GpuMinerType::from_name`](crate::mining::gpu::consts::GpuMinerType::from_name) does.
    pub fn from_name(name: &str) -> Option<CpuMinerType> {
        match name {
            "Xmrig" => Some(CpuMinerType::Xmrig),
            "Xtminer" => Some(CpuMinerType::Xtminer),
            _ => None,
        }
    }
}

impl CpuMinerType {
    /// Whether this miner places its threads across Windows processor groups.
    ///
    /// `std::thread::available_parallelism` stops at the first group (64 threads), so only a miner
    /// that spans groups can use the whole machine — and only such a miner may be asked for more.
    pub fn spans_processor_groups(&self) -> bool {
        matches!(self, CpuMinerType::Xtminer)
    }
}

impl std::fmt::Display for CpuMinerType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            CpuMinerType::Xmrig => "Xmrig",
            CpuMinerType::Xtminer => "Xtminer",
        };
        write!(f, "{s}")
    }
}

/// The trade-off between footprint and hashrate the user asked for.
///
/// Universe decides the thread count and this profile; the miner's adapter decides which of its
/// own switches expresses them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CpuMiningProfile {
    /// A small thread count in the miner's low-footprint layout.
    Eco,
    /// The full dataset, all requested threads.
    #[default]
    Fast,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_are_the_existing_behaviour() {
        assert_eq!(CpuMinerType::default(), CpuMinerType::Xmrig);
        assert_eq!(CpuMiningProfile::default(), CpuMiningProfile::Fast);
    }
}
