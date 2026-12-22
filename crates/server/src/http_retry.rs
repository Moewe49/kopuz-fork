//! Small retry helper for idempotent GET requests against media servers.
//!
//! Policy: up to [`MAX_RETRIES`] retries with a 300 ms / 900 ms backoff on
//! connect errors, timeouts and HTTP 502/503/504. Client errors (4xx) and
//! non-GET methods are never retried.

use std::time::Duration;

/// Connect phase budget for the Jellyfin/Subsonic HTTP clients.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Total per-request budget for the Jellyfin/Subsonic HTTP clients.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Maximum number of retries after the first attempt.
pub const MAX_RETRIES: usize = 2;
/// Delay before retry number 1 and 2 (index = retry - 1).
pub const BACKOFF: [Duration; MAX_RETRIES] =
    [Duration::from_millis(300), Duration::from_millis(900)];

/// Coarse classification of a failed attempt, independent of reqwest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Status(u16),
    Connect,
    Timeout,
    Other,
}

/// Whether a failed attempt may be retried (GET only).
pub fn should_retry(is_get: bool, failure: Failure) -> bool {
    if !is_get {
        return false;
    }
    match failure {
        Failure::Status(code) => matches!(code, 502 | 503 | 504),
        Failure::Connect | Failure::Timeout => true,
        Failure::Other => false,
    }
}

/// Backoff before the given retry (1-based); `None` when retries are exhausted.
pub fn backoff_for(retry: usize) -> Option<Duration> {
    retry.checked_sub(1).and_then(|i| BACKOFF.get(i)).copied()
}

fn classify(err: &reqwest::Error) -> Failure {
    if err.is_timeout() {
        Failure::Timeout
    } else if err.is_connect() {
        Failure::Connect
    } else {
        Failure::Other
    }
}

/// Sends `builder`, retrying per the policy above. A final retryable status is
/// returned as `Ok(response)` so callers keep their normal status handling.
pub async fn send_get_with_retry(
    builder: reqwest::RequestBuilder,
) -> Result<reqwest::Response, reqwest::Error> {
    let mut retry = 0;
    loop {
        let Some(attempt) = builder.try_clone() else {
            // Body is not cloneable; cannot retry.
            return builder.send().await;
        };
        let result = attempt.send().await;
        let failure = match &result {
            Ok(resp) => Failure::Status(resp.status().as_u16()),
            Err(e) => classify(e),
        };
        let is_ok = matches!(&result, Ok(r) if r.status().is_success());
        retry += 1;
        match backoff_for(retry) {
            Some(delay) if !is_ok && should_retry(true, failure) => {
                tokio::time::sleep(delay).await;
            }
            // Success, non-retryable, or retries exhausted: surface as is.
            _ => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_gateway_statuses_for_get() {
        for code in [502, 503, 504] {
            assert!(should_retry(true, Failure::Status(code)));
        }
    }

    #[test]
    fn never_retries_client_or_other_statuses() {
        for code in [200, 400, 401, 403, 404, 429, 500, 501] {
            assert!(!should_retry(true, Failure::Status(code)));
        }
    }

    #[test]
    fn retries_connect_and_timeout_only() {
        assert!(should_retry(true, Failure::Connect));
        assert!(should_retry(true, Failure::Timeout));
        assert!(!should_retry(true, Failure::Other));
    }

    #[test]
    fn never_retries_non_get() {
        for f in [Failure::Connect, Failure::Timeout, Failure::Status(503)] {
            assert!(!should_retry(false, f));
        }
    }

    #[test]
    fn backoff_schedule() {
        assert_eq!(backoff_for(0), None);
        assert_eq!(backoff_for(1), Some(Duration::from_millis(300)));
        assert_eq!(backoff_for(2), Some(Duration::from_millis(900)));
        assert_eq!(backoff_for(3), None);
    }

    #[test]
    fn timeouts_are_named_values() {
        assert_eq!(CONNECT_TIMEOUT, Duration::from_secs(5));
        assert_eq!(REQUEST_TIMEOUT, Duration::from_secs(30));
    }

    /// Local server answering `statuses` in order, one connection each.
    async fn serve(statuses: Vec<u16>) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = hits.clone();
        tokio::spawn(async move {
            for status in statuses {
                let (mut sock, _) = listener.accept().await.unwrap();
                counter.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf).await;
                let resp = format!(
                    "HTTP/1.1 {status} X\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok"
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
            }
        });
        (url, hits)
    }

    #[tokio::test]
    async fn retries_503_twice_then_succeeds() {
        use std::sync::atomic::Ordering;
        let (url, hits) = serve(vec![503, 503, 200]).await;
        let resp = send_get_with_retry(reqwest::Client::new().get(&url))
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 200);
        assert_eq!(hits.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn does_not_retry_404() {
        use std::sync::atomic::Ordering;
        let (url, hits) = serve(vec![404, 200]).await;
        let resp = send_get_with_retry(reqwest::Client::new().get(&url))
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 404);
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn gives_up_after_two_retries() {
        use std::sync::atomic::Ordering;
        let (url, hits) = serve(vec![503, 503, 503, 200]).await;
        let resp = send_get_with_retry(reqwest::Client::new().get(&url))
            .await
            .unwrap();
        assert_eq!(resp.status().as_u16(), 503);
        assert_eq!(hits.load(Ordering::SeqCst), 3);
    }
}
