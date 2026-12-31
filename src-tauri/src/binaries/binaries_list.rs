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

use crate::{
    mining::gpu::miners::tariminer::selected_backend,
    utils::platform_utils::{CurrentOperatingSystem, PlatformUtils},
};

pub enum BinaryPlatformAssets {
    LinuxX64,
    WindowsX64,
    MacOSX64,
    MacOSArm64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Binaries {
    Xmrig,
    Xtminer,
    MergeMiningProxy,
    MinotariNode,
    Tor,
    BridgeTapplet,
    LolMiner,
    TariMiner,
    Edgecase,
}
impl Binaries {
    pub fn name(&self) -> &str {
        match self {
            Binaries::Xmrig => "xmrig",
            Binaries::Xtminer => "xtminer",
            Binaries::MergeMiningProxy => "mmproxy",
            Binaries::MinotariNode => "minotari_node",
            Binaries::Tor => "tor",
            Binaries::BridgeTapplet => "bridge",
            Binaries::LolMiner => "lolminer",
            Binaries::TariMiner => "tariminer",
            Binaries::Edgecase => "edgecase",
        }
    }

    pub fn from_name(name: &str) -> Self {
        match name {
            "xmrig" => Binaries::Xmrig,
            "xtminer" => Binaries::Xtminer,
            "mmproxy" => Binaries::MergeMiningProxy,
            "minotari_node" => Binaries::MinotariNode,
            "tor" => Binaries::Tor,
            "bridge" => Binaries::BridgeTapplet,
            "lolminer" => Binaries::LolMiner,
            "tariminer" => Binaries::TariMiner,
            "edgecase" => Binaries::Edgecase,
            _ => panic!("Unknown binary name: {name}"),
        }
    }

    fn append_exe_if_windows(path: &mut PathBuf) -> PathBuf {
        if matches!(
            PlatformUtils::detect_current_os(),
            CurrentOperatingSystem::Windows
        ) {
            path.set_extension("exe");
        }
        path.clone()
    }

    fn platform_slug() -> &'static str {
        match PlatformUtils::detect_current_os() {
            CurrentOperatingSystem::Windows => "windows-x86_64",
            CurrentOperatingSystem::Linux => "linux-x86_64",
            CurrentOperatingSystem::MacOS => {
                if cfg!(target_arch = "aarch64") {
                    "macos-aarch64"
                } else {
                    "macos-x86_64"
                }
            }
        }
    }

    pub fn binary_file_name(self, version: String) -> PathBuf {
        match self {
            Binaries::Xmrig => {
                let file_name = format!("xmrig-{version}");
                Self::append_exe_if_windows(&mut PathBuf::from(file_name).join("xmrig"))
            }
            // The archive's top level directory is named for the target.
            Binaries::Xtminer => {
                let file_name = format!("xtminer-v{version}-{}", Self::platform_slug());
                Self::append_exe_if_windows(&mut PathBuf::from(file_name).join("xtminer"))
            }
            Binaries::MergeMiningProxy => {
                let file_name = "minotari_merge_mining_proxy";
                Self::append_exe_if_windows(&mut PathBuf::from(file_name))
            }
            Binaries::MinotariNode => {
                let file_name = "minotari_node";
                Self::append_exe_if_windows(&mut PathBuf::from(file_name))
            }
            Binaries::Tor => {
                let file_name = "tor";
                Self::append_exe_if_windows(&mut PathBuf::from(file_name))
            }
            Binaries::BridgeTapplet => {
                let file_name = format!("bridge-{version}");
                PathBuf::from(file_name).join("bridge")
            }
            Binaries::LolMiner => {
                let file_name = "lolMiner";
                Self::append_exe_if_windows(&mut PathBuf::from(version).join(file_name))
            }
            // The release archive ships one backend per target GPU architecture, the one that
            // matches the GPU we mine with is published by the TARI.Miner adapter
            Binaries::TariMiner => {
                Self::append_exe_if_windows(&mut selected_backend().relative_binary_path())
            }
            // The archive's top level directory is named for the target, as xtminer's is.
            Binaries::Edgecase => {
                let file_name = format!("edgecase-v{version}-{}", Self::platform_slug());
                Self::append_exe_if_windows(&mut PathBuf::from(file_name).join("edgecase"))
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    pub fn get_binary_platform_name(
        self,
        platform: BinaryPlatformAssets,
        version: String,
        network: String,
        hash: String,
    ) -> String {
        match self {
            Binaries::BridgeTapplet => format!("bridge-v{version}.zip"),
            Binaries::Xmrig => match platform {
                BinaryPlatformAssets::LinuxX64 => {
                    format!("xmrig-{version}-linux-static-x64.tar.gz")
                }
                BinaryPlatformAssets::WindowsX64 => {
                    format!("xmrig-{version}-windows-x64.zip")
                }
                BinaryPlatformAssets::MacOSX64 => {
                    format!("xmrig-{version}-macos-x64.tar.gz")
                }
                BinaryPlatformAssets::MacOSArm64 => {
                    format!("xmrig-{version}-macos-arm64.tar.gz")
                }
            },
            Binaries::Xtminer => match platform {
                BinaryPlatformAssets::LinuxX64 => {
                    format!("xtminer-v{version}-linux-x86_64.tar.gz")
                }
                BinaryPlatformAssets::WindowsX64 => {
                    format!("xtminer-v{version}-windows-x86_64.zip")
                }
                BinaryPlatformAssets::MacOSX64 => {
                    format!("xtminer-v{version}-macos-x86_64.tar.gz")
                }
                BinaryPlatformAssets::MacOSArm64 => {
                    format!("xtminer-v{version}-macos-aarch64.tar.gz")
                }
            },
            Binaries::Tor => match platform {
                BinaryPlatformAssets::LinuxX64 => {
                    format!("tor-expert-bundle-linux-x86_64-{version}.tar.gz")
                }
                BinaryPlatformAssets::WindowsX64 => {
                    format!("tor-expert-bundle-windows-x86_64-{version}.tar.gz")
                }
                BinaryPlatformAssets::MacOSX64 => {
                    format!("tor-expert-bundle-macos-x86_64-{version}.tar.gz")
                }
                BinaryPlatformAssets::MacOSArm64 => {
                    format!("tor-expert-bundle-macos-aarch64-{version}.tar.gz")
                }
            },
            Binaries::MergeMiningProxy => match platform {
                BinaryPlatformAssets::LinuxX64 => {
                    format!("tari_suite-{version}-{network}-{hash}-linux-x86_64.zip")
                }
                BinaryPlatformAssets::WindowsX64 => {
                    format!("tari_suite-{version}-{network}-{hash}-windows-x64.exe.zip")
                }
                BinaryPlatformAssets::MacOSX64 => {
                    format!("tari_suite-{version}-{network}-{hash}-macos-x86_64.zip")
                }
                BinaryPlatformAssets::MacOSArm64 => {
                    format!("tari_suite-{version}-{network}-{hash}-macos-arm64.zip")
                }
            },
            Binaries::MinotariNode => match platform {
                BinaryPlatformAssets::LinuxX64 => {
                    format!("tari_suite-{version}-{network}-{hash}-linux-x86_64.zip")
                }
                BinaryPlatformAssets::WindowsX64 => {
                    format!("tari_suite-{version}-{network}-{hash}-windows-x64.exe.zip")
                }
                BinaryPlatformAssets::MacOSX64 => {
                    format!("tari_suite-{version}-{network}-{hash}-macos-x86_64.zip")
                }
                BinaryPlatformAssets::MacOSArm64 => {
                    format!("tari_suite-{version}-{network}-{hash}-macos-arm64.zip")
                }
            },
            Binaries::TariMiner => match platform {
                BinaryPlatformAssets::LinuxX64 => {
                    format!("TARI.Miner-v{version}-linux.tar.gz")
                }
                BinaryPlatformAssets::WindowsX64 => {
                    format!("TARI.Miner-v{version}-windows.zip")
                }
                _ => "Not available for this platform".to_string(),
            },
            Binaries::Edgecase => match platform {
                BinaryPlatformAssets::LinuxX64 => {
                    format!("edgecase-v{version}-linux-x86_64.tar.gz")
                }
                BinaryPlatformAssets::WindowsX64 => {
                    format!("edgecase-v{version}-windows-x86_64.zip")
                }
                _ => "Not available for this platform".to_string(),
            },
            Binaries::LolMiner => match platform {
                BinaryPlatformAssets::LinuxX64 => {
                    format!("lolMiner_v{version}_Lin64.tar.gz")
                }
                BinaryPlatformAssets::WindowsX64 => {
                    format!("lolMiner_v{version}_Win64.zip")
                }
                _ => "Not available for this platform".to_string(),
            },
        }
    }
}
