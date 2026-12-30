mod install;
mod release;

use anyhow::{Result, ensure};
pub(crate) use install::{recover, restart};
use release::Source;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Mutex, time::Duration};
use tokio::sync::mpsc;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const BINARY: &str = concat!(env!("CARGO_PKG_NAME"), "-linux-x86_64");

pub async fn cli(action: &str) -> Result<()> {
    if matches!(action, "--version" | "version") {
        println!("{VERSION}");
        return Ok(());
    }
    ensure!(release::repository().is_some(), "未指定发布仓库");
    let source = Source::new().map_err(|_| anyhow::anyhow!("不支持更新或无法初始化更新客户端"))?;
    let latest = source
        .latest()
        .await
        .map_err(|_| anyhow::anyhow!("检查更新失败"))?;
    println!("当前版本 {VERSION}，最新稳定版 {}", latest.version);
    if !latest.newer()? {
        println!("无需更新");
    } else if action == "update" {
        let bytes = source
            .download(&latest)
            .await
            .map_err(|_| anyhow::anyhow!("下载或校验失败"))?;
        install::install(bytes, &latest.version.to_string())
            .await
            .map_err(|_| anyhow::anyhow!("安装失败，请检查安装目录、权限和发布包"))?;
        println!("更新完成，请重新启动正在运行的服务");
    } else {
        println!("可运行 update 安装");
    }
    Ok(())
}

#[derive(Default, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Off,
    Check,
    Manual,
    Auto,
}

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Idle,
    Unavailable,
    Checking,
    Current,
    Available,
    Installing,
    CheckFailed,
    InstallFailed,
}

struct Status {
    phase: Phase,
    latest: Option<String>,
    checked_at: Option<i64>,
}

pub enum Request {
    Check,
    Install(String),
}

pub struct Manager {
    mode: Mode,
    state: Mutex<Status>,
    sender: mpsc::Sender<Request>,
}

impl Manager {
    pub fn new(mode: Mode, shared: bool, recovered: bool) -> (Self, mpsc::Receiver<Request>) {
        let mode = match mode {
            Mode::Off => Mode::Off,
            _ if shared => Mode::Check,
            Mode::Auto if recovered => Mode::Manual,
            other => other,
        };
        let (sender, receiver) = mpsc::channel(1);
        let available = cfg!(all(target_os = "linux", target_arch = "x86_64"))
            && release::repository().is_some();
        let state = Mutex::new(Status {
            phase: if available {
                Phase::Idle
            } else {
                Phase::Unavailable
            },
            latest: None,
            checked_at: None,
        });
        (
            Self {
                mode,
                state,
                sender,
            },
            receiver,
        )
    }

    pub fn status(&self) -> Value {
        let state = self.state.lock().unwrap();
        json!({
            "mode": self.mode, "phase": state.phase, "current": VERSION,
            "latest": state.latest, "checked_at": state.checked_at,
        })
    }

    // Only the administrator dispatch branch can enqueue work. No URL or path
    // comes from the client; a confirmation is bound to the displayed version.
    pub fn request(&self, install: Option<&str>) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        ensure!(
            self.mode != Mode::Off && state.phase != Phase::Unavailable,
            "更新未启用或不可用"
        );
        ensure!(
            !matches!(state.phase, Phase::Installing | Phase::Checking),
            "更新任务进行中"
        );
        let (request, phase) = if let Some(version) = install {
            ensure!(
                self.mode == Mode::Manual
                    && state.phase == Phase::Available
                    && state.latest.as_deref() == Some(version),
                "请先检查更新并确认版本"
            );
            (Request::Install(version.to_owned()), Phase::Installing)
        } else {
            (Request::Check, Phase::Checking)
        };
        self.sender
            .try_send(request)
            .map_err(|_| anyhow::anyhow!("更新任务不可用"))?;
        state.phase = phase;
        Ok(())
    }

    async fn check(&self, request: Request) -> Result<Option<PathBuf>> {
        let source = Source::new()?;
        let latest = source.latest().await?;
        let version = latest.version.to_string();
        {
            let mut state = self.state.lock().unwrap();
            state.latest = Some(version.clone());
            state.checked_at = Some(crate::now());
            if !latest.newer()? {
                state.phase = Phase::Current;
                return Ok(None);
            }
            let install = match request {
                Request::Check => self.mode == Mode::Auto,
                Request::Install(expected) => self.mode == Mode::Manual && expected == version,
            };
            if !install {
                state.phase = Phase::Available;
                return Ok(None);
            }
            state.phase = Phase::Installing;
        }
        let bytes = source.download(&latest).await?;
        Ok(Some(install::install(bytes, &version).await?))
    }

    pub async fn monitor(&self, mut requests: mpsc::Receiver<Request>) -> PathBuf {
        if self.mode == Mode::Off || self.state.lock().unwrap().phase == Phase::Unavailable {
            return std::future::pending().await;
        }
        let mut wait = Duration::from_secs(60);
        loop {
            let request = match tokio::time::timeout(wait, requests.recv()).await {
                Ok(Some(request)) => request,
                Ok(None) => return std::future::pending().await,
                Err(_) => {
                    let mut state = self.state.lock().unwrap();
                    if matches!(state.phase, Phase::Checking | Phase::Installing) {
                        continue;
                    }
                    state.phase = Phase::Checking;
                    Request::Check
                }
            };
            wait = Duration::from_secs(24 * 60 * 60);
            match self.check(request).await {
                Ok(Some(path)) => return path,
                Ok(None) => {}
                Err(_) => {
                    let mut state = self.state.lock().unwrap();
                    state.phase = if state.phase == Phase::Installing {
                        Phase::InstallFailed
                    } else {
                        Phase::CheckFailed
                    };
                    eprintln!("更新检查或安装失败，保留当前版本");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt_in_only_and_never_automatically_replace_shared_nodes() {
        assert!(matches!(crate::Config::default().update_mode, Mode::Off));
        let (disabled, _rx) = Manager::new(Mode::Off, false, false);
        assert!(disabled.request(None).is_err());
        for mode in [Mode::Manual, Mode::Auto] {
            let (manager, _rx) = Manager::new(mode, true, false);
            assert!(manager.mode == Mode::Check);
            manager.state.lock().unwrap().phase = Phase::Available;
            assert!(manager.request(Some(VERSION)).is_err());
        }
        assert!(Manager::new(Mode::Auto, false, true).0.mode == Mode::Manual);
    }

    #[test]
    fn confirmation_requires_the_displayed_version_and_serializes_requests() {
        let (manager, mut rx) = Manager::new(Mode::Manual, false, false);
        {
            let mut state = manager.state.lock().unwrap();
            state.phase = Phase::Available;
            state.latest = Some(VERSION.to_owned());
        }
        assert!(manager.request(Some("")).is_err());
        assert!(manager.request(Some(VERSION)).is_ok());
        assert!(manager.request(None).is_err());
        assert!(matches!(rx.try_recv(),Ok(Request::Install(v)) if v == VERSION));
        assert!(rx.try_recv().is_err());
    }
}
