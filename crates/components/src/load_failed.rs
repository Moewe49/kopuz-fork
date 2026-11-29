use dioxus::prelude::*;

const MAX_REASON_CHARS: usize = 200;
const TRAILING_PUNCT: &[char] = &[')', ']', '}', '>', ',', ';', '.', '\'', '"'];

/// Reduces a raw sync error to a single short line that is safe to show:
/// query strings, fragments and `user:pass@` parts of URLs are dropped because
/// they commonly carry API keys or tokens.
pub fn sanitize_reason(raw: &str) -> String {
    let first_line = raw.lines().next().unwrap_or("").trim();
    let cleaned = first_line
        .split_whitespace()
        .map(sanitize_token)
        .collect::<Vec<_>>()
        .join(" ");
    if cleaned.chars().count() > MAX_REASON_CHARS {
        let cut: String = cleaned.chars().take(MAX_REASON_CHARS).collect();
        format!("{cut}…")
    } else {
        cleaned
    }
}

fn sanitize_token(token: &str) -> String {
    let core = token.trim_end_matches(TRAILING_PUNCT);
    let trailing = &token[core.len()..];
    let Some(scheme_end) = core.find("://") else {
        return token.to_string();
    };
    let (scheme, rest) = core.split_at(scheme_end + 3);
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let host_end = rest.find('/').unwrap_or(rest.len());
    let rest = match rest[..host_end].rfind('@') {
        Some(at) => &rest[at + 1..],
        None => rest,
    };
    format!("{scheme}{rest}{trailing}")
}

#[component]
pub fn LoadFailed(
    entity: String,
    message: String,
    #[props(default)] busy: bool,
    on_retry: EventHandler<()>,
) -> Element {
    let title = i18n::t_with("library_read_failed", &[("entity", entity)]);
    let reason = sanitize_reason(&message);

    rsx! {
        div { class: "flex flex-1 flex-col items-center justify-center py-16 px-4 text-center",
            div { class: "w-16 h-16 rounded-full bg-red-500/10 flex items-center justify-center mb-4",
                i { class: "fa-solid fa-triangle-exclamation text-2xl text-red-400" }
            }
            p { class: "text-lg font-medium text-white mb-1", "{title}" }
            if !reason.is_empty() {
                p { class: "text-sm text-slate-400 mb-6 max-w-md break-words", "{reason}" }
            }
            button {
                class: "inline-flex items-center justify-center gap-2 px-5 min-h-[44px] rounded-full text-sm font-semibold text-white transition-opacity hover:opacity-90 active:scale-95",
                style: "background: var(--color-indigo-500);",
                disabled: busy,
                onclick: move |_| on_retry.call(()),
                i {
                    class: if busy { "fa-solid fa-rotate-right text-xs fa-spin" } else { "fa-solid fa-rotate-right text-xs" },
                }
                "{i18n::t(\"retry\")}"
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_query_string_from_urls() {
        let raw = "error sending request for url (https://music.example/rest/ping?u=bob&t=abc&s=xyz)";
        assert_eq!(
            sanitize_reason(raw),
            "error sending request for url (https://music.example/rest/ping)"
        );
    }

    #[test]
    fn strips_credentials_and_fragment() {
        assert_eq!(
            sanitize_reason("failed https://bob:secret@host:8096/a/b#frag"),
            "failed https://host:8096/a/b"
        );
    }

    #[test]
    fn keeps_plain_text_and_first_line_only() {
        assert_eq!(sanitize_reason("HTTP 401 Unauthorized\nsecond"), "HTTP 401 Unauthorized");
    }

    #[test]
    fn truncates_long_reasons() {
        let raw = "x".repeat(500);
        assert_eq!(sanitize_reason(&raw).chars().count(), MAX_REASON_CHARS + 1);
    }
}
