use super::*;

// ---------- сеть ----------

/// Адрес не из интернета: loopback, частные сети, link-local, CGNAT (Tailscale), multicast.
fn private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_loopback() || v4.is_private() || v4.is_link_local() || v4.is_unspecified() || v4.is_multicast() || v4.is_broadcast() || (o[0] == 100 && (64..128).contains(&o[1])) || o[0] == 0
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return private_ip(IpAddr::V4(v4));
            }
            let seg = v6.segments()[0];
            v6.is_loopback() || v6.is_unspecified() || v6.is_multicast() || (seg & 0xfe00) == 0xfc00 || (seg & 0xffc0) == 0xfe80
        }
    }
}

/// `fetch_url` не ходит на локальные и внутренние адреса (API панели, роутер, Tailscale).
/// Имя, которое не резолвится здесь (прокси резолвит сам), пропускается: запрос всё равно уйдёт наружу.
pub(super) async fn check_public(u: &url::Url) -> anyhow::Result<()> {
    if !matches!(u.scheme(), "http" | "https") {
        bail!("Только http и https, а не {}", u.scheme());
    }
    let host = u.host_str().ok_or_else(|| anyhow!("В адресе нет хоста"))?;
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let lower = bare.to_ascii_lowercase();
    if lower == "localhost" || lower.ends_with(".localhost") || lower.ends_with(".local") || lower.ends_with(".internal") || lower.ends_with(".ts.net") {
        bail!("Локальные и внутренние адреса fetch_url не открывает ({host})");
    }
    if let Ok(ip) = bare.parse::<IpAddr>() {
        if private_ip(ip) {
            bail!("Локальные и внутренние адреса fetch_url не открывает ({host})");
        }
        return Ok(());
    }
    let port = u.port_or_known_default().unwrap_or(443);
    if let Ok(Ok(addrs)) = tokio::time::timeout(Duration::from_secs(3), tokio::net::lookup_host((bare, port))).await {
        for a in addrs {
            if private_ip(a.ip()) {
                bail!("{host} указывает на внутренний адрес {}: fetch_url его не открывает", a.ip());
            }
        }
    }
    Ok(())
}
