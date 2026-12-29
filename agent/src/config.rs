use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Context;
use serde::Deserialize;

use crate::view::{Block, Role};

/// This node's file, `/etc/holdline/holdline.toml`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// This node's name in the cluster.
    pub name: String,
    pub role: Role,
    /// Its address in the network between the nodes.
    pub at: Ipv4Addr,
    /// An ingress node's card to the outside.
    pub card: Option<String>,
    /// The cluster's API, as `vx login --api` takes it.
    pub api: String,
    /// A file with a key of the API's.
    pub api_key: PathBuf,
    /// A file with 32 bytes, in hex, that every agent has alike.
    pub shared_key: PathBuf,
    /// The addresses to give out: machines ask for one of them by label.
    pub addresses: Vec<Block>,
    /// Where a machine goes under the worker's address as before, never
    /// under its own: private networks, which would not know the way back.
    #[serde(default = "private")]
    pub beside: Vec<Block>,
    #[serde(default = "gone_after_ms")]
    pub gone_after_ms: u64,
    #[serde(default = "back_after_ms")]
    pub back_after_ms: u64,
}

fn private() -> Vec<Block> {
    [
        "10.0.0.0/8",
        "172.16.0.0/12",
        "192.168.0.0/16",
        "100.64.0.0/10",
    ]
    .iter()
    .filter_map(|block| block.parse().ok())
    .collect()
}

const fn gone_after_ms() -> u64 {
    500
}

const fn back_after_ms() -> u64 {
    3_000
}

/// How often each agent says that it lives.
pub const BEAT: Duration = Duration::from_millis(100);

impl Config {
    pub fn read(path: &Path) -> anyhow::Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("{} is not read", path.display()))?;
        let config: Self =
            toml::from_str(&text).with_context(|| format!("{} is not right", path.display()))?;
        anyhow::ensure!(
            config.role == Role::Worker || config.card.is_some(),
            "an ingress node needs `card`, its card to the outside"
        );
        anyhow::ensure!(
            config.gone_after() >= BEAT * 3,
            "gone_after_ms is at least {}: a node is not gone for one lost beat",
            (BEAT * 3).as_millis()
        );
        Ok(config)
    }

    pub const fn gone_after(&self) -> Duration {
        Duration::from_millis(self.gone_after_ms)
    }

    pub const fn back_after(&self) -> Duration {
        Duration::from_millis(self.back_after_ms)
    }

    pub fn shared_key(&self) -> anyhow::Result<[u8; 32]> {
        let text = std::fs::read_to_string(&self.shared_key)
            .with_context(|| format!("{} is not read", self.shared_key.display()))?;
        let hash = blake3::Hash::from_hex(text.trim())
            .with_context(|| format!("{} is not 32 bytes in hex", self.shared_key.display()))?;
        Ok(*hash.as_bytes())
    }

    pub fn api_key(&self) -> anyhow::Result<String> {
        let text = std::fs::read_to_string(&self.api_key)
            .with_context(|| format!("{} is not read", self.api_key.display()))?;
        Ok(text.trim().to_owned())
    }
}
