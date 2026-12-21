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

//! Settings from the environment. The names shared with the Node server mean
//! the same thing here, so both processes can be given the same values.

use std::{collections::HashMap, path::PathBuf, time::Duration};

use sqlx::postgres::{PgConnectOptions, PgPoolOptions, PgSslMode};
use url::Url;

/// Rollout stage of authentication (`docs/auth-setup.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthStage {
    Off,
    Dual,
    On,
}

#[derive(Debug)]
pub struct Config {
    pub bind_address: String,
    pub port: u16,
    /// Origin of the Node server, without a trailing slash.
    pub node_url: String,
    /// Built front end, served under `/rust/`. Unset: not served.
    pub web_dist: Option<PathBuf>,
    pub auth_stage: AuthStage,
    pub auth_secret: Option<String>,
    pub cookie_name: String,
    pub cookie_secure: bool,
    pub app_origin: String,
    pub production: bool,
    pub database: PgConnectOptions,
    pub pool: PgPoolOptions,
}

type Env = HashMap<String, String>;

fn set<'a>(env: &'a Env, name: &str) -> Option<&'a str> {
    env.get(name).map(String::as_str).filter(|v| !v.is_empty())
}

fn positive(env: &Env, name: &str, default: u64) -> u64 {
    set(env, name)
        .and_then(|v| v.parse().ok())
        .filter(|n| *n > 0)
        .unwrap_or(default)
}

impl Config {
    pub fn from_env(env: &Env) -> Result<Self, String> {
        let production = set(env, "NODE_ENV") == Some("production");
        // Node reads an unknown value as "off". Here it stops the boot: a typo
        // must not open the ported routes.
        let auth_stage = match set(env, "AUTH") {
            None | Some("off") => AuthStage::Off,
            Some("dual") => AuthStage::Dual,
            Some("on") => AuthStage::On,
            Some(other) => return Err(format!("AUTH must be off, dual or on (got {other:?})")),
        };
        let auth_secret = set(env, "AUTH_SECRET").map(str::to_owned);
        if auth_stage != AuthStage::Off && auth_secret.is_none() {
            return Err("AUTH_SECRET is required unless AUTH is off".into());
        }
        if production && auth_stage != AuthStage::On {
            return Err("AUTH must be on in production".into());
        }

        let cookie_name = set(env, "AUTH_COOKIE_NAME").unwrap_or("maplespire_session");
        if cookie_name.len() > 64
            || !cookie_name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(format!(
                "AUTH_COOKIE_NAME is not a valid name (got {cookie_name:?})"
            ));
        }

        let app_url = Url::parse(set(env, "APP_URL").unwrap_or("http://localhost:5173")).ok();
        let cookie_secure = match set(env, "AUTH_COOKIE_SECURE") {
            Some("on") => true,
            Some("off") => false,
            _ => app_url.as_ref().is_some_and(|url| url.scheme() == "https"),
        };

        let node_url = set(env, "NODE_API_URL").unwrap_or("http://127.0.0.1:3001");
        let parsed = Url::parse(node_url).map_err(|e| format!("NODE_API_URL: {e}"))?;
        if parsed.scheme() != "http" || parsed.path() != "/" || parsed.query().is_some() {
            return Err("NODE_API_URL must be a plain http:// origin".into());
        }

        Ok(Self {
            bind_address: set(env, "BIND_ADDRESS").unwrap_or("0.0.0.0").to_owned(),
            port: match set(env, "PORT") {
                None => 3002,
                Some(port) => port
                    .parse()
                    .map_err(|_| format!("PORT is not a port: {port:?}"))?,
            },
            node_url: node_url.trim_end_matches('/').to_owned(),
            web_dist: set(env, "WEB_DIST").map(PathBuf::from),
            auth_stage,
            auth_secret,
            cookie_name: cookie_name.to_owned(),
            cookie_secure,
            app_origin: app_url.map_or_else(
                || "http://localhost:5173".to_owned(),
                |url| url.origin().ascii_serialization(),
            ),
            production,
            database: database(env)?,
            pool: PgPoolOptions::new()
                .max_connections(positive(env, "DB_POOL_MAX", 10).min(1_000) as u32)
                .idle_timeout(Duration::from_millis(positive(
                    env,
                    "DB_IDLE_TIMEOUT_MS",
                    30_000,
                )))
                .acquire_timeout(Duration::from_millis(positive(
                    env,
                    "DB_CONNECTION_TIMEOUT_MS",
                    10_000,
                ))),
        })
    }
}

fn database(env: &Env) -> Result<PgConnectOptions, String> {
    let ssl = match set(env, "DB_SSL_MODE").map(str::to_lowercase).as_deref() {
        None | Some("disable") => PgSslMode::Disable,
        // Node verifies the certificate and host for both values.
        Some("require" | "verify-full") => PgSslMode::VerifyFull,
        Some(other) => return Err(format!("Unsupported DB_SSL_MODE: {other}")),
    };
    let options = match set(env, "DATABASE_URL") {
        // The URL carries a password: never echo it in the error.
        Some(url) if !url.starts_with("postgres://") && !url.starts_with("postgresql://") => {
            return Err("DATABASE_URL must start with postgres://".into());
        }
        Some(url) => {
            let options: PgConnectOptions = url
                .parse()
                .map_err(|_| "DATABASE_URL is not a valid Postgres URL")?;
            if url.contains("sslmode=") {
                return Ok(options.application_name("maplespire-rust"));
            }
            options
        }
        None => PgConnectOptions::new_without_pgpass()
            .host(set(env, "DB_HOST").unwrap_or("localhost"))
            .port(
                u16::try_from(positive(env, "DB_PORT", 5432))
                    .map_err(|_| "DB_PORT is not a port")?,
            )
            .database(set(env, "DB_NAME").unwrap_or("maplespire"))
            .username(set(env, "DB_USER").unwrap_or("maplespire"))
            .password(set(env, "DB_PASSWORD").unwrap_or("maplespire")),
    };
    Ok(options.ssl_mode(ssl).application_name("maplespire-rust"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(pairs: &[(&str, &str)]) -> Result<Config, String> {
        Config::from_env(
            &pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        )
    }

    #[test]
    fn defaults_match_a_local_stack() {
        let config = load(&[]).unwrap();
        assert_eq!(config.auth_stage, AuthStage::Off);
        assert_eq!(config.node_url, "http://127.0.0.1:3001");
        assert!(!config.cookie_secure);
    }

    #[test]
    fn refuses_settings_that_would_weaken_authentication() {
        assert!(load(&[("AUTH", "On")]).is_err());
        assert!(load(&[("AUTH", "on")]).is_err());
        assert!(load(&[("NODE_ENV", "production")]).is_err());
        assert!(load(&[("AUTH_COOKIE_NAME", "a b")]).is_err());
        assert!(
            load(&[
                ("NODE_ENV", "production"),
                ("AUTH", "on"),
                ("AUTH_SECRET", "s")
            ])
            .is_ok()
        );
    }

    #[test]
    fn cookie_is_secure_when_the_app_is_https() {
        assert!(
            load(&[("APP_URL", "https://app.example")])
                .unwrap()
                .cookie_secure
        );
        assert!(
            !load(&[
                ("APP_URL", "https://app.example"),
                ("AUTH_COOKIE_SECURE", "off")
            ])
            .unwrap()
            .cookie_secure
        );
    }

    #[test]
    fn a_bad_database_url_is_not_echoed() {
        let error = load(&[("DATABASE_URL", "nonsense://u:hunter2@h")]).unwrap_err();
        assert!(!error.contains("hunter2"));
    }
}
