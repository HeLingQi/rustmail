#![forbid(unsafe_code)]

use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use include_dir::{Dir, include_dir};

static FRONTEND_DIR: Dir<'_> = include_dir!("$OUT_DIR/frontend_dist");

pub async fn serve_spa(uri: Uri) -> Response {
    let raw_path = uri.path().trim_start_matches('/');
    if raw_path.starts_with("api/") || raw_path == "api" || raw_path == "mcp" {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    }

    if !raw_path.is_empty()
        && !raw_path.contains("..")
        && let Some(file) = FRONTEND_DIR.get_file(raw_path)
    {
        let mime = content_type_for_path(raw_path);
        let cache = if raw_path.starts_with("assets/") {
            "public, max-age=31536000, immutable"
        } else if raw_path == "index.html" {
            "no-cache"
        } else {
            "public, max-age=3600"
        };
        return (
            StatusCode::OK,
            [
                (CONTENT_TYPE, HeaderValue::from_static(mime)),
                (CACHE_CONTROL, HeaderValue::from_static(cache)),
            ],
            file.contents(),
        )
            .into_response();
    }

    let Some(index) = FRONTEND_DIR.get_file("index.html") else {
        return (StatusCode::NOT_FOUND, "frontend index.html missing").into_response();
    };
    (
        StatusCode::OK,
        [
            (
                CONTENT_TYPE,
                HeaderValue::from_static("text/html; charset=utf-8"),
            ),
            (CACHE_CONTROL, HeaderValue::from_static("no-cache")),
        ],
        index.contents(),
    )
        .into_response()
}

fn content_type_for_path(path: &str) -> &'static str {
    let ext = path
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "txt" => "text/plain; charset=utf-8",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}
