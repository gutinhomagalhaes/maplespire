// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (c) 2026 Olivier Albertini
//
// This file is part of MapleSpire.
// MapleSpire is free software: you can redistribute it and/or modify
// it under the terms of the GNU Affero General Public License as published
// by the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// MapleSpire is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the
// GNU Affero General Public License for more details.

//! Community theme gallery. Port of `server/src/themeRoutes.ts` and the
//! queries in `server/src/themes.ts`.

use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use chrono::{DateTime, Utc};
use maplespire_core::themes::{REPORT_HIDE_THRESHOLD, ThemeRecord, validate_publish};
use percent_encoding::percent_decode_str;
use serde_json::{Value, json, value::RawValue};
use sqlx::{PgPool, Row, postgres::PgRow};

use crate::{
    AppState,
    auth::{self, authenticate, require_org_admin},
    error, proxy,
};

/// Larger than any theme that can pass validation. Anything bigger goes to
/// Node, which reads up to 50 MB before refusing it.
const MAX_PUBLISH_BODY: usize = 4 * 1024 * 1024;

type StoredTheme = ThemeRecord<Box<RawValue>>;

pub fn routes() -> Router<AppState> {
    // Another method on these paths is Node's to answer.
    Router::new()
        .route(
            "/api/themes",
            get(list).post(publish).fallback(proxy::forward),
        )
        .route("/api/themes/{id}", get(read).fallback(proxy::forward))
        .route(
            "/api/themes/{id}/install",
            post(install).fallback(proxy::forward),
        )
        .route(
            "/api/themes/{id}/report",
            post(report).fallback(proxy::forward),
        )
}

/// The date format Node sends: JavaScript's `String(date)`, in UTC.
fn js_date(at: DateTime<Utc>) -> String {
    at.format("%a %b %d %Y %H:%M:%S GMT+0000 (Coordinated Universal Time)")
        .to_string()
}

fn from_row(row: PgRow) -> Result<StoredTheme, sqlx::Error> {
    let config: String = row.try_get("base_config")?;
    Ok(ThemeRecord {
        id: row.try_get("id")?,
        name: row.try_get("name")?,
        author: row.try_get("author")?,
        version: row.try_get("version")?,
        sdk_version: row.try_get("sdk_version")?,
        code: row.try_get("code")?,
        base_config: RawValue::from_string(config)
            .map_err(|cause| sqlx::Error::Decode(Box::new(cause)))?,
        price: row.try_get("price")?,
        installs: row.try_get("installs")?,
        created_at: js_date(row.try_get("created_at")?),
        updated_at: js_date(row.try_get("updated_at")?),
    })
}

/// `:id` from the raw path. `None` when its percent-encoding is invalid.
fn theme_id(request: &Request) -> Option<String> {
    let segment = request.uri().path().split('/').nth(3)?;
    let mut rest = segment;
    // decodeURIComponent refuses a stray '%'; percent_decode_str keeps it.
    while let Some((_, after)) = rest.split_once('%') {
        if !after.as_bytes().get(..2)?.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        rest = &after[2..];
    }
    percent_decode_str(segment)
        .decode_utf8()
        .ok()
        .map(|id| id.into_owned())
}

fn has_body(headers: &HeaderMap) -> bool {
    headers.contains_key(header::TRANSFER_ENCODING)
        || headers
            .get(header::CONTENT_LENGTH)
            .is_some_and(|length| length != "0")
}

fn failed(cause: sqlx::Error, message: &str) -> Response {
    tracing::error!(error = %cause, "{message}");
    error(StatusCode::INTERNAL_SERVER_ERROR, message)
}

async fn list(State(state): State<AppState>, request: Request) -> Response {
    if auth::needs_node(request.headers()) {
        return proxy::forward(State(state), request).await;
    }
    if let Err(refusal) = authenticate(&state, request.method(), request.headers()).await {
        return *refusal;
    }
    let themes = sqlx::query(
        "SELECT id, name, author, version, sdk_version, code, base_config::text AS base_config,
                price, installs, created_at, updated_at
         FROM theme_plugins WHERE hidden = false ORDER BY updated_at DESC LIMIT 200",
    )
    .try_map(from_row)
    .fetch_all(&state.db)
    .await;
    match themes {
        Ok(themes) => Json(maplespire_core::themes::ThemeList { themes }).into_response(),
        Err(cause) => failed(cause, "Failed to list themes"),
    }
}

async fn read(State(state): State<AppState>, request: Request) -> Response {
    let id = match theme_id(&request) {
        Some(id) if !auth::needs_node(request.headers()) => id,
        _ => return proxy::forward(State(state), request).await,
    };
    if let Err(refusal) = authenticate(&state, request.method(), request.headers()).await {
        return *refusal;
    }
    let theme = sqlx::query(
        "SELECT id, name, author, version, sdk_version, code, base_config::text AS base_config,
                price, installs, created_at, updated_at
         FROM theme_plugins WHERE id = $1",
    )
    .bind(id)
    .try_map(from_row)
    .fetch_optional(&state.db)
    .await;
    match theme {
        Ok(Some(theme)) => Json(json!({ "theme": theme })).into_response(),
        Ok(None) => error(StatusCode::NOT_FOUND, "Theme not found"),
        Err(cause) => failed(cause, "Failed to get theme"),
    }
}

/// Whether this process can read the body itself: plain JSON of a known,
/// reasonable size. Node keeps every other case, and its error messages.
fn is_plain_json(headers: &HeaderMap) -> bool {
    let text = |name| headers.get(name).and_then(|v| v.to_str().ok());
    let json = text(header::CONTENT_TYPE).is_some_and(|value| {
        let mut parts = value
            .split(';')
            .map(|part| part.trim().to_ascii_lowercase());
        parts.next().as_deref() == Some("application/json")
            && parts.all(|parameter| parameter == "charset=utf-8")
    });
    json && !headers.contains_key(header::CONTENT_ENCODING)
        && text(header::CONTENT_LENGTH)
            .and_then(|value| value.parse::<usize>().ok())
            .is_some_and(|length| length <= MAX_PUBLISH_BODY)
}

async fn publish(State(state): State<AppState>, request: Request) -> Response {
    if auth::needs_node(request.headers()) || !is_plain_json(request.headers()) {
        return proxy::forward(State(state), request).await;
    }
    let (parts, body) = request.into_parts();
    let Ok(bytes) = to_bytes(body, MAX_PUBLISH_BODY).await else {
        return error(StatusCode::BAD_REQUEST, "incomplete request body");
    };
    let body = match serde_json::from_slice::<Value>(&bytes) {
        Ok(body) if body.is_object() || body.is_array() => body,
        _ => {
            let request = Request::from_parts(parts, Body::from(bytes));
            return proxy::forward(State(state), request).await;
        }
    };

    let caller = match authenticate(&state, &Method::POST, &parts.headers).await {
        Ok(caller) => caller,
        Err(refusal) => return *refusal,
    };
    if let Err(refusal) = require_org_admin(&state, &caller).await {
        return *refusal;
    }
    let theme = match validate_publish(&body) {
        Ok(theme) => theme,
        Err(message) => return error(StatusCode::BAD_REQUEST, &message),
    };
    let saved = sqlx::query(
        "INSERT INTO theme_plugins (id, name, author, version, sdk_version, code, base_config, price)
         VALUES ($1, $2, $3, $4, $5, $6, $7::text::jsonb, $8)
         ON CONFLICT (id) DO UPDATE SET
           name = EXCLUDED.name, author = EXCLUDED.author, version = EXCLUDED.version,
           sdk_version = EXCLUDED.sdk_version, code = EXCLUDED.code,
           base_config = EXCLUDED.base_config, price = EXCLUDED.price, updated_at = NOW()
         RETURNING id, name, author, version, sdk_version, code, base_config::text AS base_config,
                   price, installs, created_at, updated_at",
    )
    .bind(theme.id)
    .bind(theme.name)
    .bind(theme.author)
    .bind(theme.version)
    .bind(theme.sdk_version)
    .bind(theme.code)
    .bind(theme.base_config.to_string())
    .bind(theme.price)
    .try_map(from_row)
    .fetch_one(&state.db)
    .await;
    match saved {
        Ok(theme) => Json(json!({ "theme": theme })).into_response(),
        Err(cause) => failed(cause, "Failed to publish theme"),
    }
}

async fn count_install(db: &PgPool, id: &str) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE theme_plugins SET installs = installs + 1 WHERE id = $1")
        .bind(id)
        .execute(db)
        .await
        .map(drop)
}

async fn count_report(db: &PgPool, id: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE theme_plugins SET reports = reports + 1, hidden = hidden OR (reports + 1) >= $2
         WHERE id = $1",
    )
    .bind(id)
    .bind(REPORT_HIDE_THRESHOLD)
    .execute(db)
    .await
    .map(drop)
}

async fn install(State(state): State<AppState>, request: Request) -> Response {
    let id = match theme_id(&request) {
        Some(id) if !auth::needs_node(request.headers()) && !has_body(request.headers()) => id,
        _ => return proxy::forward(State(state), request).await,
    };
    if let Err(refusal) = authenticate(&state, request.method(), request.headers()).await {
        return *refusal;
    }
    counted(count_install(&state.db, &id).await)
}

async fn report(State(state): State<AppState>, request: Request) -> Response {
    let id = match theme_id(&request) {
        Some(id) if !auth::needs_node(request.headers()) && !has_body(request.headers()) => id,
        _ => return proxy::forward(State(state), request).await,
    };
    if let Err(refusal) = authenticate(&state, request.method(), request.headers()).await {
        return *refusal;
    }
    counted(count_report(&state.db, &id).await)
}

/// A counter that did not move is reported in the body, not as an HTTP error.
fn counted(outcome: Result<(), sqlx::Error>) -> Response {
    if let Err(cause) = &outcome {
        tracing::error!(error = %cause, "theme counter update failed");
    }
    Json(json!({ "success": outcome.is_ok() })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn id_of(path: &str) -> Option<String> {
        theme_id(&Request::builder().uri(path).body(Body::empty()).unwrap())
    }

    #[test]
    fn theme_ids_are_percent_decoded() {
        assert_eq!(
            id_of("/api/themes/community%3Ame%3Ablue/report").unwrap(),
            "community:me:blue"
        );
        assert_eq!(id_of("/api/themes/a%zz"), None);
        assert_eq!(id_of("/api/themes/a%2"), None);
        assert_eq!(id_of("/api/themes/%ff"), None);
    }

    #[test]
    fn dates_read_like_javascript() {
        let at = DateTime::from_timestamp(1_767_225_600, 0).unwrap();
        assert_eq!(
            js_date(at),
            "Thu Jan 01 2026 00:00:00 GMT+0000 (Coordinated Universal Time)"
        );
    }

    #[test]
    fn only_plain_sized_json_is_read_here() {
        let headers = |kind: &'static str, length: &'static str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
            headers.insert(header::CONTENT_LENGTH, HeaderValue::from_static(length));
            headers
        };
        assert!(is_plain_json(&headers(
            "application/json; charset=UTF-8",
            "10"
        )));
        assert!(!is_plain_json(&headers(
            "application/json; charset=latin1",
            "10"
        )));
        assert!(!is_plain_json(&headers("text/plain", "10")));
        assert!(!is_plain_json(&headers("application/json", "99999999")));
        assert!(!is_plain_json(&HeaderMap::new()));
    }
}
