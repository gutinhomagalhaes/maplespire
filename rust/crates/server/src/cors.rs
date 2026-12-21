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

//! The CORS headers of `server/src/index.ts`. Preflight requests are not a
//! ported method, so Node answers them.

use axum::{
    extract::{Request, State},
    http::{HeaderValue, header},
    middleware::Next,
    response::Response,
};

use crate::{AppState, config::Config};

const EXPOSED: HeaderValue = HeaderValue::from_static(
    "Server-Timing,X-Read-Model-Generation,X-Read-Model-Render-Cache,X-Read-Model-Render-Bytes",
);

/// `^https?://localhost(:\d+)?$`
fn is_localhost(origin: &str) -> bool {
    let rest = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"));
    match rest.and_then(|r| r.strip_prefix("localhost")) {
        Some("") => true,
        Some(port) => port
            .strip_prefix(':')
            .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())),
        None => false,
    }
}

/// Only the app may make cookie-bearing calls. Any other origin gets `*`,
/// which browsers refuse to combine with credentials.
fn allowed_origin(config: &Config, origin: &HeaderValue) -> HeaderValue {
    let trusted = origin
        .to_str()
        .is_ok_and(|o| o == config.app_origin || (!config.production && is_localhost(o)));
    if trusted {
        origin.clone()
    } else {
        HeaderValue::from_static("*")
    }
}

pub async fn apply(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let method = request.method().clone();
    let allow = request
        .headers()
        .get(header::ORIGIN)
        .map(|origin| allowed_origin(&state.config, origin));
    let mut response = next.run(request).await;
    // A request handed over to Node comes back with these headers already set.
    let headers = response.headers_mut();
    if method == axum::http::Method::OPTIONS
        || headers.contains_key(header::ACCESS_CONTROL_ALLOW_CREDENTIALS)
    {
        return response;
    }
    if allow.as_ref().is_none_or(|value| value != "*") {
        headers.append(header::VARY, HeaderValue::from_static("Origin"));
    }
    if let Some(value) = allow {
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, value);
    }
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
        HeaderValue::from_static("true"),
    );
    headers.insert(header::ACCESS_CONTROL_EXPOSE_HEADERS, EXPOSED);
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn localhost_is_matched_whole() {
        for ok in ["http://localhost", "https://localhost:5173"] {
            assert!(is_localhost(ok), "{ok}");
        }
        for bad in [
            "http://localhost.evil.test",
            "http://localhost:",
            "http://localhost:80x",
            "ftp://localhost",
        ] {
            assert!(!is_localhost(bad), "{bad}");
        }
    }
}
