//! RSS 2.0 (with iTunes and Podcasting-2.0 tags) and Atom 1.0 feed parsing.
//!
//! Built on `quick-xml` (event reader; no DTD processing, external entities are
//! never fetched). The parser is a tolerant single pass: unknown elements are
//! ignored, a bad item is skipped instead of failing the feed.
//!
//! ## Output contract
//! * `episodes` is sorted newest first (`published` descending, `None` last, ties
//!   keep document order) and cut to `limits.max_episodes` AFTER sorting.
//! * An item/entry becomes an [`Episode`] only if it has an audio enclosure whose
//!   URL passes `url_policy::check_media_url`. Accepted enclosure types: empty,
//!   `audio/*`, `application/octet-stream`. Everything else (no enclosure, `image/*`,
//!   `video/*`, `text/*`, `file:` URL …) counts into `skipped_items`.
//! * `guid` = `<guid>` text (RSS) / `<id>` (Atom), trimmed; if empty: the enclosure
//!   URL; `id = ids::episode_id(&guid)`. A second item with an already seen `id` is
//!   skipped (counted).
//! * Text fields go through `text::plain_text` (`MAX_TITLE_CHARS` for title/author/
//!   language, `MAX_DESCRIPTION_CHARS` for descriptions). RSS description order:
//!   `<description>`, else `<itunes:summary>`, else `<content:encoded>`. Atom:
//!   `<summary>`, else `<content>`.
//! * Dates via `date::parse_feed_date` (RSS `pubDate`; Atom `published`, else
//!   `updated`); an unparseable date gives `published: None`, the item stays.
//!   `itunes:duration` via `date::parse_itunes_duration`.
//! * Image: `itunes:image@href`, else `<image><url>` (RSS channel) / `<logo>`,
//!   `<icon>` (Atom), through `check_image_url`; invalid -> `None`.
//!   Elements nested in `<image>` (its `<title>`, `<link>`) never leak into the
//!   channel fields.
//! * Atom `description` = `<subtitle>`.
//! * RSS: channel `author` = `itunes:author`, else `<author>`/`managingEditor` text;
//!   `link` = channel `<link>` text; `language` = `<language>`. Atom: `author` =
//!   `<author><name>`, `link` = `rel="alternate"` (or no rel) href, `language` =
//!   `xml:lang` of `<feed>`.
//! * Episode extras: `itunes:episode`/`itunes:season` (unsigned integers),
//!   `itunes:explicit` (`yes`/`true`/`explicit` = true, else false),
//!   `<podcast:chapters url=…>` -> `chapters_url` (checked), enclosure `length`
//!   (`None` if empty or not a number). Atom enclosure = `<link rel="enclosure"
//!   href type length>`.
//! * The root must be `rss`, `feed` (Atom) or `rdf:RDF`; anything else (an HTML
//!   page, plain text) is `NotAFeed`. A feed without items is fine.
//! * Input handling: strip a UTF-8 BOM; invalid UTF-8 is converted lossily (never an
//!   error); input longer than `limits.max_bytes` is `TooLarge` before any
//!   parsing; empty / whitespace-only is `Empty`; nesting deeper than
//!   `limits.max_depth` is `Malformed`; a document that ends inside the item list
//!   (truncated download) returns what was parsed so far with `truncated: true`
//!   if the channel title and at least one episode were already read, else
//!   `Malformed`. Entities declared in a DOCTYPE are NOT expanded.

use std::cmp::Ordering;
use std::collections::HashSet;

use config::podcast::Episode;
use quick_xml::Reader;
use quick_xml::events::{BytesRef, BytesStart, Event};

use super::date::{parse_feed_date, parse_itunes_duration};
use super::ids::episode_id;
use super::text::plain_text;
use super::url_policy::{check_image_url, check_media_url};
use super::{MAX_DESCRIPTION_CHARS, MAX_TITLE_CHARS};

/// Longest guid kept (characters); anything longer is cut.
const MAX_GUID_CHARS: usize = 2048;

#[derive(Debug, Clone, PartialEq)]
pub struct FeedLimits {
    /// Larger input is rejected unread.
    pub max_bytes: usize,
    /// Episodes kept (newest).
    pub max_episodes: usize,
    /// Element nesting depth that is still parsed.
    pub max_depth: usize,
}

impl Default for FeedLimits {
    fn default() -> Self {
        Self {
            max_bytes: 5 * 1024 * 1024,
            max_episodes: 1000,
            max_depth: 64,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParsedFeed {
    pub title: String,
    pub author: String,
    pub description: String,
    pub image_url: Option<String>,
    pub link: Option<String>,
    pub language: String,
    pub episodes: Vec<Episode>,
    /// Items dropped (no audio, bad URL, duplicate id).
    pub skipped_items: usize,
    /// The document ended early; `episodes` holds what was readable.
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedError {
    TooLarge,
    Empty,
    NotAFeed,
    Malformed(String),
}

/// Parses `xml` as RSS or Atom. See the module docs for the full contract.
pub fn parse_feed(xml: &[u8], limits: &FeedLimits) -> Result<ParsedFeed, FeedError> {
    if xml.len() > limits.max_bytes {
        return Err(FeedError::TooLarge);
    }
    let bytes = xml.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(xml);
    let text = String::from_utf8_lossy(bytes);
    if text.trim().is_empty() {
        return Err(FeedError::Empty);
    }

    let mut reader = Reader::from_str(&text);
    reader.config_mut().allow_dangling_amp = true;
    let mut state = State::new(limits.max_depth);
    let mut read_error: Option<String> = None;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => state.start(&e)?,
            Ok(Event::Empty(e)) => {
                state.start(&e)?;
                state.end();
            }
            Ok(Event::End(_)) => state.end(),
            Ok(Event::Text(t)) => {
                if let Ok(s) = t.xml10_content() {
                    state.push_text(&s);
                }
            }
            Ok(Event::CData(c)) => {
                if let Ok(s) = c.xml10_content() {
                    state.push_text(&s);
                }
            }
            Ok(Event::GeneralRef(r)) => state.push_ref(&r),
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(e) => {
                read_error = Some(e.to_string());
                break;
            }
        }
        if state.done {
            break;
        }
    }
    state.finish(read_error, limits.max_episodes)
}

/// One text-bearing element we care about.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    ChTitle,
    ChLink,
    ChLanguage,
    ChDescription,
    ChItunesSummary,
    ChItunesAuthor,
    ChAuthor,
    ChImageUrl,
    ChLogo,
    ChIcon,
    ItTitle,
    ItGuid,
    ItPubDate,
    ItUpdated,
    ItDescription,
    ItItunesSummary,
    ItContentEncoded,
    ItDuration,
    ItEpisode,
    ItSeason,
    ItExplicit,
}

#[derive(Default)]
struct Enclosure {
    url: String,
    mime: String,
    len: Option<u64>,
}

#[derive(Default)]
struct ItemBuilder {
    title: Option<String>,
    guid: Option<String>,
    published: Option<i64>,
    updated: Option<i64>,
    descriptions: [Option<String>; 3],
    duration: Option<u32>,
    episode: Option<u32>,
    season: Option<u32>,
    explicit: bool,
    image: Option<String>,
    chapters_url: Option<String>,
    enclosure: Option<Enclosure>,
}

#[derive(Default)]
struct ChannelBuilder {
    title: String,
    author_itunes: Option<String>,
    author_other: Option<String>,
    description: Option<String>,
    itunes_summary: Option<String>,
    link: Option<String>,
    language: Option<String>,
    image_itunes: Option<String>,
    image_tag: Option<String>,
    logo: Option<String>,
    icon: Option<String>,
}

struct State {
    max_depth: usize,
    /// Lower-cased qualified names of the open elements.
    stack: Vec<String>,
    is_atom: bool,
    root_seen: bool,
    done: bool,
    /// Element currently collecting text: (stack depth, field).
    capture: Option<(usize, Field)>,
    text: String,
    /// Stack depth of the open `<item>` / `<entry>`.
    item_depth: Option<usize>,
    item: Option<ItemBuilder>,
    channel: ChannelBuilder,
    episodes: Vec<Episode>,
    seen_ids: HashSet<String>,
    skipped: usize,
}

fn attr(e: &BytesStart<'_>, key: &str) -> Option<String> {
    for a in e.attributes().flatten() {
        if a.key.as_ref().eq_ignore_ascii_case(key.as_bytes()) {
            let value = match a.unescape_value() {
                Ok(v) => v.into_owned(),
                Err(_) => String::from_utf8_lossy(&a.value).into_owned(),
            };
            return Some(value);
        }
    }
    None
}

fn set_once<T>(slot: &mut Option<T>, value: T) {
    if slot.is_none() {
        *slot = Some(value);
    }
}

fn first_non_empty(values: impl IntoIterator<Item = Option<String>>) -> Option<String> {
    values.into_iter().flatten().find(|s| !s.is_empty())
}

fn is_audio_type(mime: &str) -> bool {
    let m = mime.trim().to_ascii_lowercase();
    m.is_empty() || m.starts_with("audio/") || m == "application/octet-stream"
}

fn is_truthy_explicit(s: &str) -> bool {
    matches!(
        s.trim().to_ascii_lowercase().as_str(),
        "yes" | "true" | "explicit"
    )
}

impl State {
    fn new(max_depth: usize) -> Self {
        Self {
            max_depth,
            stack: Vec::new(),
            is_atom: false,
            root_seen: false,
            done: false,
            capture: None,
            text: String::new(),
            item_depth: None,
            item: None,
            channel: ChannelBuilder::default(),
            episodes: Vec::new(),
            seen_ids: HashSet::new(),
            skipped: 0,
        }
    }

    fn start(&mut self, e: &BytesStart<'_>) -> Result<(), FeedError> {
        let name = String::from_utf8_lossy(e.name().as_ref()).to_ascii_lowercase();
        if self.stack.is_empty() {
            if self.root_seen {
                return Ok(());
            }
            if !matches!(name.as_str(), "rss" | "feed" | "rdf:rdf") {
                return Err(FeedError::NotAFeed);
            }
            self.root_seen = true;
            self.is_atom = name == "feed";
            if self.is_atom {
                self.channel.language = attr(e, "xml:lang");
            }
        }
        if self.stack.len() >= self.max_depth {
            return Err(FeedError::Malformed("elements nested too deeply".into()));
        }
        self.stack.push(name);
        let depth = self.stack.len();
        let item_tag = if self.is_atom { "entry" } else { "item" };
        if self.item_depth.is_none() && depth >= 2 && self.name() == item_tag {
            self.item_depth = Some(depth);
            self.item = Some(ItemBuilder::default());
            return Ok(());
        }
        self.on_attributes(e);
        if self.capture.is_none() {
            if let Some(field) = self.classify() {
                self.capture = Some((depth, field));
                self.text.clear();
            }
        }
        Ok(())
    }

    fn name(&self) -> &str {
        self.stack.last().map_or("", String::as_str)
    }

    /// Which text field (if any) the just-opened element is.
    fn classify(&self) -> Option<Field> {
        let n = self.stack.len();
        let name = self.name();
        if let Some(d) = self.item_depth {
            return (n == d + 1).then(|| self.item_field(name)).flatten();
        }
        if self.is_atom {
            return match (n, name) {
                (2, "title") => Some(Field::ChTitle),
                (2, "subtitle") => Some(Field::ChDescription),
                (2, "logo") => Some(Field::ChLogo),
                (2, "icon") => Some(Field::ChIcon),
                (3, "name") if self.stack[1] == "author" => Some(Field::ChAuthor),
                _ => None,
            };
        }
        if self.stack.get(1).map(String::as_str) != Some("channel") {
            return None;
        }
        match (n, name) {
            (3, "title") => Some(Field::ChTitle),
            (3, "link") => Some(Field::ChLink),
            (3, "language") => Some(Field::ChLanguage),
            (3, "description") => Some(Field::ChDescription),
            (3, "itunes:summary") => Some(Field::ChItunesSummary),
            (3, "itunes:author") => Some(Field::ChItunesAuthor),
            (3, "author" | "managingeditor") => Some(Field::ChAuthor),
            (4, "url") if self.stack[2] == "image" => Some(Field::ChImageUrl),
            _ => None,
        }
    }

    fn item_field(&self, name: &str) -> Option<Field> {
        let f = match name {
            "title" => Field::ItTitle,
            "guid" if !self.is_atom => Field::ItGuid,
            "id" if self.is_atom => Field::ItGuid,
            "pubdate" if !self.is_atom => Field::ItPubDate,
            "published" if self.is_atom => Field::ItPubDate,
            "updated" if self.is_atom => Field::ItUpdated,
            "description" if !self.is_atom => Field::ItDescription,
            "summary" if self.is_atom => Field::ItDescription,
            "itunes:summary" => Field::ItItunesSummary,
            "content:encoded" if !self.is_atom => Field::ItContentEncoded,
            "content" if self.is_atom => Field::ItContentEncoded,
            "itunes:duration" => Field::ItDuration,
            "itunes:episode" => Field::ItEpisode,
            "itunes:season" => Field::ItSeason,
            "itunes:explicit" => Field::ItExplicit,
            _ => return None,
        };
        Some(f)
    }

    /// Attribute-carrying elements (enclosure, images, links, chapters).
    fn on_attributes(&mut self, e: &BytesStart<'_>) {
        let n = self.stack.len();
        let name = self.name().to_string();
        if let Some(d) = self.item_depth {
            if n == d + 1 {
                self.item_attributes(&name, e);
            }
            return;
        }
        let channel_level = if self.is_atom {
            n == 2
        } else {
            n == 3 && self.stack[1] == "channel"
        };
        if !channel_level {
            return;
        }
        match name.as_str() {
            "itunes:image" => {
                if let Some(href) = attr(e, "href") {
                    set_once(&mut self.channel.image_itunes, href);
                }
            }
            "link" if self.is_atom => {
                let rel = attr(e, "rel").unwrap_or_default();
                if rel.is_empty() || rel.eq_ignore_ascii_case("alternate") {
                    if let Some(href) = attr(e, "href").and_then(|h| check_media_url(&h).ok()) {
                        set_once(&mut self.channel.link, href);
                    }
                }
            }
            _ => {}
        }
    }

    fn item_attributes(&mut self, name: &str, e: &BytesStart<'_>) {
        let is_enclosure = match name {
            "enclosure" => true,
            "link" => attr(e, "rel").is_some_and(|r| r.trim().eq_ignore_ascii_case("enclosure")),
            _ => false,
        };
        let Some(item) = self.item.as_mut() else {
            return;
        };
        if is_enclosure {
            if item.enclosure.is_some() {
                return;
            }
            let url_attr = if name == "link" { "href" } else { "url" };
            let mime = attr(e, "type").unwrap_or_default();
            let Some(url) = attr(e, url_attr).and_then(|u| check_media_url(u.trim()).ok()) else {
                return;
            };
            if !is_audio_type(&mime) {
                return;
            }
            item.enclosure = Some(Enclosure {
                url,
                mime: mime.trim().chars().take(100).collect(),
                len: attr(e, "length").and_then(|l| l.trim().parse().ok()),
            });
        } else if name == "itunes:image" {
            if let Some(img) = attr(e, "href").and_then(|h| check_image_url(&h)) {
                set_once(&mut item.image, img);
            }
        } else if name == "podcast:chapters" {
            if let Some(url) = attr(e, "url").and_then(|u| check_media_url(&u).ok()) {
                set_once(&mut item.chapters_url, url);
            }
        }
    }

    fn push_text(&mut self, s: &str) {
        if self.capture.is_some() {
            self.text.push_str(s);
        }
    }

    fn push_ref(&mut self, r: &BytesRef<'_>) {
        if self.capture.is_none() {
            return;
        }
        if r.is_char_ref() {
            if let Ok(Some(c)) = r.resolve_char_ref() {
                self.text.push(c);
            }
            return;
        }
        // Only the five predefined entities; anything declared in a DOCTYPE is dropped.
        match r.xml10_content().as_deref() {
            Ok("amp") => self.text.push('&'),
            Ok("lt") => self.text.push('<'),
            Ok("gt") => self.text.push('>'),
            Ok("quot") => self.text.push('"'),
            Ok("apos") => self.text.push('\''),
            _ => {}
        }
    }

    fn end(&mut self) {
        let depth = self.stack.len();
        if let Some((d, field)) = self.capture {
            if d == depth {
                self.capture = None;
                let raw = std::mem::take(&mut self.text);
                self.commit(field, &raw);
            }
        }
        if self.item_depth == Some(depth) {
            self.item_depth = None;
            self.finish_item();
        }
        self.stack.pop();
        if self.stack.is_empty() {
            self.done = true;
        }
    }

    fn commit(&mut self, field: Field, raw: &str) {
        let title = || plain_text(raw, MAX_TITLE_CHARS);
        let long = || plain_text(raw, MAX_DESCRIPTION_CHARS);
        let ch = &mut self.channel;
        match field {
            Field::ChTitle if ch.title.is_empty() => ch.title = title(),
            Field::ChTitle => {}
            Field::ChLink => {
                if let Ok(u) = check_media_url(raw.trim()) {
                    set_once(&mut ch.link, u);
                }
            }
            Field::ChLanguage => set_once(&mut ch.language, title()),
            Field::ChDescription => set_once(&mut ch.description, long()),
            Field::ChItunesSummary => set_once(&mut ch.itunes_summary, long()),
            Field::ChItunesAuthor => set_once(&mut ch.author_itunes, title()),
            Field::ChAuthor => set_once(&mut ch.author_other, title()),
            Field::ChImageUrl => set_once(&mut ch.image_tag, raw.trim().to_string()),
            Field::ChLogo => set_once(&mut ch.logo, raw.trim().to_string()),
            Field::ChIcon => set_once(&mut ch.icon, raw.trim().to_string()),
            _ => self.commit_item(field, raw),
        }
    }

    fn commit_item(&mut self, field: Field, raw: &str) {
        let Some(item) = self.item.as_mut() else {
            return;
        };
        let number = || raw.trim().parse::<u32>().ok();
        match field {
            Field::ItTitle => set_once(&mut item.title, plain_text(raw, MAX_TITLE_CHARS)),
            Field::ItGuid => {
                let guid: String = raw.trim().chars().take(MAX_GUID_CHARS).collect();
                set_once(&mut item.guid, guid);
            }
            Field::ItPubDate => {
                if item.published.is_none() {
                    item.published = parse_feed_date(raw);
                }
            }
            Field::ItUpdated => {
                if item.updated.is_none() {
                    item.updated = parse_feed_date(raw);
                }
            }
            Field::ItDescription => set_once(&mut item.descriptions[0], long_text(raw)),
            Field::ItItunesSummary => set_once(&mut item.descriptions[1], long_text(raw)),
            Field::ItContentEncoded => set_once(&mut item.descriptions[2], long_text(raw)),
            Field::ItDuration => {
                if item.duration.is_none() {
                    item.duration = parse_itunes_duration(raw);
                }
            }
            Field::ItEpisode => {
                if item.episode.is_none() {
                    item.episode = number();
                }
            }
            Field::ItSeason => {
                if item.season.is_none() {
                    item.season = number();
                }
            }
            Field::ItExplicit => item.explicit = item.explicit || is_truthy_explicit(raw),
            _ => {}
        }
    }

    fn finish_item(&mut self) {
        let Some(item) = self.item.take() else {
            return;
        };
        let Some(enc) = item.enclosure else {
            self.skipped += 1;
            return;
        };
        let guid = match item.guid {
            Some(g) if !g.is_empty() => g,
            _ => enc.url.clone(),
        };
        let id = episode_id(&guid);
        if !self.seen_ids.insert(id.clone()) {
            self.skipped += 1;
            return;
        }
        self.episodes.push(Episode {
            id,
            guid,
            title: item.title.unwrap_or_default(),
            published: item.published.or(item.updated),
            duration_secs: item.duration,
            enclosure_url: enc.url,
            enclosure_type: enc.mime,
            enclosure_len: enc.len,
            description: first_non_empty(item.descriptions).unwrap_or_default(),
            image_url: item.image,
            season: item.season,
            episode_number: item.episode,
            explicit: item.explicit,
            chapters_url: item.chapters_url,
            chapters: Vec::new(),
        });
    }

    fn finish(
        mut self,
        read_error: Option<String>,
        max_episodes: usize,
    ) -> Result<ParsedFeed, FeedError> {
        if !self.root_seen {
            return Err(match read_error {
                Some(e) => FeedError::Malformed(e),
                None => FeedError::NotAFeed,
            });
        }
        let cut_short = read_error.is_some() || !self.stack.is_empty();
        let truncated = cut_short && !self.channel.title.is_empty() && !self.episodes.is_empty();
        if cut_short && !truncated {
            return Err(FeedError::Malformed(
                read_error.unwrap_or_else(|| "document ended unexpectedly".into()),
            ));
        }
        // Newest first; undated last; ties keep document order (stable sort).
        self.episodes
            .sort_by(|a, b| match (a.published, b.published) {
                (Some(x), Some(y)) => y.cmp(&x),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            });
        self.episodes.truncate(max_episodes);
        let ch = self.channel;
        let image_url = [ch.image_itunes, ch.image_tag, ch.logo, ch.icon]
            .into_iter()
            .flatten()
            .find_map(|u| check_image_url(&u));
        Ok(ParsedFeed {
            title: ch.title,
            author: first_non_empty([ch.author_itunes, ch.author_other]).unwrap_or_default(),
            description: first_non_empty([ch.description, ch.itunes_summary]).unwrap_or_default(),
            image_url,
            link: ch.link,
            language: ch
                .language
                .map(|l| plain_text(&l, MAX_TITLE_CHARS))
                .unwrap_or_default(),
            episodes: self.episodes,
            skipped_items: self.skipped,
            truncated,
        })
    }
}

fn long_text(raw: &str) -> String {
    plain_text(raw, MAX_DESCRIPTION_CHARS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::podcast::{MAX_DESCRIPTION_CHARS, MAX_TITLE_CHARS, episode_id};

    const RSS: &[u8] = include_bytes!("fixtures/rss_itunes.xml");
    const ATOM: &[u8] = include_bytes!("fixtures/atom.xml");

    fn parse(xml: &[u8]) -> Result<ParsedFeed, FeedError> {
        parse_feed(xml, &FeedLimits::default())
    }

    fn rss(inner: &str) -> Vec<u8> {
        format!(r#"<?xml version="1.0"?><rss version="2.0" xmlns:itunes="http://www.itunes.com/dtds/podcast-1.0.dtd"><channel><title>T</title>{inner}</channel></rss>"#).into_bytes()
    }

    fn item(inner: &str) -> String {
        format!("<item>{inner}</item>")
    }

    // ---- RSS fixture ---------------------------------------------------------

    #[test]
    fn rss_channel_fields() {
        let f = parse(RSS).unwrap();
        assert_eq!(f.title, "The Rust & Radio Show");
        assert_eq!(f.author, "Jane Doe");
        assert_eq!(f.description, "A show about Rust & radio.");
        assert_eq!(f.language, "en-us");
        assert_eq!(f.link.as_deref(), Some("https://example.com/show"));
        assert_eq!(
            f.image_url.as_deref(),
            Some("https://cdn.example.com/show.jpg")
        );
        assert!(!f.truncated);
    }

    #[test]
    fn rss_items_sorted_newest_first_with_all_fields() {
        let f = parse(RSS).unwrap();
        let titles: Vec<&str> = f.episodes.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Episode 12: Rust & Radio",
                "Episode 11 \u{2014} Caf\u{e9}",
                "Episode 10 (bad date)"
            ]
        );
        let e = &f.episodes[0];
        assert_eq!(e.guid, "ep-12-guid");
        assert_eq!(e.id, episode_id("ep-12-guid"));
        assert_eq!(e.published, Some(1_584_259_200));
        assert_eq!(e.duration_secs, Some(3723));
        assert_eq!(e.enclosure_url, "https://cdn.example.com/ep12.mp3");
        assert_eq!(e.enclosure_type, "audio/mpeg");
        assert_eq!(e.enclosure_len, Some(12_345_678));
        assert_eq!(e.episode_number, Some(12));
        assert_eq!(e.season, Some(2));
        assert!(e.explicit);
        assert_eq!(
            e.image_url.as_deref(),
            Some("https://cdn.example.com/ep12.jpg")
        );
        assert_eq!(
            e.chapters_url.as_deref(),
            Some("https://cdn.example.com/ep12-chapters.json")
        );
        assert!(e.chapters.is_empty());
    }

    #[test]
    fn rss_description_is_plain_text_and_prefers_description_tag() {
        let f = parse(RSS).unwrap();
        assert_eq!(f.episodes[0].description, "Hello & welcome\n\nSecond line");
        assert!(!f.episodes[0].description.contains("alert"));
        assert!(!f.episodes[0].description.contains('<'));
        assert_eq!(f.episodes[1].description, "Only a summary here.");
    }

    #[test]
    fn rss_missing_guid_falls_back_to_enclosure_url() {
        let f = parse(RSS).unwrap();
        let e = &f.episodes[1];
        assert_eq!(e.guid, "https://cdn.example.com/ep11.mp3");
        assert_eq!(e.id, episode_id("https://cdn.example.com/ep11.mp3"));
        assert_eq!(e.published, Some(1_583_654_400));
        assert_eq!(e.duration_secs, Some(1830));
        assert!(!e.explicit);
        assert_eq!(e.episode_number, None);
    }

    #[test]
    fn rss_bad_date_and_empty_length_keep_the_item() {
        let f = parse(RSS).unwrap();
        let e = &f.episodes[2];
        assert_eq!(e.published, None);
        assert_eq!(e.enclosure_len, None);
        assert_eq!(e.enclosure_type, "audio/x-m4a");
        assert_eq!(e.duration_secs, None);
    }

    #[test]
    fn rss_skips_non_audio_bad_scheme_and_duplicates() {
        let f = parse(RSS).unwrap();
        assert_eq!(f.episodes.len(), 3);
        assert_eq!(f.skipped_items, 4); // blog post, image enclosure, file: URL, duplicate guid
        assert!(
            f.episodes
                .iter()
                .all(|e| e.enclosure_url.starts_with("https://"))
        );
        assert!(!f.episodes.iter().any(|e| e.title.contains("duplicate")));
    }

    #[test]
    fn rss_item_image_must_be_http() {
        let f = parse(RSS).unwrap();
        assert_eq!(f.episodes[1].image_url, None); // data: URI rejected
    }

    #[test]
    fn rss_image_title_does_not_become_show_title() {
        let f = parse(RSS).unwrap();
        assert!(!f.title.contains("Image title"));
    }

    // ---- Atom ----------------------------------------------------------------

    #[test]
    fn atom_feed_fields() {
        let f = parse(ATOM).unwrap();
        assert_eq!(f.title, "Atom Cast");
        assert_eq!(f.author, "Alex");
        assert_eq!(f.link.as_deref(), Some("https://a.example.com/"));
        assert_eq!(
            f.image_url.as_deref(),
            Some("https://a.example.com/logo.png")
        );
        assert_eq!(f.language, "en");
    }

    #[test]
    fn atom_entries() {
        let f = parse(ATOM).unwrap();
        assert_eq!(f.episodes.len(), 2);
        assert_eq!(f.skipped_items, 1);
        let a = &f.episodes[0];
        assert_eq!(a.title, "Entry One");
        assert_eq!(a.guid, "tag:example.com,2021:1");
        assert_eq!(a.published, Some(1_625_142_600)); // published beats updated
        assert_eq!(a.enclosure_url, "https://a.example.com/1.mp3");
        assert_eq!(a.enclosure_type, "audio/mpeg");
        assert_eq!(a.enclosure_len, Some(999));
        assert_eq!(a.description, "Hi & bye");
        let b = &f.episodes[1];
        assert_eq!(b.published, Some(1_625_056_200)); // falls back to updated
        assert_eq!(b.enclosure_len, None);
        assert_eq!(b.description, "Plain content");
    }

    // ---- small inline cases --------------------------------------------------

    #[test]
    fn explicit_values() {
        for (v, want) in [
            ("yes", true),
            ("true", true),
            ("explicit", true),
            ("no", false),
            ("false", false),
            ("clean", false),
            ("", false),
        ] {
            let xml = rss(&item(&format!(
                r#"<guid>g</guid><enclosure url="https://a.example/x.mp3" type="audio/mpeg"/><itunes:explicit>{v}</itunes:explicit>"#
            )));
            assert_eq!(parse(&xml).unwrap().episodes[0].explicit, want, "{v:?}");
        }
    }

    #[test]
    fn accepted_and_rejected_enclosure_types() {
        for (ty, ok) in [
            ("audio/mpeg", true),
            ("audio/x-m4a", true),
            ("", true),
            ("application/octet-stream", true),
            ("video/mp4", false),
            ("image/png", false),
            ("text/html", false),
        ] {
            let xml = rss(&item(&format!(
                r#"<guid>g</guid><enclosure url="https://a.example/x" type="{ty}"/>"#
            )));
            assert_eq!(
                parse(&xml).unwrap().episodes.len(),
                usize::from(ok),
                "{ty:?}"
            );
        }
    }

    #[test]
    fn javascript_and_data_enclosures_are_dropped() {
        for url in [
            "javascript:alert(1)",
            "data:audio/mpeg;base64,AAAA",
            "ftp://a.example/x.mp3",
            "//a.example/x.mp3",
            "x.mp3",
        ] {
            let xml = rss(&item(&format!(
                r#"<guid>g</guid><enclosure url="{url}" type="audio/mpeg"/>"#
            )));
            let f = parse(&xml).unwrap();
            assert!(f.episodes.is_empty(), "{url}");
            assert_eq!(f.skipped_items, 1, "{url}");
        }
    }

    #[test]
    fn cdata_title_and_entities_in_attributes() {
        let xml = rss(&item(
            r#"<title><![CDATA[A & B <3]]></title><guid>g</guid><enclosure url="https://a.example/x.mp3?a=1&amp;b=2" type="audio/mpeg"/>"#,
        ));
        let e = &parse(&xml).unwrap().episodes[0];
        assert_eq!(e.title, "A & B <3");
        assert_eq!(e.enclosure_url, "https://a.example/x.mp3?a=1&b=2");
    }

    #[test]
    fn missing_title_gives_empty_title_not_a_failure() {
        let xml = rss(&item(
            r#"<guid>g</guid><enclosure url="https://a.example/x.mp3"/>"#,
        ));
        assert_eq!(parse(&xml).unwrap().episodes[0].title, "");
    }

    #[test]
    fn titles_and_descriptions_are_capped() {
        let long = "x".repeat(10_000);
        let xml = rss(&item(&format!(
            r#"<title>{long}</title><description>{long}</description><guid>g</guid><enclosure url="https://a.example/x.mp3"/>"#
        )));
        let e = &parse(&xml).unwrap().episodes[0];
        assert_eq!(e.title.chars().count(), MAX_TITLE_CHARS);
        assert_eq!(e.description.chars().count(), MAX_DESCRIPTION_CHARS);
    }

    #[test]
    fn feed_without_items_is_ok() {
        let f = parse(&rss("")).unwrap();
        assert_eq!(f.title, "T");
        assert!(f.episodes.is_empty());
    }

    #[test]
    fn undated_items_sort_last_and_keep_document_order() {
        let mut inner = String::new();
        for (i, d) in [
            ("a", ""),
            ("b", "<pubDate>Mon, 02 Jan 2006 15:04:05 +0000</pubDate>"),
            ("c", ""),
            ("d", "<pubDate>Tue, 03 Jan 2006 15:04:05 +0000</pubDate>"),
        ] {
            inner += &item(&format!(
                r#"<title>{i}</title><guid>{i}</guid>{d}<enclosure url="https://a.example/{i}.mp3"/>"#
            ));
        }
        let f = parse(&rss(&inner)).unwrap();
        let order: Vec<&str> = f.episodes.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(order, ["d", "b", "a", "c"]);
    }

    #[test]
    fn max_episodes_keeps_the_newest_even_if_feed_is_oldest_first() {
        let mut inner = String::new();
        for i in 1..=10u32 {
            inner += &item(&format!(
                r#"<title>e{i}</title><guid>g{i}</guid><pubDate>Mon, {i:02} Jan 2006 00:00:00 +0000</pubDate><enclosure url="https://a.example/{i}.mp3"/>"#
            ));
        }
        let limits = FeedLimits {
            max_episodes: 3,
            ..FeedLimits::default()
        };
        let f = parse_feed(&rss(&inner), &limits).unwrap();
        let order: Vec<&str> = f.episodes.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(order, ["e10", "e9", "e8"]);
    }

    // ---- hostile / broken input ----------------------------------------------

    #[test]
    fn empty_and_whitespace_input() {
        assert_eq!(parse(b""), Err(FeedError::Empty));
        assert_eq!(parse(b"  \n\t "), Err(FeedError::Empty));
    }

    #[test]
    fn html_page_is_not_a_feed() {
        assert_eq!(parse(b"<!DOCTYPE html><html><head><title>Not found</title></head><body>404</body></html>"), Err(FeedError::NotAFeed));
        assert_eq!(parse(b"just some text"), Err(FeedError::NotAFeed));
        assert_eq!(parse(br#"{"json": true}"#), Err(FeedError::NotAFeed));
    }

    #[test]
    fn too_large_is_rejected_before_parsing() {
        let limits = FeedLimits {
            max_bytes: 100,
            ..FeedLimits::default()
        };
        assert_eq!(parse_feed(RSS, &limits), Err(FeedError::TooLarge));
        let exact = FeedLimits {
            max_bytes: RSS.len(),
            ..FeedLimits::default()
        };
        assert!(parse_feed(RSS, &exact).is_ok());
    }

    #[test]
    fn truncated_feed_returns_partial_result() {
        let cut = RSS.len() - 400; // inside the last items
        let f = parse(&RSS[..cut]).unwrap();
        assert!(f.truncated);
        assert_eq!(f.title, "The Rust & Radio Show");
        assert!(!f.episodes.is_empty());
    }

    #[test]
    fn truncated_before_any_item_is_malformed() {
        let xml =
            b"<?xml version=\"1.0\"?><rss version=\"2.0\"><channel><title>T</title><item><title>x";
        assert!(matches!(parse(xml), Err(FeedError::Malformed(_))));
    }

    #[test]
    fn mismatched_tags_do_not_panic() {
        let r = parse(b"<rss><channel><title>T</channel></rss>");
        assert!(matches!(r, Ok(_) | Err(FeedError::Malformed(_))));
    }

    #[test]
    fn utf8_bom_is_ignored() {
        let mut xml = vec![0xEF, 0xBB, 0xBF];
        xml.extend_from_slice(&rss(""));
        assert_eq!(parse(&xml).unwrap().title, "T");
    }

    #[test]
    fn invalid_utf8_is_lossy_not_an_error() {
        let mut bytes = b"<?xml version=\"1.0\"?><rss><channel><title>Caf".to_vec();
        bytes.push(0xE9); // latin-1 e-acute, invalid UTF-8
        bytes.extend_from_slice(b"</title></channel></rss>");
        let f = parse(&bytes).unwrap();
        assert!(f.title.starts_with("Caf"));
    }

    #[test]
    fn doctype_entities_are_not_expanded() {
        let xml = br#"<?xml version="1.0"?>
<!DOCTYPE rss [
  <!ENTITY lol "LOLLOLLOLLOL">
  <!ENTITY lol2 "&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;">
  <!ENTITY xxe SYSTEM "file:///etc/passwd">
]>
<rss version="2.0"><channel><title>Safe &lol2; &xxe;</title></channel></rss>"#;
        match parse(xml) {
            Ok(f) => {
                assert!(
                    !f.title.contains("LOLLOL"),
                    "entity was expanded: {}",
                    f.title
                );
                assert!(!f.title.contains("root:"), "external entity was read");
            }
            Err(_) => {}
        }
    }

    #[test]
    fn deep_nesting_is_bounded() {
        let mut xml = String::from("<rss><channel><title>T</title>");
        xml.push_str(&"<a>".repeat(20_000));
        xml.push_str(&"</a>".repeat(20_000));
        xml.push_str("</channel></rss>");
        let r = parse(xml.as_bytes());
        assert!(matches!(r, Err(FeedError::Malformed(_))), "{r:?}");
        let ok_limits = FeedLimits {
            max_depth: 30_000,
            ..FeedLimits::default()
        };
        let _ = parse_feed(xml.as_bytes(), &ok_limits); // must not overflow the stack
    }

    #[test]
    fn thousands_of_items_stay_within_the_cap() {
        let mut inner = String::new();
        for i in 0..5_000u32 {
            inner += &item(&format!(
                r#"<guid>g{i}</guid><enclosure url="https://a.example/{i}.mp3"/>"#
            ));
        }
        let f = parse(&rss(&inner)).unwrap();
        assert_eq!(f.episodes.len(), 1000);
    }

    #[test]
    fn markup_in_titles_is_stripped_not_kept() {
        let xml = rss(&item(
            r#"<title>&lt;script&gt;alert(1)&lt;/script&gt;&lt;b&gt;Hi&lt;/b&gt;</title><guid>g</guid><enclosure url="https://a.example/x.mp3"/>"#,
        ));
        let e = &parse(&xml).unwrap().episodes[0];
        assert_eq!(e.title, "Hi"); // same pipeline as descriptions: plain_text
    }
}
