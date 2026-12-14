use std::path::PathBuf;
use std::process::Command;

use anyhow::{Context, Result, bail};

/// The two actions the UI takes on a T3 thread.
pub struct T3Bridge {
    environment_id: String,
}

fn t3_userdata_dir() -> PathBuf {
    let home = std::env::var_os("T3CODE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".t3")))
        .unwrap_or_default();
    home.join("userdata")
}

impl T3Bridge {
    pub fn load() -> Result<Self> {
        let path = t3_userdata_dir().join("environment-id");
        let environment_id = std::fs::read_to_string(&path)
            .with_context(|| format!("reading T3 environment id from {}", path.display()))?
            .trim()
            .to_string();
        Ok(Self { environment_id })
    }

    /// The desktop app routes `t3code://threads/<environmentId>/<threadId>` to that thread.
    pub fn open_thread(&self, thread_id: &str) -> Result<()> {
        let url = format!("t3code://threads/{}/{thread_id}", self.environment_id);
        let status = Command::new("open")
            .arg(&url)
            .status()
            .context("running open")?;
        if !status.success() {
            bail!("open {url} exited with {status}");
        }
        Ok(())
    }
}
