//! Web Push (VAPID): подписки и рассылка — порт `push.ts`. Ключи в `DATA_DIR/push.json` в том же
//! формате, что у node `web-push` (`publicKey`/`privateKey`, base64url), подписки — в
//! `DATA_DIR/push-subscriptions.json`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use anyhow::bail;
use base64::Engine;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use web_push::{ContentEncoding, SubscriptionInfo, Urgency, VapidSignatureBuilder, WebPushMessageBuilder};

use crate::util::{read_json, write_json_private};
use crate::types::PushMessage;
use crate::util::{iso_now, now_millis};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct VapidKeys {
    pub public_key: String,
    pub private_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredSub {
    device_id: String,
    /// Подписка браузера как есть (`PushSubscription.toJSON()`).
    subscription: Value,
    created_at: String,
}

fn b64url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// Новая пара ключей P-256: закрытый — 32 байта, открытый — несжатая точка (65 байт).
pub fn generate_vapid_keys() -> VapidKeys {
    loop {
        let mut raw = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut raw);
        let Ok(secret) = p256::SecretKey::from_slice(&raw) else { continue };
        let public = secret.public_key();
        let point = p256::elliptic_curve::sec1::ToEncodedPoint::to_encoded_point(&public, false);
        return VapidKeys { public_key: b64url(point.as_bytes()), private_key: b64url(&raw) };
    }
}

fn sub_info(v: &Value) -> Option<SubscriptionInfo> {
    let endpoint = v.get("endpoint")?.as_str()?;
    let keys = v.get("keys")?;
    let p256dh = keys.get("p256dh")?.as_str()?;
    let auth = keys.get("auth")?.as_str()?;
    if endpoint.is_empty() || p256dh.is_empty() || auth.is_empty() {
        return None;
    }
    Some(SubscriptionInfo::new(endpoint, p256dh, auth))
}

fn endpoint_of(v: &Value) -> &str {
    v.get("endpoint").and_then(Value::as_str).unwrap_or("")
}

/// Итог рассылки (`{ sent, failed }`).
#[derive(Debug, Clone, Serialize)]
pub struct NotifyResult {
    pub sent: usize,
    pub failed: Vec<String>,
}

pub struct Push {
    keys: VapidKeys,
    subs_file: PathBuf,
    subs: Mutex<Vec<StoredSub>>,
    last_sent: Mutex<HashMap<String, i64>>,
    http: reqwest::Client,
}

const THROTTLE_MS: i64 = 60_000;

enum SendError {
    Gone,
    Other(String),
}

impl Push {
    pub fn load(data_dir: &Path) -> Push {
        let keys_file = data_dir.join("push.json");
        let keys = read_json::<VapidKeys>(&keys_file).unwrap_or_else(|| {
            let k = generate_vapid_keys();
            if let Err(e) = write_json_private(&keys_file, &k) {
                tracing::warn!("push.json: {e}");
            }
            k
        });
        let subs_file = data_dir.join("push-subscriptions.json");
        let subs = read_json(&subs_file).unwrap_or_default();
        Push {
            keys,
            subs_file,
            subs: Mutex::new(subs),
            last_sent: Mutex::new(HashMap::new()),
            http: reqwest::Client::new(),
        }
    }

    pub fn public_key(&self) -> &str {
        &self.keys.public_key
    }

    fn save(&self, subs: &[StoredSub]) {
        if let Err(e) = write_json_private(&self.subs_file, &subs) {
            tracing::warn!("push-subscriptions.json: {e}");
        }
    }

    pub fn subscribe(&self, device_id: &str, subscription: Value) -> anyhow::Result<()> {
        if sub_info(&subscription).is_none() {
            bail!("Некорректная подписка");
        }
        let endpoint = endpoint_of(&subscription).to_string();
        let mut subs = self.subs.lock().unwrap();
        subs.retain(|s| endpoint_of(&s.subscription) != endpoint);
        subs.push(StoredSub { device_id: device_id.to_string(), subscription, created_at: iso_now() });
        self.save(&subs);
        Ok(())
    }

    pub fn unsubscribe(&self, endpoint: &str) {
        let mut subs = self.subs.lock().unwrap();
        subs.retain(|s| endpoint_of(&s.subscription) != endpoint);
        self.save(&subs);
    }

    /// Отозванное устройство больше не получает уведомлений.
    pub fn drop_device(&self, device_id: &str) {
        let mut subs = self.subs.lock().unwrap();
        subs.retain(|s| s.device_id != device_id);
        self.save(&subs);
    }

    pub fn subscription_count(&self) -> usize {
        self.subs.lock().unwrap().len()
    }

    async fn send_one(&self, sub: &Value, payload: &[u8]) -> Result<(), SendError> {
        let info = sub_info(sub).ok_or_else(|| SendError::Other("Некорректная подписка".into()))?;
        let request = (|| -> Result<_, web_push::WebPushError> {
            let mut sig = VapidSignatureBuilder::from_base64(&self.keys.private_key, &info)?;
            sig.add_claim("sub", "mailto:slvs@localhost");
            let mut builder = WebPushMessageBuilder::new(&info);
            builder.set_payload(ContentEncoding::Aes128Gcm, payload);
            builder.set_ttl(3600);
            builder.set_urgency(Urgency::High);
            builder.set_vapid_signature(sig.build()?);
            Ok(web_push::request_builder::build_request::<Vec<u8>>(builder.build()?))
        })()
        .map_err(|e| SendError::Other(e.to_string()))?;
        let mut req = self.http.post(request.uri().to_string()).timeout(Duration::from_secs(30));
        for (name, value) in request.headers() {
            req = req.header(name.as_str(), value.as_bytes());
        }
        let res = req.body(request.into_body()).send().await.map_err(|e| SendError::Other(e.to_string()))?;
        let status = res.status().as_u16();
        // 404/410 — подписка умерла (приложение удалили, уведомления выключили).
        if status == 404 || status == 410 {
            return Err(SendError::Gone);
        }
        if !res.status().is_success() {
            let body = res.text().await.unwrap_or_default();
            return Err(SendError::Other(format!("Received unexpected response code {status}: {body}")));
        }
        Ok(())
    }

    /// Рассылает уведомление всем подпискам (или одного устройства); то же самое — не чаще раза в минуту.
    pub async fn notify(&self, message: &PushMessage, device_id: Option<&str>, force: bool) -> NotifyResult {
        if !force {
            let mut last = self.last_sent.lock().unwrap();
            let now = now_millis();
            if now - last.get(&message.tag).copied().unwrap_or(0) < THROTTLE_MS {
                return NotifyResult { sent: 0, failed: vec![] };
            }
            last.insert(message.tag.clone(), now);
        }
        let payload = serde_json::to_vec(message).unwrap_or_default();
        self.send_payload(&payload, device_id).await
    }

    /// Любой JSON (уведомления «Ждут решения»: кнопки, закрытие) — всем подпискам, без троттлинга.
    pub async fn send_json(&self, payload: &Value, device_id: Option<&str>) -> NotifyResult {
        let payload = serde_json::to_vec(payload).unwrap_or_default();
        self.send_payload(&payload, device_id).await
    }

    async fn send_payload(&self, payload: &[u8], device_id: Option<&str>) -> NotifyResult {
        let targets: Vec<Value> = self
            .subs
            .lock()
            .unwrap()
            .iter()
            .filter(|s| device_id.is_none_or(|d| s.device_id == d))
            .map(|s| s.subscription.clone())
            .collect();
        let results = futures::future::join_all(targets.iter().map(|s| self.send_one(s, payload))).await;
        let mut sent = 0;
        let mut failed = Vec::new();
        let mut gone = Vec::new();
        for (sub, r) in targets.iter().zip(results) {
            match r {
                Ok(()) => sent += 1,
                Err(SendError::Gone) => gone.push(endpoint_of(sub).to_string()),
                Err(SendError::Other(e)) => failed.push(e),
            }
        }
        if !gone.is_empty() {
            let mut subs = self.subs.lock().unwrap();
            subs.retain(|s| !gone.iter().any(|g| g == endpoint_of(&s.subscription)));
            self.save(&subs);
        }
        NotifyResult { sent, failed }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_roundtrip_and_compatible() {
        let tmp = tempfile::tempdir().unwrap();
        let p = Push::load(tmp.path());
        let k = p.public_key().to_string();
        let pubkey = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(&k).unwrap();
        assert_eq!(pubkey.len(), 65);
        assert_eq!(pubkey[0], 4);
        // Ключи переживают перезапуск; формат — как у node web-push.
        let disk: Value = serde_json::from_str(&std::fs::read_to_string(tmp.path().join("push.json")).unwrap()).unwrap();
        assert!(disk["publicKey"].is_string() && disk["privateKey"].is_string());
        assert_eq!(Push::load(tmp.path()).public_key(), k);
        // Закрытый ключ принимает web-push.
        let info = SubscriptionInfo::new("https://e/x", &k, "AAAAAAAAAAAAAAAAAAAAAA");
        assert!(VapidSignatureBuilder::from_base64(&p.keys.private_key, &info).is_ok());
    }

    #[test]
    fn subscriptions() {
        let tmp = tempfile::tempdir().unwrap();
        let p = Push::load(tmp.path());
        assert!(p.subscribe("d", serde_json::json!({"endpoint": "x"})).is_err());
        let sub = serde_json::json!({"endpoint": "https://e/1", "keys": {"p256dh": "a", "auth": "b"}});
        p.subscribe("d", sub.clone()).unwrap();
        p.subscribe("d", sub).unwrap();
        assert_eq!(p.subscription_count(), 1);
        p.drop_device("d");
        assert_eq!(p.subscription_count(), 0);
    }
}
