//! Podcast logic that needs no network and no UI: feed parsing, OPML, dates,
//! plain-text cleaning, URL policy, merging refreshed episodes, progress state
//! and file names. Everything here is pure (the caller passes `now`) and
//! treats its input as untrusted.
//!
//! Fetching is `server::podcast`; persisted types are `config::podcast`;
//! the overall design is `docs/podcasts-audiobooks-plan.md`.

pub mod chapters;
pub mod date;
pub mod feed;
pub mod ids;
pub mod merge;
pub mod opml;
pub mod paths;
pub mod state;
pub mod text;
pub mod url_policy;

/// Longest description kept (characters, plain text).
pub const MAX_DESCRIPTION_CHARS: usize = 4000;
/// Longest title / author / language kept (characters).
pub const MAX_TITLE_CHARS: usize = 300;

pub use feed::{FeedError, FeedLimits, ParsedFeed, parse_feed};
pub use ids::{episode_id, feed_id};
pub use paths::episode_file_name;
pub use url_policy::{UrlError, check_media_url, normalize_feed_url};
