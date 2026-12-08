//! Which background services belong to the active profile, and who owns a
//! running one.
//!
//! The YouTube background services (cookie refresh loops, keepalive, PoToken
//! minter) and the long-running fetches that outlive a screen all act on "the
//! active profile". A profile switch swaps the whole [`AppConfig`] under them,
//! so a task that started for profile A must not finish by writing into
//! profile B. Two pieces make that checkable:
//!
//! * a process-wide **profile epoch**, bumped by every switch
//!   ([`bump_epoch`]), readable from anywhere including `spawn_forever` tasks;
//! * [`ServiceOwner`], the `(epoch, server id)` a task was started under.
//!
//! Everything here is pure (the epoch counter aside) so it is unit-tested
//! without a UI.

use crate::{AppConfig, MusicService};
use std::sync::atomic::{AtomicU64, Ordering};

static PROFILE_EPOCH: AtomicU64 = AtomicU64::new(0);

/// The current profile epoch: how many switches have happened this run.
pub fn current_epoch() -> u64 {
    PROFILE_EPOCH.load(Ordering::SeqCst)
}

/// Record that the active profile changed; returns the new epoch.
pub fn bump_epoch() -> u64 {
    PROFILE_EPOCH.fetch_add(1, Ordering::SeqCst) + 1
}

/// Is `epoch` still the live one? A background task captures the epoch before
/// its first `.await` and asks this before every write into profile state.
pub fn epoch_is_current(epoch: u64) -> bool {
    current_epoch() == epoch
}

/// The identity a background service runs under: the profile epoch plus the
/// id of the server it was started for (a profile can hold several servers
/// and the user can change the active one without switching profiles).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceOwner {
    epoch: u64,
    server_id: Option<String>,
}

impl ServiceOwner {
    /// The owner for `config` at the given epoch.
    pub fn at(epoch: u64, config: &AppConfig) -> Self {
        Self {
            epoch,
            server_id: config.server.as_ref().and_then(|s| s.id.clone()),
        }
    }

    /// The owner for `config` right now.
    pub fn capture(config: &AppConfig) -> Self {
        Self::at(current_epoch(), config)
    }

    /// Does `config` (the live one) still belong to the profile and server
    /// this owner was captured for?
    pub fn still_owns(&self, config: &AppConfig) -> bool {
        *self == Self::capture(config)
    }

    /// Same check against an explicit epoch (tests, or a caller that already
    /// holds the epoch).
    pub fn still_owns_at(&self, epoch: u64, config: &AppConfig) -> bool {
        *self == Self::at(epoch, config)
    }
}

/// Which YouTube background services the active profile needs. Mirrors the
/// start conditions of the effects in `kopuz/src/main.rs`, so "should this run"
/// is decided in one tested place and a profile without a YouTube server runs
/// none of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct YtServices {
    /// PoToken minter. Anonymous by design (see `pot_minter*.rs`), so it is not
    /// tied to an account, only to "a YouTube server is active".
    pub pot_minter: bool,
    /// Desktop: re-read the cookies from a signed-in browser every 15 minutes.
    pub auto_refresh: bool,
    /// OAuth access token minted from the profile's refresh token.
    pub oauth_refresh: bool,
    /// Desktop: headless CDP refresh of a browser-login server.
    pub browser_refresh: bool,
    /// Android: adopt the cookie jar the offscreen `YtRefresh` WebView rotates.
    pub android_cookie_refresh: bool,
}

impl YtServices {
    /// The services `config` (one profile's runtime state) asks for.
    pub fn for_config(config: &AppConfig) -> Self {
        let Some(server) = config
            .server
            .as_ref()
            .filter(|s| s.service == MusicService::YtMusic)
        else {
            return Self::default();
        };
        let has_token = server
            .access_token
            .as_deref()
            .is_some_and(|t| !t.is_empty());
        Self {
            pot_minter: true,
            auto_refresh: config.yt_auto_refresh,
            oauth_refresh: !config.yt_oauth_refresh_token.is_empty(),
            browser_refresh: !server.yt_manual && server.yt_browser.is_some(),
            android_cookie_refresh: !server.yt_anonymous && has_token,
        }
    }

    /// Nothing to run (no YouTube server in this profile).
    pub fn is_idle(&self) -> bool {
        *self == Self::default()
    }
}

/// May a cookie jar that was just pulled from outside (browser, Android
/// WebView jar) replace the stored session of the profile whose server has
/// `stored_user_id`? Not when both name an account and they differ: the jar
/// then belongs to another profile's account (the browser is signed in as
/// someone else, or Android's process-wide jar still holds the previous
/// profile's login). When either side cannot say, the legacy behaviour holds.
pub fn jar_matches_profile_account(
    stored_user_id: Option<&str>,
    fresh_user_id: Option<&str>,
) -> bool {
    match (stored_user_id, fresh_user_id) {
        (Some(stored), Some(fresh)) if stored.starts_with("yt-") && fresh.starts_with("yt-") => {
            stored == fresh
        }
        _ => true,
    }
}

/// What to put back into Android's process-wide WebView cookie jar when it was
/// found to hold another profile's login: the profile's own stored cookie
/// header, or `None` (= just empty the jar, the next sign-in starts clean) when
/// the profile has none that could carry a session (empty, an `oauth:` token, or
/// without the two auth cookies the refresh WebView looks for).
pub fn restorable_jar(stored_token: Option<&str>) -> Option<&str> {
    let token = stored_token?.trim();
    let usable = !token.is_empty()
        && !token.starts_with("oauth:")
        && token.contains("__Secure-3PSID")
        && token.contains("__Secure-3PAPISID");
    usable.then_some(token)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MusicServer;

    fn yt_config(id: Option<&str>) -> AppConfig {
        let mut server = MusicServer::new_with_service(
            "yt".into(),
            "https://music.youtube.com".into(),
            MusicService::YtMusic,
        );
        server.id = id.map(str::to_string);
        server.access_token = Some("SAPISID=x".into());
        AppConfig {
            server: Some(server),
            ..AppConfig::default()
        }
    }

    #[test]
    fn epoch_only_moves_forward_and_old_values_go_stale() {
        let before = current_epoch();
        let after = bump_epoch();
        assert!(after > before);
        assert!(epoch_is_current(current_epoch()));
        assert!(!epoch_is_current(before));
    }

    #[test]
    fn owner_survives_unrelated_config_changes() {
        let cfg = yt_config(Some("s1"));
        let owner = ServiceOwner::at(3, &cfg);
        let mut rotated = cfg.clone();
        rotated.server.as_mut().unwrap().access_token = Some("SAPISID=rotated".into());
        assert!(owner.still_owns_at(3, &rotated));
    }

    #[test]
    fn owner_is_lost_on_profile_switch_even_with_the_same_server_id() {
        let cfg = yt_config(Some("s1"));
        let owner = ServiceOwner::at(3, &cfg);
        assert!(!owner.still_owns_at(4, &cfg));
    }

    #[test]
    fn owner_is_lost_when_the_server_changes_inside_one_profile() {
        let owner = ServiceOwner::at(3, &yt_config(Some("s1")));
        assert!(!owner.still_owns_at(3, &yt_config(Some("s2"))));
        assert!(!owner.still_owns_at(3, &AppConfig::default()));
    }

    #[test]
    fn profile_without_a_youtube_server_runs_nothing() {
        assert!(YtServices::for_config(&AppConfig::default()).is_idle());
        let mut jelly = yt_config(Some("s1"));
        jelly.server.as_mut().unwrap().service = MusicService::Jellyfin;
        jelly.yt_auto_refresh = true;
        jelly.yt_oauth_refresh_token = "tok".into();
        assert!(YtServices::for_config(&jelly).is_idle());
    }

    #[test]
    fn youtube_profile_gets_the_services_its_settings_ask_for() {
        let mut cfg = yt_config(Some("s1"));
        let plain = YtServices::for_config(&cfg);
        assert!(plain.pot_minter);
        assert!(!plain.auto_refresh && !plain.oauth_refresh && !plain.browser_refresh);
        assert!(plain.android_cookie_refresh);

        cfg.yt_auto_refresh = true;
        cfg.yt_oauth_refresh_token = "refresh".into();
        let full = YtServices::for_config(&cfg);
        assert!(full.auto_refresh && full.oauth_refresh);

        cfg.server.as_mut().unwrap().yt_browser = Some(crate::Browser::Chrome);
        assert!(YtServices::for_config(&cfg).browser_refresh);
        cfg.server.as_mut().unwrap().yt_manual = true;
        assert!(!YtServices::for_config(&cfg).browser_refresh);
    }

    #[test]
    fn anonymous_or_tokenless_session_has_no_cookie_refresh() {
        let mut cfg = yt_config(Some("s1"));
        cfg.server.as_mut().unwrap().yt_anonymous = true;
        assert!(!YtServices::for_config(&cfg).android_cookie_refresh);
        cfg.server.as_mut().unwrap().yt_anonymous = false;
        cfg.server.as_mut().unwrap().access_token = Some(String::new());
        assert!(!YtServices::for_config(&cfg).android_cookie_refresh);
        assert!(YtServices::for_config(&cfg).pot_minter);
    }

    #[test]
    fn a_jar_of_another_account_is_not_adopted() {
        assert!(jar_matches_profile_account(Some("yt-aaa"), Some("yt-aaa")));
        assert!(!jar_matches_profile_account(Some("yt-aaa"), Some("yt-bbb")));
        // Cannot tell: keep the old behaviour.
        assert!(jar_matches_profile_account(Some("me"), Some("yt-bbb")));
        assert!(jar_matches_profile_account(None, Some("yt-bbb")));
        assert!(jar_matches_profile_account(Some("yt-aaa"), None));
    }

    #[test]
    fn restorable_jar_needs_a_cookie_session() {
        let jar = " __Secure-3PSID=a; __Secure-3PAPISID=b ";
        assert_eq!(
            restorable_jar(Some(jar)),
            Some("__Secure-3PSID=a; __Secure-3PAPISID=b")
        );
        assert_eq!(restorable_jar(None), None);
        assert_eq!(restorable_jar(Some("  ")), None);
        assert_eq!(restorable_jar(Some("oauth:abc")), None);
        assert_eq!(restorable_jar(Some("SAPISID=x; SID=y")), None);
        assert_eq!(restorable_jar(Some("__Secure-3PSID=a")), None);
    }
}
