//! Server-side session keepalive. One authenticated GET to
//! `music.youtube.com/verify_session` refreshes the session-state timer
//! that otherwise lets YouTube tear the session down after roughly
//! ten minutes of activity. The response rotates `SIDCC` /
//! `__Secure-1PSIDCC` / `__Secure-3PSIDCC`; those new values are
//! merged back into the jar so the next tick echoes them.

use std::collections::BTreeMap;
use std::time::SystemTime;

use super::clients::ORIGIN_YOUTUBE_MUSIC;
use super::innertube;

/// Hit `/verify_session` and merge any rotated cookies back into the
/// jar. Returns the updated jar if anything changed, `None` if not. A
/// transport or auth failure surfaces as `Err`; cookie-by-cookie
/// invalidation (tombstones) is reflected by a shrunk jar.
pub async fn tick(cookies: &str) -> Result<Option<String>, String> {
    // OAuth sessions carry no cookie jar to keep warm — the Bearer token is
    // refreshed separately from `yt_oauth_refresh_token`. Nothing to do.
    if cookies.starts_with(super::oauth::OAUTH_PREFIX) {
        return Ok(None);
    }
    let auth = innertube::sapisid_hash(cookies, ORIGIN_YOUTUBE_MUSIC)
        .ok_or_else(|| "SAPISID missing — cannot build SAPISIDHASH".to_string())?;

    let resp = super::innertube::http_client()
        .clone()
        .get(format!("{ORIGIN_YOUTUBE_MUSIC}/verify_session"))
        .header("User-Agent", super::clients::WEB_REMIX.user_agent)
        .header("Accept", "*/*")
        .header("Origin", ORIGIN_YOUTUBE_MUSIC)
        .header("Referer", format!("{ORIGIN_YOUTUBE_MUSIC}/"))
        .header("X-Origin", ORIGIN_YOUTUBE_MUSIC)
        .header("Cookie", cookies)
        .header("Authorization", auth)
        .send()
        .await
        .map_err(|e| format!("verify_session HTTP: {e}"))?;

    if !resp.status().is_success() {
        return Err(format!("verify_session HTTP {}", resp.status()));
    }

    let mut jar = parse_jar(cookies);
    let mut changed = false;
    let now = SystemTime::now();
    for raw in resp.headers().get_all(reqwest::header::SET_COOKIE) {
        let Ok(s) = raw.to_str() else { continue };
        let Some((name, value, expired)) = parse_set_cookie(s, now) else {
            continue;
        };
        // NEVER remove cookies. Earlier this honoured tombstones and deleted
        // entries — but YouTube routinely tombstones-then-reissues cookies
        // (e.g. SIDCC) within one response, and a dropped auth cookie
        // (SAPISID/SID/__Secure-*PSID) silently kills the whole session a few
        // minutes after sign-in. We only add new cookies and refresh the
        // value of existing ones; a stale leftover is harmless and gets
        // overwritten on the next rotation.
        if expired {
            continue;
        }
        if jar.get(&name).map(String::as_str) != Some(value.as_str()) {
            jar.insert(name, value);
            changed = true;
        }
    }
    Ok(changed.then(|| serialize_jar(&jar)))
}

fn parse_jar(header: &str) -> BTreeMap<String, String> {
    header
        .split(';')
        .filter_map(|p| {
            let (k, v) = p.trim().split_once('=')?;
            Some((k.to_string(), v.to_string()))
        })
        .collect()
}

fn serialize_jar(jar: &BTreeMap<String, String>) -> String {
    jar.iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("; ")
}

/// Returns `(name, value, is_tombstone)` for one Set-Cookie line. A
/// cookie is a tombstone if `Expires=` parses to a past instant — YT
/// uses that pattern to delete cookies it considers invalid.
fn parse_set_cookie(raw: &str, now: SystemTime) -> Option<(String, String, bool)> {
    let mut parts = raw.split(';');
    let (name, value) = parts.next()?.trim().split_once('=')?;
    let mut expired = false;
    for attr in parts {
        let attr = attr.trim();
        let Some((attr_name, attr_value)) = attr.split_once('=') else {
            continue;
        };
        // Attribute names are case-insensitive. `Max-Age<=0` is the other
        // standard way (besides a past `Expires`) to delete a cookie.
        if attr_name.trim().eq_ignore_ascii_case("expires") {
            if let Ok(t) = httpdate::parse_http_date(attr_value.trim())
                && t < now
            {
                expired = true;
            }
        } else if attr_name.trim().eq_ignore_ascii_case("max-age")
            && attr_value.trim().parse::<i64>().is_ok_and(|n| n <= 0)
        {
            expired = true;
        }
    }
    let (name, value) = (name.trim(), value.trim());
    // An empty value is a deletion marker, and a value that is not plain
    // visible ASCII would make every later `Cookie:` header invalid.
    if name.is_empty()
        || value.is_empty()
        || !value.bytes().all(|b| (0x20..0x7f).contains(&b))
        || !name.bytes().all(|b| (0x21..0x7f).contains(&b))
    {
        expired = true;
    }
    Some((name.to_string(), value.to_string(), expired))
}
