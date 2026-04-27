use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub secret_key: Option<String>,
    #[serde(default = "default_relays")]
    pub relays: Vec<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            secret_key: None,
            relays: default_relays(),
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct ReadStateFile {
    #[serde(default)]
    read_event_ids: Vec<String>,
}

pub struct Storage {
    config_path: PathBuf,
    read_state_path: PathBuf,
}

impl Storage {
    pub fn load() -> Result<(Self, AppConfig, HashSet<String>)> {
        let root = dirs::config_dir()
            .context("missing config directory")?
            .join("koe");
        let config_path = root.join("config.json");
        let read_state_path = root.join("read-state.json");

        if !root.exists() {
            fs::create_dir_all(&root)?;
        }

        let config = read_json(&config_path)?.unwrap_or_default();
        let read_state: ReadStateFile = read_json(&read_state_path)?.unwrap_or_default();
        let storage = Self {
            config_path,
            read_state_path,
        };

        Ok((
            storage,
            config,
            read_state.read_event_ids.into_iter().collect(),
        ))
    }

    pub fn save_config(&self, config: &AppConfig) -> Result<()> {
        write_private_json(&self.config_path, config)
    }

    pub fn save_read_ids(&self, read_ids: &HashSet<String>) -> Result<()> {
        let mut ids: Vec<String> = read_ids.iter().cloned().collect();
        ids.sort_unstable();
        if ids.len() > 5_000 {
            ids = ids.split_off(ids.len() - 5_000);
        }
        write_private_json(
            &self.read_state_path,
            &ReadStateFile {
                read_event_ids: ids,
            },
        )
    }
}

fn default_relays() -> Vec<String> {
    vec![
        String::from("wss://relay.damus.io"),
        String::from("wss://nos.lol"),
        String::from("wss://relay.primal.net"),
    ]
}

fn read_json<T>(path: &Path) -> Result<Option<T>>
where
    T: for<'de> Deserialize<'de>,
{
    if !path.exists() {
        return Ok(None);
    }

    let bytes = fs::read(path)?;
    Ok(Some(serde_json::from_slice(&bytes)?))
}

fn write_private_json<T>(path: &Path, value: &T) -> Result<()>
where
    T: Serialize,
{
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let bytes = serde_json::to_vec_pretty(value)?;

    #[cfg(unix)]
    {
        use std::fs::OpenOptions;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

        let mut file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(path)?;
        file.write_all(&bytes)?;
        file.write_all(b"\n")?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }

    #[cfg(not(unix))]
    {
        fs::write(path, bytes)?;
    }

    Ok(())
}
