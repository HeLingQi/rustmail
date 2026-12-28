use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::extract::{DefaultBodyLimit, Path as AxumPath, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, params};
use rustmail_tracking::filter::{OpenClassification, classify_open_hit};
use rustmail_tracking::{
    PullEventsResponse, RegisterTrackRequest, TokenSigner, TrackEvent, TrackEventKind,
};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

// Minimal valid 1x1 transparent GIF89a (43 bytes).
const PIXEL_GIF: &[u8; 43] = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff!\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;";
const NO_STORE: &str = "no-store, no-cache, must-revalidate, max-age=0";
const MAX_TRACKER_BODY_BYTES: usize = 64 * 1024;
const MAX_EVENTS_PER_TRACK: i64 = 1_000;
const MAX_UA_CHARS: usize = 512;
const MAX_IP_CHARS: usize = 128;
const MAX_DETAIL_CHARS: usize = 2048;

#[derive(Debug, Clone)]
pub struct TrackerServerConfig {
    pub bind_addr: String,
    pub db_path: PathBuf,
    pub signing_secret: String,
    pub api_token: String,
    pub self_open_grace_secs: i64,
}

pub struct TrackerStore {
    conn: Mutex<Connection>,
}

impl TrackerStore {
    pub fn open(path: &Path) -> Result<Self, rusqlite::Error> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "busy_timeout", 5000)?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self, rusqlite::Error> {
        let conn = Connection::open_in_memory()?;
        Self::init(conn)
    }

    fn init(conn: Connection) -> Result<Self, rusqlite::Error> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS registered_tracks (
                track_id TEXT PRIMARY KEY,
                sent_at INTEGER NOT NULL,
                recipient_email TEXT
            );
            CREATE TABLE IF NOT EXISTS events (
                seq INTEGER PRIMARY KEY AUTOINCREMENT,
                id TEXT NOT NULL UNIQUE,
                track_id TEXT NOT NULL,
                kind TEXT NOT NULL,
                occurred_at INTEGER NOT NULL,
                ip TEXT,
                location TEXT,
                user_agent TEXT,
                detail TEXT,
                is_privacy_proxy INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_tracker_events_track ON events(track_id, seq);",
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn register_track(&self, req: &RegisterTrackRequest) -> Result<(), String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "tracker db mutex poisoned".to_owned())?;
        conn.execute(
            "INSERT INTO registered_tracks (track_id, sent_at, recipient_email)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(track_id) DO UPDATE SET
               sent_at = excluded.sent_at,
               recipient_email = COALESCE(excluded.recipient_email, registered_tracks.recipient_email)",
            params![req.track_id, req.sent_at, req.recipient_email],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn lookup_sent_at(&self, track_id: &str) -> Result<Option<i64>, String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "tracker db mutex poisoned".to_owned())?;
        conn.query_row(
            "SELECT sent_at FROM registered_tracks WHERE track_id = ?1",
            params![track_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    pub fn record_event(&self, ev: &TrackEvent) -> Result<bool, String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "tracker db mutex poisoned".to_owned())?;
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM events WHERE track_id = ?1",
                params![ev.track_id],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if count >= MAX_EVENTS_PER_TRACK {
            return Ok(false);
        }
        let ip = ev.ip.as_deref().map(|s| truncate_chars(s, MAX_IP_CHARS));
        let user_agent = ev
            .user_agent
            .as_deref()
            .map(|s| truncate_chars(s, MAX_UA_CHARS));
        let detail = ev
            .detail
            .as_deref()
            .map(|s| truncate_chars(s, MAX_DETAIL_CHARS));
        let changed = conn
            .execute(
                "INSERT OR IGNORE INTO events (id, track_id, kind, occurred_at, ip, location, user_agent, detail, is_privacy_proxy)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    ev.id,
                    ev.track_id,
                    ev.kind.as_str(),
                    ev.occurred_at,
                    ip,
                    ev.location,
                    user_agent,
                    detail,
                    i64::from(ev.is_privacy_proxy),
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(changed > 0)
    }

    pub fn pull_events(&self, since: i64, limit: usize) -> Result<PullEventsResponse, String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "tracker db mutex poisoned".to_owned())?;
        let capped = limit.clamp(1, 500) as i64;
        let mut stmt = conn
            .prepare(
                "SELECT seq, id, track_id, kind, occurred_at, ip, location, user_agent, detail, is_privacy_proxy
                 FROM events WHERE seq > ?1 ORDER BY seq ASC LIMIT ?2",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![since, capped], |r| {
                let seq: i64 = r.get(0)?;
                let kind_s: String = r.get(3)?;
                Ok((
                    seq,
                    TrackEvent {
                        id: r.get(1)?,
                        track_id: r.get(2)?,
                        kind: TrackEventKind::from_db_str(&kind_s)
                            .unwrap_or(TrackEventKind::Opened),
                        occurred_at: r.get(4)?,
                        ip: r.get(5)?,
                        location: r.get(6)?,
                        user_agent: r.get(7)?,
                        detail: r.get(8)?,
                        is_privacy_proxy: r.get::<_, i64>(9)? != 0,
                    },
                ))
            })
            .map_err(|e| e.to_string())?;
        let mut events = Vec::new();
        let mut next_cursor = since;
        for row in rows {
            let (seq, ev) = row.map_err(|e| e.to_string())?;
            next_cursor = seq;
            events.push(ev);
        }
        Ok(PullEventsResponse {
            events,
            next_cursor,
        })
    }
}

pub struct TrackerState {
    pub store: TrackerStore,
    pub signer: TokenSigner,
    pub api_token: String,
    pub self_open_grace_secs: i64,
}

pub fn build_router(state: Arc<TrackerState>) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/o/{token}", get(handle_open_pixel))
        .route("/c/{token}", get(handle_click_redirect))
        .route("/api/v1/tracks", post(handle_register_track))
        .route("/api/v1/events", get(handle_pull_events))
        .layer(DefaultBodyLimit::max(MAX_TRACKER_BODY_BYTES))
        .with_state(state)
}

async fn healthz() -> impl IntoResponse {
    (StatusCode::OK, Json(json!({ "status": "ok" })))
}

async fn handle_open_pixel(
    State(state): State<Arc<TrackerState>>,
    AxumPath(raw_token): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    let token = raw_token.strip_suffix(".gif").unwrap_or(&raw_token);
    let Ok(track_id) = state.signer.verify_open_token(token) else {
        return (StatusCode::BAD_REQUEST, "invalid tracking token").into_response();
    };

    let now = Utc::now().timestamp();
    let user_agent = header_str(&headers, header::USER_AGENT);
    let ip = extract_client_ip(&headers);
    let st_lookup = state.clone();
    let tid_lookup = track_id.clone();
    let sent_at = match tokio::task::spawn_blocking(move || {
        st_lookup.store.lookup_sent_at(&tid_lookup)
    })
    .await
    {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => {
            eprintln!("tracker lookup_sent_at error: {e}");
            None
        }
        Err(e) => {
            eprintln!("tracker lookup task join error: {e}");
            None
        }
    };

    let event = match classify_open_hit(
        user_agent.as_deref(),
        sent_at,
        now,
        state.self_open_grace_secs,
    ) {
        OpenClassification::IgnoreSelfOpen | OpenClassification::IgnoreSecurityScanner(_) => None,
        OpenClassification::PrivacyProxy(label) => Some(TrackEvent {
            id: format!("ev-{}", Uuid::new_v4().simple()),
            track_id,
            kind: TrackEventKind::Opened,
            occurred_at: now,
            ip,
            location: None,
            user_agent,
            detail: Some(format!("通过 {label} 预加载")),
            is_privacy_proxy: true,
        }),
        OpenClassification::Genuine => Some(TrackEvent {
            id: format!("ev-{}", Uuid::new_v4().simple()),
            track_id,
            kind: TrackEventKind::Opened,
            occurred_at: now,
            ip,
            location: None,
            user_agent,
            detail: None,
            is_privacy_proxy: false,
        }),
    };
    if let Some(ev) = event {
        let st_rec = state.clone();
        match tokio::task::spawn_blocking(move || st_rec.store.record_event(&ev)).await {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => eprintln!("tracker record open error: {e}"),
            Err(e) => eprintln!("tracker record open join error: {e}"),
        }
    }

    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, HeaderValue::from_static("image/gif")),
            (header::CACHE_CONTROL, HeaderValue::from_static(NO_STORE)),
            (header::PRAGMA, HeaderValue::from_static("no-cache")),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
            (
                header::REFERRER_POLICY,
                HeaderValue::from_static("no-referrer"),
            ),
        ],
        PIXEL_GIF.as_slice(),
    )
        .into_response()
}

async fn handle_click_redirect(
    State(state): State<Arc<TrackerState>>,
    AxumPath(token): AxumPath<String>,
    headers: HeaderMap,
) -> Response {
    let Ok((track_id, target_url)) = state.signer.verify_click_token(&token) else {
        return (StatusCode::BAD_REQUEST, "invalid click token").into_response();
    };
    let Ok(location) = HeaderValue::from_str(&target_url) else {
        return (StatusCode::BAD_REQUEST, "invalid redirect location").into_response();
    };

    let ev = TrackEvent {
        id: format!("ev-{}", Uuid::new_v4().simple()),
        track_id,
        kind: TrackEventKind::Clicked,
        occurred_at: Utc::now().timestamp(),
        ip: extract_client_ip(&headers),
        location: None,
        user_agent: header_str(&headers, header::USER_AGENT),
        detail: Some(target_url),
        is_privacy_proxy: false,
    };
    let st_rec = state.clone();
    match tokio::task::spawn_blocking(move || st_rec.store.record_event(&ev)).await {
        Ok(Ok(_)) => {}
        Ok(Err(e)) => eprintln!("tracker record click error: {e}"),
        Err(e) => eprintln!("tracker record click join error: {e}"),
    }

    (
        StatusCode::FOUND,
        [
            (header::LOCATION, location),
            (header::CACHE_CONTROL, HeaderValue::from_static(NO_STORE)),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
            (
                header::REFERRER_POLICY,
                HeaderValue::from_static("no-referrer"),
            ),
        ],
    )
        .into_response()
}

async fn handle_register_track(
    State(state): State<Arc<TrackerState>>,
    headers: HeaderMap,
    Json(req): Json<RegisterTrackRequest>,
) -> Response {
    if !verify_bearer(&headers, &state.api_token) {
        return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    }
    if req.track_id.trim().is_empty() {
        return (StatusCode::BAD_REQUEST, "track_id required").into_response();
    }
    match tokio::task::spawn_blocking(move || state.store.register_track(&req)).await {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Ok(Err(e)) => {
            eprintln!("tracker register_track error: {e}");
            (StatusCode::INTERNAL_SERVER_ERROR, "internal error").into_response()
        }
        Err(e) => {
            eprintln!("tracker register_track join error: {e}");
            (StatusCode::INTERNAL_SERVER_ERROR, "internal error").into_response()
        }
    }
}

#[derive(Debug, Deserialize)]
struct EventsQuery {
    since: Option<i64>,
    limit: Option<usize>,
}

async fn handle_pull_events(
    State(state): State<Arc<TrackerState>>,
    headers: HeaderMap,
    Query(q): Query<EventsQuery>,
) -> Response {
    if !verify_bearer(&headers, &state.api_token) {
        return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    }
    let since = q.since.unwrap_or(0);
    let limit = q.limit.unwrap_or(100);
    match tokio::task::spawn_blocking(move || state.store.pull_events(since, limit)).await {
        Ok(Ok(resp)) => (StatusCode::OK, Json(resp)).into_response(),
        Ok(Err(e)) => {
            eprintln!("tracker pull_events error: {e}");
            (StatusCode::INTERNAL_SERVER_ERROR, "internal error").into_response()
        }
        Err(e) => {
            eprintln!("tracker pull_events join error: {e}");
            (StatusCode::INTERNAL_SERVER_ERROR, "internal error").into_response()
        }
    }
}

fn verify_bearer(headers: &HeaderMap, expected_token: &str) -> bool {
    if expected_token.is_empty() {
        return false;
    }
    let Some(raw) = header_str(headers, header::AUTHORIZATION) else {
        return false;
    };
    let Some(provided) = raw.strip_prefix("Bearer ") else {
        return false;
    };
    constant_time_eq(provided.as_bytes(), expected_token.as_bytes())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    let max_len = a.len().max(b.len());
    for i in 0..max_len {
        let ba = a.get(i).copied().unwrap_or(0);
        let bb = b.get(i).copied().unwrap_or(0);
        diff |= usize::from(ba ^ bb);
    }
    diff == 0
}

fn header_str(headers: &HeaderMap, name: header::HeaderName) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
}

fn extract_client_ip(headers: &HeaderMap) -> Option<String> {
    headers
        .get("x-real-ip")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            headers
                .get("x-forwarded-for")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.split(',').next_back())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .map(str::to_owned)
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}
