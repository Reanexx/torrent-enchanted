//! Watching a video while it downloads: a tiny web server that only this PC can reach hands
//! the file to the user's own player, and the engine fetches the part being watched first.

use std::{
    io::SeekFrom,
    net::Ipv4Addr,
    sync::{Arc, Weak},
};

use anyhow::{Context, Result};
use axum::{
    Router,
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

use crate::engine::Engine;

/// The first and last byte a Range header asks for. None if it can't be met.
fn range(header: &str, len: u64) -> Option<(u64, u64)> {
    let (from, to) = header.strip_prefix("bytes=")?.split_once('-')?;
    let last = len.checked_sub(1)?;
    let (from, to) = match (from.trim(), to.trim()) {
        ("", n) => (len.saturating_sub(n.parse().ok().filter(|n| *n > 0)?), last),
        (n, "") => (n.parse().ok()?, last),
        (a, b) => (a.parse().ok()?, b.parse::<u64>().ok()?.min(last)),
    };
    (from <= to).then_some((from, to))
}

fn mime(name: &str) -> &'static str {
    match name.rsplit_once('.').map_or("", |(_, e)| e).to_lowercase().as_str() {
        "mp4" | "m4v" => "video/mp4",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "avi" => "video/x-msvideo",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "ogg" | "opus" => "audio/ogg",
        "m4a" => "audio/mp4",
        "wav" => "audio/wav",
        _ => "application/octet-stream",
    }
}

async fn serve(
    State(engine): State<Weak<Engine>>,
    Path((id, file, name)): Path<(String, usize, String)>,
    headers: HeaderMap,
) -> Response {
    let open = async {
        let engine = engine.upgrade().context("closing")?;
        engine.get(&id)?.stream(file).await
    };
    let mut stream = match open.await {
        Ok(s) => s,
        Err(e) => return (StatusCode::NOT_FOUND, format!("{e:#}")).into_response(),
    };
    let len = stream.len();
    let asked = headers.get(header::RANGE).and_then(|r| r.to_str().ok());
    let (status, from, to) = match asked.map(|r| range(r, len)) {
        None => (StatusCode::OK, 0, len.saturating_sub(1)),
        Some(Some((from, to))) => (StatusCode::PARTIAL_CONTENT, from, to),
        Some(None) => {
            let size = [(header::CONTENT_RANGE, format!("bytes */{len}"))];
            return (StatusCode::RANGE_NOT_SATISFIABLE, size).into_response();
        }
    };
    if let Err(e) = stream.seek(SeekFrom::Start(from)).await {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    let size = if len == 0 { 0 } else { to - from + 1 };
    let mut response = Response::builder()
        .status(status)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_TYPE, mime(&name))
        .header(header::CONTENT_LENGTH, size);
    if status == StatusCode::PARTIAL_CONTENT {
        response = response.header(header::CONTENT_RANGE, format!("bytes {from}-{to}/{len}"));
    }
    let body = tokio_util::io::ReaderStream::with_capacity(stream.take(size), 64 * 1024);
    response.body(Body::from_stream(body)).unwrap()
}

/// Starts the server and returns its address. The random part keeps web pages and other
/// programs from guessing it.
pub async fn start(engine: &Arc<Engine>) -> Result<url::Url> {
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let secret = format!("{:032x}", rand::random::<u128>());
    let base = format!("http://{}/{secret}", listener.local_addr()?).parse()?;
    let app = Router::new()
        .route(&format!("/{secret}/{{id}}/{{file}}/{{name}}"), get(serve))
        .with_state(Arc::downgrade(engine));
    tokio::spawn(async move { axum::serve(listener, app).await });
    Ok(base)
}

#[cfg(test)]
mod tests {
    use super::range;

    #[test]
    fn ranges() {
        assert_eq!(range("bytes=0-", 100), Some((0, 99)));
        assert_eq!(range("bytes=10-19", 100), Some((10, 19)));
        assert_eq!(range("bytes=90-500", 100), Some((90, 99)));
        assert_eq!(range("bytes=-10", 100), Some((90, 99)));
        assert_eq!(range("bytes=-500", 100), Some((0, 99)));
        for bad in ["bytes=100-", "bytes=5-4", "bytes=-0", "bytes=x-", "items=0-1", ""] {
            assert_eq!(range(bad, 100), None, "{bad}");
        }
        assert_eq!(range("bytes=0-", 0), None);
    }
}
