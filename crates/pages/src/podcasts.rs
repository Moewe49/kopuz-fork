//! Podcasts overview (SP-U1): the grid of subscriptions, "add by feed URL", OPML
//! import/export and a manual "refresh all".
//!
//! Feed data is hostile input. Everything shown here is already plain text (the parser
//! strips markup), and it is only ever rendered as text nodes — never as HTML.
//! The data lives in `hooks::use_spoken::SpokenStore` (context); the network side is
//! `server::podcast`.

use std::collections::HashSet;

use components::toast::ToastState;
use config::podcast::{Episode, EpisodeProgress, Subscription};
use config::spoken::SpokenProgress;
use dioxus::prelude::*;
use hooks::use_spoken::SpokenStore;
use kopuz_route::Route;
use reader::podcast::opml::{OpmlFeed, opml_feed_of, parse_opml, write_opml};
use reader::podcast::state::{progress_key, unplayed_count};
use reader::podcast::{FeedError, feed_id};
use server::podcast::{FetchError, RefreshOutcome, SubscribeError};

/// `<title>` of exported OPML documents.
const OPML_TITLE: &str = "Kopuz podcasts";

// ============================================================================
// Pure helpers (unit tested below)
// ============================================================================

/// Fluent key of the message shown for a failed "add podcast".
pub fn subscribe_error_key(error: &SubscribeError) -> &'static str {
    match error {
        SubscribeError::InvalidUrl(_) | SubscribeError::Fetch(FetchError::InvalidUrl(_)) => {
            "podcast-error-invalid-url"
        }
        SubscribeError::Fetch(FetchError::TooLarge) | SubscribeError::Feed(FeedError::TooLarge) => {
            "podcast-error-too-large"
        }
        SubscribeError::Fetch(_) | SubscribeError::UnexpectedNotModified => "podcast-error-fetch",
        SubscribeError::Feed(_) => "podcast-error-not-a-feed",
    }
}

/// Subscriptions an OPML import adds: one stub per feed that is neither subscribed
/// yet nor listed twice (the stub is filled by the refresh that follows). Returns
/// `(stubs, skipped)`.
pub fn plan_import(
    feeds: &[OpmlFeed],
    known_ids: &HashSet<String>,
    now: u64,
) -> (Vec<Subscription>, usize) {
    let mut seen: HashSet<String> = known_ids.clone();
    let mut stubs = Vec::new();
    let mut skipped = 0;
    for feed in feeds {
        let id = feed_id(&feed.xml_url);
        if !seen.insert(id.clone()) {
            skipped += 1;
            continue;
        }
        stubs.push(Subscription {
            id,
            feed_url: feed.xml_url.clone(),
            title: feed.title.clone(),
            link: feed.html_url.clone(),
            added_at: now,
            ..Default::default()
        });
    }
    (stubs, skipped)
}

/// The OPML document for the given subscriptions.
pub fn export_opml_text(subs: &[Subscription]) -> String {
    let feeds: Vec<OpmlFeed> = subs.iter().map(opml_feed_of).collect();
    write_opml(OPML_TITLE, &feeds)
}

/// Episodes that must survive the per-feed limit while refreshing: downloaded or
/// already started/finished ones.
pub fn protected_episode_ids(
    feed_id: &str,
    episodes: &[Episode],
    progress: &SpokenProgress,
) -> HashSet<String> {
    episodes
        .iter()
        .filter(|ep| {
            progress
                .episodes
                .get(&progress_key(feed_id, &ep.id))
                .is_some_and(is_touched)
        })
        .map(|ep| ep.id.clone())
        .collect()
}

fn is_touched(progress: &EpisodeProgress) -> bool {
    progress.download.is_some() || progress.played || progress.position_secs > 0
}

// ============================================================================
// Shared actions (also used by the show page)
// ============================================================================

/// What the long-running actions of this page are doing. Global so it survives leaving
/// the page (the work continues in the background).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Busy {
    #[default]
    Idle,
    Refreshing {
        done: usize,
        total: usize,
    },
    Importing {
        done: usize,
        total: usize,
    },
}

pub static BUSY: GlobalSignal<Busy> = Signal::global(|| Busy::Idle);

/// Refreshes one subscription and stores the result. `Err` carries the failure text
/// (the subscription's failure counter is updated either way).
pub async fn refresh_subscription(
    store: SpokenStore,
    client: &reqwest::Client,
    feed_id: &str,
) -> Result<(), String> {
    let Some(sub) = store.subscription(feed_id) else {
        return Err("not subscribed".into());
    };
    let existing: Vec<Episode> = store
        .episodes
        .peek()
        .get(feed_id)
        .cloned()
        .unwrap_or_default();
    let protected = protected_episode_ids(feed_id, &existing, &store.progress.peek());
    let outcome = server::podcast::refresh_feed(
        client,
        &sub,
        &existing,
        &protected,
        &store.settings(),
        config::plays::now_secs(),
    )
    .await;

    let (subscription, episodes, result) = match outcome {
        RefreshOutcome::Updated {
            subscription,
            episodes,
            ..
        } => (subscription, Some(episodes), Ok(())),
        RefreshOutcome::NotModified { subscription } => (subscription, None, Ok(())),
        RefreshOutcome::Failed {
            subscription,
            error,
        } => (subscription, None, Err(error)),
    };
    // The user may have unsubscribed while the request was running.
    if store.subscription(feed_id).is_none() {
        return result;
    }
    // Merge onto the state of NOW: the user may have changed settings or chapters were
    // stored while the request was running.
    store.update_subscriptions(|subs| {
        if let Some(slot) = subs.iter_mut().find(|s| s.id == subscription.id) {
            *slot = reader::podcast::merge::merge_refreshed_subscription(slot, &subscription);
        }
    });
    if let Some(episodes) = episodes {
        let current: Vec<Episode> = store
            .episodes
            .peek()
            .get(feed_id)
            .cloned()
            .unwrap_or_default();
        store.set_episodes(
            feed_id,
            reader::podcast::merge::merge_refreshed_episodes(&current, episodes),
        );
    }
    result
}

fn refresh_all(store: SpokenStore, toast: Option<ToastState>) {
    if *BUSY.peek() != Busy::Idle {
        return;
    }
    let ids: Vec<String> = store
        .subscriptions
        .peek()
        .iter()
        .map(|s| s.id.clone())
        .collect();
    if ids.is_empty() {
        return;
    }
    *BUSY.write() = Busy::Refreshing {
        done: 0,
        total: ids.len(),
    };
    dioxus::core::spawn_forever(async move {
        let failed = refresh_many(store, &ids, |done, total| {
            *BUSY.write() = Busy::Refreshing { done, total };
        })
        .await;
        *BUSY.write() = Busy::Idle;
        if let Some(toast) = toast {
            toast.show(match failed {
                0 => i18n::t("podcasts-refresh-done"),
                n => i18n::t_with("podcasts-refresh-failed", &[("count", n.to_string())]),
            });
        }
    });
}

/// Refreshes `ids` one after the other; returns how many failed. `progress(done, total)`
/// is called after each feed.
async fn refresh_many(
    store: SpokenStore,
    ids: &[String],
    progress: impl Fn(usize, usize),
) -> usize {
    let Ok(client) = server::podcast::build_client() else {
        return ids.len();
    };
    let mut failed = 0;
    for (i, id) in ids.iter().enumerate() {
        if refresh_subscription(store, &client, id).await.is_err() {
            failed += 1;
        }
        progress(i + 1, ids.len());
    }
    failed
}

// ---- file dialogs (desktop only) --------------------------------------------

#[cfg(all(
    not(target_arch = "wasm32"),
    not(target_os = "android"),
    not(target_os = "ios")
))]
const HAS_FILE_DIALOG: bool = true;
#[cfg(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))]
const HAS_FILE_DIALOG: bool = false;

/// The bytes of the OPML file the user picked; `None` = cancelled or too large.
#[cfg(all(
    not(target_arch = "wasm32"),
    not(target_os = "android"),
    not(target_os = "ios")
))]
async fn pick_opml_file() -> Option<Result<Vec<u8>, ()>> {
    let file = rfd::AsyncFileDialog::new()
        .add_filter("OPML", &["opml", "xml"])
        .pick_file()
        .await?;
    // Check the size before reading: the parser would reject it, but not before it is in memory.
    let too_large = std::fs::metadata(file.path())
        .map(|m| m.len() > reader::podcast::opml::MAX_OPML_BYTES as u64)
        .unwrap_or(false);
    if too_large {
        return Some(Err(()));
    }
    Some(Ok(file.read().await))
}

#[cfg(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))]
async fn pick_opml_file() -> Option<Result<Vec<u8>, ()>> {
    None
}

/// Lets the user choose a target and writes `content` there. `None` = cancelled.
#[cfg(all(
    not(target_arch = "wasm32"),
    not(target_os = "android"),
    not(target_os = "ios")
))]
async fn save_opml_file(content: String) -> Option<Result<(), ()>> {
    let file = rfd::AsyncFileDialog::new()
        .add_filter("OPML", &["opml"])
        .set_file_name("kopuz-podcasts.opml")
        .save_file()
        .await?;
    Some(file.write(content.as_bytes()).await.map_err(|e| {
        tracing::warn!("podcast OPML export failed: {e}");
    }))
}

#[cfg(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))]
async fn save_opml_file(_content: String) -> Option<Result<(), ()>> {
    None
}

fn import_opml(store: SpokenStore, toast: Option<ToastState>) {
    if *BUSY.peek() != Busy::Idle {
        return;
    }
    dioxus::core::spawn_forever(async move {
        let say = |msg: String| {
            if let Some(toast) = toast {
                toast.show(msg);
            }
        };
        let Some(picked) = pick_opml_file().await else {
            return;
        };
        let feeds = match picked
            .map_err(|_| ())
            .and_then(|bytes| parse_opml(&bytes).map_err(|_| ()))
        {
            Ok(feeds) => feeds,
            Err(()) => return say(i18n::t("podcasts-import-error")),
        };
        let known: HashSet<String> = store
            .subscriptions
            .peek()
            .iter()
            .map(|s| s.id.clone())
            .collect();
        let (stubs, skipped) = plan_import(&feeds, &known, config::plays::now_secs());
        let ids: Vec<String> = stubs.iter().map(|s| s.id.clone()).collect();
        let added = ids.len();
        if added > 0 {
            store.update_subscriptions(|subs| subs.extend(stubs));
        }
        say(i18n::t_with(
            "podcasts-import-result",
            &[
                ("added", added.to_string()),
                ("skipped", skipped.to_string()),
            ],
        ));
        if ids.is_empty() {
            return;
        }
        *BUSY.write() = Busy::Importing {
            done: 0,
            total: ids.len(),
        };
        refresh_many(store, &ids, |done, total| {
            *BUSY.write() = Busy::Importing { done, total };
        })
        .await;
        *BUSY.write() = Busy::Idle;
    });
}

fn export_opml(store: SpokenStore, toast: Option<ToastState>) {
    let subs = store.subscriptions.peek().clone();
    if subs.is_empty() {
        return;
    }
    let count = subs.len();
    dioxus::core::spawn_forever(async move {
        let Some(result) = save_opml_file(export_opml_text(&subs)).await else {
            return;
        };
        if let Some(toast) = toast {
            toast.show(match result {
                Ok(()) => i18n::t_with("podcasts-export-done", &[("count", count.to_string())]),
                Err(()) => i18n::t("podcasts-export-error"),
            });
        }
    });
}

// ============================================================================
// Page
// ============================================================================

const ICON_BUTTON: &str = "text-sm text-indigo-300 hover:text-indigo-200 hover:bg-white/10 \
    disabled:opacity-40 disabled:hover:bg-transparent transition-colors px-3 py-1.5 \
    rounded-full flex items-center gap-2";

#[component]
pub fn PodcastsPage(
    config: Signal<config::AppConfig>,
    mut selected_podcast_id: Signal<Option<String>>,
    mut current_route: Signal<Route>,
) -> Element {
    let store = use_context::<SpokenStore>();
    let toast = try_consume_context::<ToastState>();
    let is_modern = config.read().ui_style == config::UiStyle::Modern;

    let mut url = use_signal(String::new);
    let mut adding = use_signal(|| false);
    let mut add_error = use_signal(|| None::<&'static str>);

    let busy = *BUSY.read();
    let loaded = *store.loaded.read();
    let subs: Vec<Subscription> = store.subscriptions.read().clone();
    let has_subs = !subs.is_empty();

    let mut add = move || {
        let input = url.peek().trim().to_string();
        if input.is_empty() || *adding.peek() {
            return;
        }
        if !*store.loaded.peek() {
            add_error.set(Some("podcasts-not-ready"));
            return;
        }
        adding.set(true);
        add_error.set(None);
        spawn(async move {
            let outcome = match server::podcast::build_client() {
                Ok(client) => server::podcast::subscribe(
                    &client,
                    &input,
                    &store.settings(),
                    config::plays::now_secs(),
                )
                .await
                .map_err(|e| subscribe_error_key(&e)),
                Err(_) => Err("podcast-error-fetch"),
            };
            match outcome {
                Ok((sub, episodes)) => {
                    if store.subscription(&sub.id).is_some() {
                        add_error.set(Some("podcasts-already-subscribed"));
                    } else {
                        let id = sub.id.clone();
                        store.update_subscriptions(|list| list.push(sub));
                        store.set_episodes(&id, episodes);
                        url.set(String::new());
                    }
                }
                Err(key) => add_error.set(Some(key)),
            }
            adding.set(false);
        });
    };

    let wrapper = if cfg!(target_os = "android") {
        "px-4 pt-2 pb-28 w-full h-full overflow-y-auto"
    } else if is_modern {
        "px-6 pt-6 pb-24 w-full h-full overflow-y-auto"
    } else {
        "p-8 w-full h-full overflow-y-auto"
    };

    let status = match busy {
        Busy::Idle => None,
        Busy::Refreshing { done, total } => Some(i18n::t_with(
            "podcasts-refreshing",
            &[("done", done.to_string()), ("total", total.to_string())],
        )),
        Busy::Importing { done, total } => Some(i18n::t_with(
            "podcasts-importing",
            &[("done", done.to_string()), ("total", total.to_string())],
        )),
    };
    let is_busy = busy != Busy::Idle;
    let adding_now = *adding.read();

    rsx! {
        div { class: "{wrapper}",
            div { class: "mb-6 flex items-end justify-between flex-wrap gap-3",
                h1 { class: "text-3xl font-bold text-white", "{i18n::t(\"podcasts-title\")}" }
                div { class: "flex items-center gap-1 flex-wrap",
                    button {
                        class: ICON_BUTTON,
                        disabled: is_busy || !has_subs || !loaded,
                        onclick: move |_| refresh_all(store, toast),
                        i { class: "fa-solid fa-arrows-rotate text-xs" }
                        "{i18n::t(\"podcasts-refresh-all\")}"
                    }
                    if HAS_FILE_DIALOG {
                        button {
                            class: ICON_BUTTON,
                            disabled: is_busy || !loaded,
                            onclick: move |_| import_opml(store, toast),
                            i { class: "fa-solid fa-file-import text-xs" }
                            "{i18n::t(\"podcasts-import-opml\")}"
                        }
                        button {
                            class: ICON_BUTTON,
                            disabled: !has_subs,
                            onclick: move |_| export_opml(store, toast),
                            i { class: "fa-solid fa-file-export text-xs" }
                            "{i18n::t(\"podcasts-export-opml\")}"
                        }
                    }
                }
            }

            div { class: "flex items-center gap-2 mb-2 max-w-2xl",
                input {
                    r#type: "text",
                    value: "{url}",
                    placeholder: "{i18n::t(\"podcasts-add-placeholder\")}",
                    class: "flex-1 min-w-0 px-4 py-2 rounded-lg text-sm text-white focus:outline-none",
                    style: "background: rgba(255,255,255,0.05); border: 1px solid rgba(255,255,255,0.1);",
                    oninput: move |e| {
                        url.set(e.value());
                        add_error.set(None);
                    },
                    onkeydown: move |e| {
                        e.stop_propagation();
                        if e.key() == Key::Enter {
                            add();
                        }
                    },
                }
                button {
                    class: "px-4 py-2 rounded-lg text-sm font-semibold text-white bg-indigo-500/80 hover:bg-indigo-500 disabled:opacity-40 transition-colors flex items-center gap-2",
                    disabled: adding_now || url.read().trim().is_empty(),
                    onclick: move |_| add(),
                    i { class: "fa-solid fa-plus text-xs" }
                    if adding_now {
                        "{i18n::t(\"podcasts-adding\")}"
                    } else {
                        "{i18n::t(\"podcasts-add\")}"
                    }
                }
            }
            div { class: "mb-6 min-h-[1.25rem] text-sm",
                if let Some(key) = *add_error.read() {
                    p { class: "text-red-400", role: "alert", "{i18n::t(key)}" }
                } else if let Some(status) = status {
                    p { class: "text-white/50", "{status}" }
                }
            }

            if !has_subs {
                p { class: "text-sm text-white/40", "{i18n::t(\"podcasts-empty\")}" }
            } else {
                div { class: "grid grid-cols-2 md:grid-cols-3 lg:grid-cols-4 xl:grid-cols-5 gap-6",
                    for sub in subs {
                        PodcastCard {
                            key: "{sub.id}",
                            sub,
                            on_open: move |id: String| {
                                selected_podcast_id.set(Some(id));
                                current_route.set(Route::Podcast);
                            },
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn PodcastCard(sub: Subscription, on_open: EventHandler<String>) -> Element {
    let store = use_context::<SpokenStore>();
    let new_count = {
        let episodes = store.episodes.read();
        let progress = store.progress.read();
        episodes
            .get(&sub.id)
            .map(|eps| unplayed_count(&sub.id, eps, &progress.episodes))
            .unwrap_or(0)
    };
    let id = sub.id.clone();
    let title = if sub.title.is_empty() {
        sub.feed_url.clone()
    } else {
        sub.title.clone()
    };

    rsx! {
        button {
            class: "text-left bg-white/5 border border-white/5 rounded-2xl p-4 hover:bg-white/10 transition-all group relative",
            title: "{title}",
            onclick: move |_| on_open.call(id.clone()),
            div { class: "relative mb-4 w-full aspect-square rounded-xl overflow-hidden bg-white/5 flex items-center justify-center",
                if let Some(image) = sub.image_url.clone() {
                    img {
                        src: "{image}",
                        alt: "",
                        class: "w-full h-full object-cover",
                    }
                } else {
                    i { class: "fa-solid fa-podcast text-3xl text-white/30" }
                }
                if new_count > 0 {
                    span { class: "absolute top-2 right-2 px-2 py-0.5 rounded-full text-xs font-semibold text-white bg-indigo-500/90",
                        "{i18n::t_with(\"podcast-new-count\", &[(\"count\", new_count.to_string())])}"
                    }
                }
            }
            h3 { class: "text-base font-bold text-white mb-1 truncate", "{title}" }
            if !sub.author.is_empty() {
                p { class: "text-sm text-slate-400 truncate", "{sub.author}" }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use config::podcast::DownloadedFile;
    use reader::podcast::UrlError;

    fn feed(url: &str, title: &str) -> OpmlFeed {
        OpmlFeed {
            title: title.into(),
            xml_url: url.into(),
            html_url: Some("https://example.com".into()),
        }
    }

    #[test]
    fn subscribe_errors_map_to_distinct_messages() {
        let key = subscribe_error_key;
        assert_eq!(
            key(&SubscribeError::InvalidUrl(UrlError::BadScheme)),
            "podcast-error-invalid-url"
        );
        assert_eq!(
            key(&SubscribeError::Fetch(FetchError::InvalidUrl(
                UrlError::NoHost
            ))),
            "podcast-error-invalid-url"
        );
        assert_eq!(
            key(&SubscribeError::Fetch(FetchError::TooLarge)),
            "podcast-error-too-large"
        );
        assert_eq!(
            key(&SubscribeError::Feed(FeedError::TooLarge)),
            "podcast-error-too-large"
        );
        for fetch in [
            FetchError::Timeout,
            FetchError::Status(404),
            FetchError::Network("x".into()),
        ] {
            assert_eq!(key(&SubscribeError::Fetch(fetch)), "podcast-error-fetch");
        }
        assert_eq!(
            key(&SubscribeError::UnexpectedNotModified),
            "podcast-error-fetch"
        );
        for feed in [
            FeedError::NotAFeed,
            FeedError::Empty,
            FeedError::Malformed("x".into()),
        ] {
            assert_eq!(key(&SubscribeError::Feed(feed)), "podcast-error-not-a-feed");
        }
    }

    #[test]
    fn import_skips_known_and_repeated_feeds() {
        let a = feed("https://a.example/feed.xml", "A");
        let b = feed("https://b.example/feed.xml", "B");
        let known: HashSet<String> = [feed_id(&b.xml_url)].into();
        let (stubs, skipped) = plan_import(&[a.clone(), a.clone(), b], &known, 42);
        assert_eq!(skipped, 2);
        assert_eq!(stubs.len(), 1);
        assert_eq!(stubs[0].id, feed_id(&a.xml_url));
        assert_eq!(stubs[0].feed_url, a.xml_url);
        assert_eq!(stubs[0].title, "A");
        assert_eq!(stubs[0].added_at, 42);
        assert_eq!(stubs[0].last_success, 0);
    }

    #[test]
    fn import_of_nothing_is_empty() {
        let (stubs, skipped) = plan_import(&[], &HashSet::new(), 1);
        assert!(stubs.is_empty());
        assert_eq!(skipped, 0);
    }

    #[test]
    fn export_then_parse_round_trips() {
        let subs = vec![
            Subscription {
                id: "x".into(),
                feed_url: "https://a.example/feed.xml".into(),
                title: "Tom & Jerry <show>".into(),
                link: Some("https://a.example".into()),
                ..Default::default()
            },
            Subscription {
                id: "y".into(),
                feed_url: "https://b.example/rss".into(),
                title: "B".into(),
                ..Default::default()
            },
        ];
        let xml = export_opml_text(&subs);
        let parsed = parse_opml(xml.as_bytes()).expect("own output parses");
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].title, "Tom & Jerry <show>");
        assert_eq!(parsed[0].xml_url, "https://a.example/feed.xml");
        assert_eq!(parsed[1].xml_url, "https://b.example/rss");
    }

    #[test]
    fn protected_ids_are_downloaded_started_or_played() {
        let ep = |id: &str| Episode {
            id: id.into(),
            ..Default::default()
        };
        let episodes = vec![ep("new"), ep("dl"), ep("started"), ep("done"), ep("zero")];
        let mut progress = SpokenProgress::default();
        let mut put = |id: &str, p: EpisodeProgress| {
            progress.episodes.insert(progress_key("f", id), p);
        };
        put(
            "dl",
            EpisodeProgress {
                download: Some(DownloadedFile::default()),
                ..Default::default()
            },
        );
        put(
            "started",
            EpisodeProgress {
                position_secs: 30,
                ..Default::default()
            },
        );
        put(
            "done",
            EpisodeProgress {
                played: true,
                ..Default::default()
            },
        );
        put("zero", EpisodeProgress::default());
        let got = protected_episode_ids("f", &episodes, &progress);
        let want: HashSet<String> = ["dl", "started", "done"].map(String::from).into();
        assert_eq!(got, want);
    }
}
