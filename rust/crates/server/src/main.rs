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

use std::{sync::Arc, time::Duration};

use maplespire_server::{AppState, config::Config, proxy::Upstream, router};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    signal,
    sync::watch,
};

async fn stop_requested() {
    #[cfg(unix)]
    {
        let mut terminate = signal::unix::signal(signal::unix::SignalKind::terminate())
            .expect("SIGTERM handler can be installed");
        tokio::select! {
            _ = terminate.recv() => {}
            _ = signal::ctrl_c() => {}
        }
    }
    #[cfg(not(unix))]
    let _ = signal::ctrl_c().await;
}

/// `maplespire-server health`: the container's probe, since its image has no
/// shell or HTTP client.
async fn probe() -> Result<(), Box<dyn std::error::Error>> {
    let port = std::env::var("PORT").unwrap_or_else(|_| "3002".into());
    let mut stream = TcpStream::connect(format!("127.0.0.1:{port}")).await?;
    stream
        .write_all(b"GET /rust/health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await?;
    if answer.starts_with("HTTP/1.1 200 ") {
        Ok(())
    } else {
        Err("unhealthy".into())
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args().nth(1).as_deref() == Some("health") {
        return probe().await;
    }
    tracing_subscriber::fmt().init();

    let config = Config::from_env(&std::env::vars().collect())?;
    let address = format!("{}:{}", config.bind_address, config.port);
    let state = AppState {
        // Lazy: Node creates the tables, and the proxied routes must work even
        // while the database does not answer.
        db: config
            .pool
            .clone()
            .connect_lazy_with(config.database.clone()),
        node: Upstream::new(config.node_url.clone()),
        config: Arc::new(config),
    };
    let listener = TcpListener::bind(&address).await?;
    tracing::info!(%address, node = %state.config.node_url, "listening");

    let (stopping, mut stopped) = watch::channel(false);
    let server = axum::serve(listener, router(state)).with_graceful_shutdown(async move {
        stop_requested().await;
        let _ = stopping.send(true);
    });
    tokio::select! {
        result = server => result?,
        // Event streams never end by themselves, so draining has a limit.
        () = async {
            let _ = stopped.wait_for(|stop| *stop).await;
            tokio::time::sleep(Duration::from_secs(20)).await;
        } => tracing::warn!("closing connections still open after 20 s"),
    }
    Ok(())
}
