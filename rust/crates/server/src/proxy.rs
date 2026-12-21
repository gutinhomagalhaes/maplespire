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

//! Passes a request to the Node server and streams the answer back.

use std::time::Duration;

use axum::{
    body::Body,
    extract::{Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use hyper_util::{
    client::legacy::{Client, connect::HttpConnector},
    rt::{TokioExecutor, TokioIo},
};

use crate::{AppState, error};

#[derive(Clone)]
pub struct Upstream {
    client: Client<HttpConnector, Body>,
    origin: String,
}

impl Upstream {
    pub fn new(origin: String) -> Self {
        let mut connector = HttpConnector::new();
        connector.set_connect_timeout(Some(Duration::from_secs(5)));
        connector.set_nodelay(true);
        let client = Client::builder(TokioExecutor::new())
            // Node closes an idle connection after 5 s. Dropping it first
            // avoids sending a request on a connection that is closing.
            .pool_idle_timeout(Duration::from_secs(4))
            .pool_timer(hyper_util::rt::TokioTimer::new())
            .build(connector);
        Self { client, origin }
    }
}

/// Headers that describe one connection, not the message (RFC 9110, 7.6.1).
const HOP_BY_HOP: [HeaderName; 6] = [
    header::CONNECTION,
    header::PROXY_AUTHENTICATE,
    header::PROXY_AUTHORIZATION,
    header::TE,
    header::TRANSFER_ENCODING,
    header::UPGRADE,
];

/// Removes hop-by-hop headers and returns the protocol being upgraded to.
fn strip_hop_by_hop(headers: &mut HeaderMap) -> Option<HeaderValue> {
    let named: Vec<String> = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(|name| name.trim().to_ascii_lowercase())
        .collect();
    let upgrade = named
        .iter()
        .any(|name| name == "upgrade")
        .then(|| headers.get(header::UPGRADE).cloned())
        .flatten();
    for name in named {
        headers.remove(name);
    }
    for name in HOP_BY_HOP {
        headers.remove(name);
    }
    headers.remove("keep-alive");
    upgrade
}

fn restore_upgrade(headers: &mut HeaderMap, protocol: HeaderValue) {
    headers.insert(header::CONNECTION, HeaderValue::from_static("upgrade"));
    headers.insert(header::UPGRADE, protocol);
}

pub async fn forward(State(state): State<AppState>, mut request: Request) -> Response {
    let path = request.uri().path_and_query().map_or("/", |p| p.as_str());
    let Ok(uri) = format!("{}{path}", state.node.origin).parse::<Uri>() else {
        return error(StatusCode::BAD_REQUEST, "invalid request path");
    };
    *request.uri_mut() = uri;
    *request.version_mut() = axum::http::Version::HTTP_11;

    let upgrade = strip_hop_by_hop(request.headers_mut());
    let client_side = upgrade.map(|protocol| {
        restore_upgrade(request.headers_mut(), protocol);
        hyper::upgrade::on(&mut request)
    });

    let mut response = match state.node.client.request(request).await {
        Ok(response) => response,
        Err(cause) => {
            tracing::error!(error = %cause, "Node server unreachable");
            return error(StatusCode::BAD_GATEWAY, "upstream unavailable");
        }
    };

    let protocol = strip_hop_by_hop(response.headers_mut());
    if response.status() == StatusCode::SWITCHING_PROTOCOLS {
        let (Some(client_side), Some(protocol)) = (client_side, protocol) else {
            return error(StatusCode::BAD_GATEWAY, "unexpected protocol upgrade");
        };
        let node_side = hyper::upgrade::on(&mut response);
        restore_upgrade(response.headers_mut(), protocol);
        tokio::spawn(async move {
            match tokio::try_join!(client_side, node_side) {
                Ok((client, node)) => {
                    // An abrupt close is how most sockets end; nothing to report.
                    let _ = tokio::io::copy_bidirectional(
                        &mut TokioIo::new(client),
                        &mut TokioIo::new(node),
                    )
                    .await;
                }
                Err(cause) => tracing::warn!(error = %cause, "WebSocket upgrade failed"),
            }
        });
    }
    response.map(Body::new).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hop_by_hop_headers_are_removed_including_the_named_ones() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::CONNECTION,
            HeaderValue::from_static("close, X-Private"),
        );
        headers.insert("x-private", HeaderValue::from_static("1"));
        headers.insert("keep-alive", HeaderValue::from_static("5"));
        headers.insert(header::COOKIE, HeaderValue::from_static("a=b"));
        assert_eq!(strip_hop_by_hop(&mut headers), None);
        assert_eq!(headers.len(), 1);
        assert!(headers.contains_key(header::COOKIE));
    }

    #[test]
    fn an_upgrade_needs_the_connection_header() {
        let mut headers = HeaderMap::new();
        headers.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
        assert_eq!(strip_hop_by_hop(&mut headers), None);
        headers.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
        headers.insert(header::CONNECTION, HeaderValue::from_static("Upgrade"));
        assert_eq!(strip_hop_by_hop(&mut headers).unwrap(), "websocket");
    }
}
