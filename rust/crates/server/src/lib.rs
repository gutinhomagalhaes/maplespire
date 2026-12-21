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

//! The MapleSpire API in Rust, one route group at a time.
//!
//! This process stands in front of the Node server. A route listed in
//! [`router`] is answered here; every other request, WebSockets included, is
//! passed to Node unchanged. Porting a route group means adding it here, and
//! nothing else in the deployment moves.

pub mod auth;
pub mod config;
pub mod cors;
pub mod proxy;
pub mod themes;

use std::sync::Arc;

use axum::{
    Json, Router,
    http::{HeaderValue, StatusCode, header},
    middleware,
    response::{IntoResponse, Response},
    routing::get,
};
use serde_json::json;
use sqlx::PgPool;
use tower_http::{
    compression::CompressionLayer, services::ServeDir, set_header::SetResponseHeaderLayer,
};

use config::Config;
use proxy::Upstream;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub db: PgPool,
    pub node: Upstream,
}

/// `{"error": message}`, the error shape of the whole API.
pub(crate) fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

pub fn router(state: AppState) -> Router {
    // CORS and gzip wrap only the ported routes: Node applies its own.
    let ported = themes::routes()
        .layer(middleware::from_fn_with_state(state.clone(), cors::apply))
        .layer(CompressionLayer::new());

    let mut app = Router::new()
        .merge(ported)
        // This process only. `/api/health` still reports on Node.
        .route(
            "/rust/health",
            get(|| async { Json(json!({ "status": "ok" })) }),
        );

    if let Some(dir) = &state.config.web_dist {
        // The file names carry no hash, so a browser must ask before reusing
        // one; otherwise it could pair an old script with a new module.
        let files = Router::new()
            .fallback_service(ServeDir::new(dir))
            .layer(SetResponseHeaderLayer::overriding(
                header::CACHE_CONTROL,
                HeaderValue::from_static("no-cache"),
            ))
            .layer(CompressionLayer::new());
        app = app.nest_service("/rust", files);
    }

    app.fallback(proxy::forward).with_state(state)
}
