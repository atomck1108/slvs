//! Привязка телефона: коды, токены устройств, отзыв — порт `devices.ts`.
//! На диске (`DATA_DIR/devices.json`) хранится только SHA-256 токена.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::bail;
use base64::Engine;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::types::{DeviceInfo, PairingInfo};
use crate::util::{iso_from_millis, iso_now, now_millis, read_json, write_json_private};

pub const DEVICE_COOKIE: &str = "desk_device";
const CODE_TTL_MS: i64 = 10 * 60_000;
const MAX_ATTEMPTS: u32 = 10;
/// Без похожих символов (0/O, 1/I/l): код иногда вводят руками.
const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredDevice {
    id: String,
    label: String,
    token_hash: String,
    created_at: String,
    last_seen: Option<String>,
    last_ip: Option<String>,
}

impl StoredDevice {
    fn public(&self) -> DeviceInfo {
        DeviceInfo {
            id: self.id.clone(),
            label: self.label.clone(),
            created_at: self.created_at.clone(),
            last_seen: self.last_seen.clone(),
            last_ip: self.last_ip.clone(),
        }
    }
}

struct Pending {
    code: String,
    expires_at: i64,
    attempts: u32,
}

struct Inner {
    devices: Vec<StoredDevice>,
    pending: Option<Pending>,
    last_save_at: i64,
}

pub struct Devices {
    file: PathBuf,
    inner: Mutex<Inner>,
}

pub fn sha256_hex(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}

/// Сравнение без утечки по времени.
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

impl Devices {
    pub fn load(data_dir: &Path) -> Devices {
        let file = data_dir.join("devices.json");
        let devices = read_json(&file).unwrap_or_default();
        Devices { file, inner: Mutex::new(Inner { devices, pending: None, last_save_at: 0 }) }
    }

    fn save(&self, inner: &Inner) {
        if let Err(e) = write_json_private(&self.file, &inner.devices) {
            tracing::warn!("devices.json: {e}");
        }
    }

    /// Новый код привязки; предыдущий перестаёт действовать.
    pub fn create_pair_code(&self) -> (String, String) {
        self.create_pair_code_at(now_millis())
    }

    pub fn create_pair_code_at(&self, now: i64) -> (String, String) {
        let mut bytes = [0u8; 10];
        rand::thread_rng().fill_bytes(&mut bytes);
        let code: String = bytes.iter().map(|b| ALPHABET[*b as usize % ALPHABET.len()] as char).collect();
        let expires_at = now + CODE_TTL_MS;
        self.inner.lock().unwrap().pending = Some(Pending { code: code.clone(), expires_at, attempts: 0 });
        (code, iso_from_millis(expires_at))
    }

    pub fn pair_code_active(&self) -> Option<PairingInfo> {
        self.pair_code_active_at(now_millis())
    }

    pub fn pair_code_active_at(&self, now: i64) -> Option<PairingInfo> {
        let inner = self.inner.lock().unwrap();
        let p = inner.pending.as_ref().filter(|p| p.expires_at >= now)?;
        Some(PairingInfo { expires_at: iso_from_millis(p.expires_at) })
    }

    /// Обменивает код на токен устройства. Код одноразовый; после 10 неверных попыток сгорает.
    pub fn redeem(&self, code: &str, label: &str, ip: Option<&str>) -> anyhow::Result<(DeviceInfo, String)> {
        self.redeem_at(code, label, ip, now_millis())
    }

    pub fn redeem_at(&self, code: &str, label: &str, ip: Option<&str>, now: i64) -> anyhow::Result<(DeviceInfo, String)> {
        let mut inner = self.inner.lock().unwrap();
        let Some(pending) = inner.pending.as_mut().filter(|p| p.expires_at >= now) else {
            inner.pending = None;
            bail!("Код привязки недействителен или истёк: создайте новый на ПК");
        };
        pending.attempts += 1;
        if !ct_eq(code.trim().to_uppercase().as_bytes(), pending.code.to_uppercase().as_bytes()) {
            if pending.attempts >= MAX_ATTEMPTS {
                inner.pending = None;
            }
            bail!("Неверный код привязки");
        }
        inner.pending = None;
        let mut raw = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut raw);
        let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw);
        let now_iso = iso_now();
        let label: String = label.trim().chars().take(80).collect();
        let stored = StoredDevice {
            id: uuid::Uuid::new_v4().to_string(),
            label: if label.is_empty() { "Телефон".into() } else { label },
            token_hash: sha256_hex(&token),
            created_at: now_iso.clone(),
            last_seen: Some(now_iso),
            last_ip: ip.map(String::from),
        };
        let info = stored.public();
        inner.devices.push(stored);
        self.save(&inner);
        Ok((info, token))
    }

    /// Устройство по токену из cookie; обновляет «последний вход» (на диск не чаще раза в минуту).
    pub fn by_token(&self, token: Option<&str>, ip: Option<&str>) -> Option<DeviceInfo> {
        let token = token.filter(|t| !t.is_empty())?;
        let hash = sha256_hex(token);
        let mut inner = self.inner.lock().unwrap();
        let found = inner.devices.iter_mut().find(|d| ct_eq(d.token_hash.as_bytes(), hash.as_bytes()))?;
        found.last_seen = Some(iso_now());
        found.last_ip = ip.map(String::from);
        let info = found.public();
        let now = now_millis();
        if now - inner.last_save_at > 60_000 {
            inner.last_save_at = now;
            self.save(&inner);
        }
        Some(info)
    }

    pub fn list(&self) -> Vec<DeviceInfo> {
        self.inner.lock().unwrap().devices.iter().map(StoredDevice::public).collect()
    }

    pub fn revoke(&self, id: &str) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let before = inner.devices.len();
        inner.devices.retain(|d| d.id != id);
        if inner.devices.len() == before {
            return false;
        }
        self.save(&inner);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_hashing_is_sha256_hex() {
        assert_eq!(sha256_hex("abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert!(ct_eq(b"ab", b"ab") && !ct_eq(b"ab", b"ac") && !ct_eq(b"a", b"ab"));
    }

    #[test]
    fn pairing_flow_and_expiry() {
        let tmp = tempfile::tempdir().unwrap();
        let d = Devices::load(tmp.path());
        let (code, _) = d.create_pair_code_at(1_000);
        assert!(d.pair_code_active_at(1_000 + CODE_TTL_MS).is_some());
        assert!(d.pair_code_active_at(1_001 + CODE_TTL_MS).is_none());
        // Истёк — сгорает.
        assert!(d.redeem_at(&code, "x", None, 2_000 + CODE_TTL_MS).is_err());
        assert!(d.redeem_at(&code, "x", None, 2_000).is_err());

        let (code, _) = d.create_pair_code_at(now_millis());
        let (info, token) = d.redeem(&code.to_lowercase(), "  Pixel  ", Some("192.168.1.2")).unwrap();
        assert_eq!(info.label, "Pixel");
        // Код одноразовый.
        assert!(d.redeem(&code, "x", None).is_err());
        assert_eq!(d.by_token(Some(&token), Some("10.0.0.1")).unwrap().last_ip.as_deref(), Some("10.0.0.1"));
        assert!(d.by_token(Some("nope"), None).is_none());
        // На диске — только хэш.
        let disk = std::fs::read_to_string(tmp.path().join("devices.json")).unwrap();
        assert!(!disk.contains(&token) && disk.contains(&sha256_hex(&token)));
        assert!(Devices::load(tmp.path()).by_token(Some(&token), None).is_some());
        assert!(d.revoke(&info.id));
        assert!(d.by_token(Some(&token), None).is_none());
    }

    #[test]
    fn code_burns_after_ten_wrong_attempts() {
        let tmp = tempfile::tempdir().unwrap();
        let d = Devices::load(tmp.path());
        let (code, _) = d.create_pair_code_at(now_millis());
        for _ in 0..10 {
            assert!(d.redeem("WRONGCODE1", "", None).is_err());
        }
        assert!(d.redeem(&code, "", None).is_err());
        assert!(d.pair_code_active().is_none());
    }
}
