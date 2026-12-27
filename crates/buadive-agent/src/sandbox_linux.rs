// Linux stub — Win32 sandbox window not available. Same API as Windows so callers compile.
use crate::harness::AgentHarness;
use anyhow::{anyhow, Result};
use buadive_core::AppConfig;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SandboxState {
    #[serde(default)]
    pub hwnd: isize,
    pub query_text: String,
    pub submitted_text: String,
    pub turbo_enabled: bool,
    pub counter: i32,
    pub status_label: String,
}

pub struct SandboxHandle {
    pub hwnd: isize,
}

impl SandboxHandle {
    pub fn spawn() -> Result<Self> {
        anyhow::bail!("Sandbox Win32 window not supported on Linux; use --mode live")
    }
    pub fn state(&self) -> SandboxState {
        SandboxState::default()
    }
    pub fn close(self) {}
}

impl Drop for SandboxHandle {
    fn drop(&mut self) {}
}

pub fn run_sandbox_window_process(_state_file: &Path) -> Result<()> {
    anyhow::bail!("run_sandbox_window_process not supported on Linux")
}

pub enum TestMode { Sandbox, Live }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestCaseResult {
    pub name: String,
    pub mode: TestMode,
    pub passed: bool,
    pub steps: usize,
    pub duration_ms: u64,
    pub details: String,
    pub run_id: Option<String>,
}

pub async fn run_sandbox_deterministic_tests(_harness: &AgentHarness, _cfg: &AppConfig) -> Vec<TestCaseResult> {
    vec![TestCaseResult { name: "Sandbox Window Spawn".into(), mode: TestMode::Sandbox, passed: false, steps: 0, duration_ms: 0, details: "Sandbox not supported on Linux".into(), run_id: None }]
}

pub async fn run_test_case(_harness: &AgentHarness, _cfg: &AppConfig, name: impl Into<String>, _goal: impl Into<String>, mode: TestMode) -> TestCaseResult {
    let name = name.into();
    TestCaseResult { name, mode, passed: false, steps: 0, duration_ms: 0, details: "Sandbox not supported on Linux; use Live".into(), run_id: None }
}
