//! Premium-tier memo for the stream resolver, persisted across app restarts.
//!
//! Learning an account's tier costs a full decipher (player_js + WEB_REMIX +
//! JS solve, ~2 s), so the verdict is kept on disk and the resolver only
//! re-checks it in the background once it is stale.
//!
//! Keys are the ids from `derive_user_id` (`yt-` + a truncated SHA-1 of the
//! SAPISID cookie): already a one-way digest, never the cookie itself.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// A non-Premium verdict is trusted this long (an upgrade is then noticed by a
/// background probe, never by a blocking resolve).
pub const NON_PREMIUM_TTL_SECS: u64 = 24 * 3600;
/// A Premium verdict is trusted this long.
pub const PREMIUM_TTL_SECS: u64 = 7 * 24 * 3600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    Premium,
    NonPremium,
    /// Never learned, or the verdict expired.
    Unknown,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TierEntry {
    pub premium: bool,
    pub at_unix: u64,
}

/// Pure ordering decision: only an account KNOWN to be Premium pays for the
/// decipher before VISIONOS (774 quality). Everyone else gets the fast path.
pub fn decipher_first(tier: Tier) -> bool {
    tier == Tier::Premium
}

/// Whether a background probe should learn the tier after a fast resolve.
pub fn needs_probe(tier: Tier) -> bool {
    tier == Tier::Unknown
}

pub fn verdict(entry: Option<&TierEntry>, now_unix: u64) -> Tier {
    let Some(e) = entry else {
        return Tier::Unknown;
    };
    let ttl = if e.premium {
        PREMIUM_TTL_SECS
    } else {
        NON_PREMIUM_TTL_SECS
    };
    if now_unix.saturating_sub(e.at_unix) < ttl {
        if e.premium {
            Tier::Premium
        } else {
            Tier::NonPremium
        }
    } else {
        Tier::Unknown
    }
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Read the memo file. Missing/corrupt file -> empty map. Expired entries are
/// dropped. Absurd timestamps (far in the future) are rejected.
pub fn load_from(path: &Path, now: u64) -> HashMap<String, TierEntry> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return HashMap::new();
    };
    let Ok(map) = serde_json::from_str::<HashMap<String, TierEntry>>(&text) else {
        tracing::debug!(
            "[yt-tier] ignoring unreadable tier cache {}",
            path.display()
        );
        return HashMap::new();
    };
    map.into_iter()
        .filter(|(_, e)| e.at_unix <= now + 3600 && verdict(Some(e), now) != Tier::Unknown)
        .collect()
}

/// Atomic write (tmp + rename) so a crash never leaves half a file.
pub fn save_to(path: &Path, map: &HashMap<String, TierEntry>) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    let body = serde_json::to_string(map).map_err(std::io::Error::other)?;
    std::fs::write(&tmp, body)?;
    std::fs::rename(&tmp, path)
}

#[derive(Default)]
struct State {
    map: HashMap<String, TierEntry>,
    loaded: bool,
}

static PATH: OnceLock<PathBuf> = OnceLock::new();
static STATE: OnceLock<Mutex<State>> = OnceLock::new();

fn state() -> &'static Mutex<State> {
    STATE.get_or_init(|| Mutex::new(State::default()))
}

/// Where the tier memo lives on disk. The app calls this once at startup;
/// while it is unset nothing is read or written.
pub fn set_tier_cache_path(path: PathBuf) {
    let _ = PATH.set(path);
}

fn ensure_loaded(s: &mut State) {
    if s.loaded {
        return;
    }
    if let Some(p) = PATH.get() {
        s.map = load_from(p, now_unix());
        s.loaded = true;
    }
}

/// Load the persisted memo now (no-op if already loaded or no path set).
pub fn preload() {
    if let Ok(mut s) = state().lock() {
        ensure_loaded(&mut s);
    }
}

pub fn tier_of(user_id: &str) -> Tier {
    let Ok(mut s) = state().lock() else {
        return Tier::Unknown;
    };
    ensure_loaded(&mut s);
    verdict(s.map.get(user_id), now_unix())
}

pub fn remember_tier(user_id: &str, premium: bool) {
    let Ok(mut s) = state().lock() else { return };
    ensure_loaded(&mut s);
    let at_unix = now_unix();
    s.map
        .insert(user_id.to_string(), TierEntry { premium, at_unix });
    if let Some(p) = PATH.get()
        && let Err(e) = save_to(p, &s.map) {
            tracing::debug!("[yt-tier] could not persist tier cache: {e}");
        }
}

static PROBING: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// Held while a background tier probe runs for one uid.
pub struct ProbeGuard(String);

impl Drop for ProbeGuard {
    fn drop(&mut self) {
        if let Ok(mut g) = PROBING.lock()
            && let Some(set) = g.as_mut() {
                set.remove(&self.0);
            }
    }
}

/// After a failed probe (solver error, bot-check, watch page down) the tier
/// stays unknown, which would re-probe on every following resolve — a watch
/// page + WEB_REMIX + JS solve per track, the traffic pattern that invites
/// bot-checks. Back off instead.
const PROBE_FAIL_BACKOFF: std::time::Duration = std::time::Duration::from_secs(10 * 60);
static PROBE_FAILED_AT: Mutex<Option<HashMap<String, std::time::Instant>>> = Mutex::new(None);

/// Record that the probe for `user_id` failed; suppresses probes for a while.
pub fn note_probe_failed(user_id: &str) {
    if let Ok(mut g) = PROBE_FAILED_AT.lock() {
        g.get_or_insert_with(HashMap::new)
            .insert(user_id.to_string(), std::time::Instant::now());
    }
}

fn probe_backing_off(user_id: &str) -> bool {
    PROBE_FAILED_AT
        .lock()
        .ok()
        .and_then(|g| g.as_ref().and_then(|m| m.get(user_id).copied()))
        .is_some_and(|at| at.elapsed() < PROBE_FAIL_BACKOFF)
}

/// `Some(guard)` for the first caller per uid, `None` while a probe is
/// already running (parallel resolves never start more than one) or a recent
/// probe failed.
pub fn try_begin_probe(user_id: &str) -> Option<ProbeGuard> {
    if probe_backing_off(user_id) {
        return None;
    }
    let mut g = PROBING.lock().ok()?;
    let set = g.get_or_insert_with(HashSet::new);
    set.insert(user_id.to_string())
        .then(|| ProbeGuard(user_id.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(premium: bool, at_unix: u64) -> TierEntry {
        TierEntry { premium, at_unix }
    }

    #[test]
    fn failed_probe_backs_off() {
        let uid = "yt-test-backoff";
        assert!(try_begin_probe(uid).is_some());
        note_probe_failed(uid);
        assert!(try_begin_probe(uid).is_none());
    }

    #[test]
    fn only_known_premium_deciphers_first() {
        assert!(decipher_first(Tier::Premium));
        assert!(!decipher_first(Tier::NonPremium));
        assert!(!decipher_first(Tier::Unknown));
        assert!(needs_probe(Tier::Unknown));
        assert!(!needs_probe(Tier::NonPremium));
        assert!(!needs_probe(Tier::Premium));
    }

    #[test]
    fn verdicts_expire_per_tier() {
        let now = 10_000_000;
        assert_eq!(verdict(None, now), Tier::Unknown);
        let fresh_free = entry(false, now - NON_PREMIUM_TTL_SECS + 1);
        let stale_free = entry(false, now - NON_PREMIUM_TTL_SECS);
        assert_eq!(verdict(Some(&fresh_free), now), Tier::NonPremium);
        assert_eq!(verdict(Some(&stale_free), now), Tier::Unknown);
        // Premium outlives the free TTL but not its own.
        let prem = entry(true, now - NON_PREMIUM_TTL_SECS - 1);
        assert_eq!(verdict(Some(&prem), now), Tier::Premium);
        let old_prem = entry(true, now - PREMIUM_TTL_SECS);
        assert_eq!(verdict(Some(&old_prem), now), Tier::Unknown);
    }

    #[test]
    fn persistence_round_trip_drops_expired_and_bogus() {
        let dir = std::env::temp_dir().join(format!("kopuz-tier-{}", now_unix()));
        let path = dir.join("nested").join("tier.json");
        let now = 50_000_000;
        let mut map = HashMap::new();
        map.insert("yt-a".to_string(), entry(true, now - 10));
        map.insert("yt-b".to_string(), entry(false, now - 20));
        map.insert(
            "yt-old".to_string(),
            entry(false, now - NON_PREMIUM_TTL_SECS - 5),
        );
        map.insert("yt-future".to_string(), entry(true, now + 999_999));
        save_to(&path, &map).expect("save");
        let loaded = load_from(&path, now);
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded["yt-a"], entry(true, now - 10));
        assert_eq!(loaded["yt-b"], entry(false, now - 20));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_or_corrupt_file_loads_empty() {
        let dir = std::env::temp_dir().join(format!("kopuz-tier-bad-{}", now_unix()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        assert!(load_from(&dir.join("none.json"), 1).is_empty());
        let bad = dir.join("bad.json");
        std::fs::write(&bad, "{not json").expect("write");
        assert!(load_from(&bad, 1).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn probe_is_deduplicated_per_uid_until_guard_drops() {
        let first = try_begin_probe("yt-probe-test").expect("first caller wins");
        assert!(try_begin_probe("yt-probe-test").is_none());
        assert!(try_begin_probe("yt-other-probe").is_some());
        drop(first);
        assert!(try_begin_probe("yt-probe-test").is_some());
    }
}
