//! Управляющий API CLIProxy: включить или выключить учётку.

use std::time::Duration;

use async_trait::async_trait;
use serde_json::json;

/// Включить или выключить учётку в CLIProxy.
#[async_trait]
pub trait Proxy: Send + Sync {
    async fn set_disabled(&self, id: &str, disabled: bool) -> anyhow::Result<()>;
}

/// `PATCH /v0/management/auth-files/status` с ключом `CLIPROXY_MANAGEMENT_KEY`.
pub struct HttpProxy {
    pub http: reqwest::Client,
    pub base_url: String,
    pub key: String,
}

#[async_trait]
impl Proxy for HttpProxy {
    async fn set_disabled(&self, id: &str, disabled: bool) -> anyhow::Result<()> {
        let res = self
            .http
            .patch(format!("{}/v0/management/auth-files/status", self.base_url))
            .bearer_auth(&self.key)
            .json(&json!({ "name": id, "disabled": disabled }))
            .timeout(Duration::from_secs(10))
            .send()
            .await?;
        let status = res.status();
        if !status.is_success() {
            let body = res.text().await.unwrap_or_default();
            anyhow::bail!("CLIProxy ответил {}: {}", status.as_u16(), body.chars().take(200).collect::<String>());
        }
        Ok(())
    }
}
