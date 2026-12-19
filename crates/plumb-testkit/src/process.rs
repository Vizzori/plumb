//! The daemon binary, started as a separate process for one scenario.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};

pub struct DaemonProcess {
    pub base_url: String,
    pub log_path: std::path::PathBuf,
    child: Child,
}

impl DaemonProcess {
    /// Start `binary` with the deployment configuration and wait for its "listening" line.
    pub async fn start(binary: &Path, config_toml: &str, dir: &Path) -> Result<Self, String> {
        let config_path = dir.join("plumb.toml");
        std::fs::write(&config_path, config_toml).map_err(|e| e.to_string())?;
        let log_path = dir.join("plumbd.stderr.log");
        let log = std::fs::File::create(&log_path).map_err(|e| e.to_string())?;
        let mut child = Command::new(binary)
            .env("PLUMB_CONFIG", &config_path)
            .env_remove("HTTPS_PROXY")
            .env_remove("HTTP_PROXY")
            .env_remove("https_proxy")
            .env_remove("http_proxy")
            .stdout(Stdio::piped())
            .stderr(Stdio::from(log))
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("cannot start {}: {e}", binary.display()))?;
        let stdout = child.stdout.take().ok_or("no stdout")?;
        let mut lines = BufReader::new(stdout).lines();
        let line = tokio::time::timeout(Duration::from_secs(20), lines.next_line())
            .await
            .map_err(|_| {
                format!(
                    "plumbd did not say it was listening within 20s; see {}",
                    log_path.display()
                )
            })?
            .map_err(|e| e.to_string())?
            .ok_or_else(|| {
                let log = std::fs::read_to_string(&log_path).unwrap_or_default();
                format!("plumbd exited before listening: {log}")
            })?;
        let base_url = line
            .strip_prefix("plumb listening on ")
            .ok_or_else(|| format!("unexpected first line from plumbd: {line}"))?
            .to_string();
        // Keep draining stdout so the daemon never blocks on a full pipe.
        tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
        Ok(Self {
            base_url,
            log_path,
            child,
        })
    }

    /// Ask the daemon to stop (SIGTERM), so it exits cleanly and writes its coverage profile;
    /// kill it if it has not exited after five seconds.
    pub async fn stop(&mut self) {
        if let Some(pid) = self.child.id() {
            let _ = Command::new("kill")
                .arg("-TERM")
                .arg(pid.to_string())
                .status()
                .await;
            if tokio::time::timeout(Duration::from_secs(5), self.child.wait())
                .await
                .is_ok()
            {
                return;
            }
        }
        let _ = self.child.kill().await;
    }
}
