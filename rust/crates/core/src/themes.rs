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

//! Community themes: wire format and publish rules. Port of `server/src/themes.ts`.
//!
//! A theme's `code` is JavaScript written by users. The server stores and serves
//! it and never runs it; only the browser's worker sandbox does.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::version::is_semver;

pub const MAX_CODE: usize = 200_000;
pub const MAX_CONFIG: usize = 200_000;
/// Reports after which a theme leaves the gallery.
pub const REPORT_HIDE_THRESHOLD: i32 = 5;

/// `C` is the base config: a parsed `Value` in the browser, raw JSON text on
/// the server, which only passes it through.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemeRecord<C = Value> {
    pub id: String,
    pub name: String,
    pub author: String,
    pub version: String,
    pub sdk_version: String,
    pub code: String,
    pub base_config: C,
    pub price: i32,
    pub installs: i32,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ThemeList<C = Value> {
    pub themes: Vec<ThemeRecord<C>>,
}

/// A publish request that passed [`validate_publish`].
#[derive(Debug, Clone, PartialEq)]
pub struct PublishTheme {
    pub id: String,
    pub name: String,
    pub author: String,
    pub version: String,
    pub sdk_version: String,
    pub code: String,
    pub base_config: Value,
    pub price: i32,
}

/// JavaScript's `string.length`: UTF-16 units, not bytes or characters.
fn js_length(value: &str) -> usize {
    value.encode_utf16().count()
}

/// `/^community:[\w:-]+$/`
fn is_community_id(id: &str) -> bool {
    id.strip_prefix("community:").is_some_and(|rest| {
        !rest.is_empty()
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b':' | b'-'))
    })
}

fn text(body: &Value, key: &str, accept: impl Fn(&str) -> bool) -> Option<String> {
    body.get(key)
        .and_then(Value::as_str)
        .filter(|s| accept(s))
        .map(str::to_owned)
}

/// The first broken rule is the message the client shows, so both the order and
/// the wording match the TypeScript server.
pub fn validate_publish(body: &Value) -> Result<PublishTheme, String> {
    if !body.is_object() && !body.is_array() {
        return Err("invalid body".into());
    }
    let short = |s: &str| !s.is_empty() && js_length(s) <= 80;
    let id = text(body, "id", is_community_id)
        .ok_or(r#"id must look like "community:<author>:<slug>""#)?;
    let name = text(body, "name", short).ok_or("name required (<= 80 chars)")?;
    let author = text(body, "author", short).ok_or("author required (<= 80 chars)")?;
    let version = text(body, "version", is_semver).ok_or("version must be semver")?;
    let sdk_version = text(body, "sdkVersion", is_semver).ok_or("sdkVersion must be semver")?;
    let code = text(body, "code", |s| !s.is_empty() && js_length(s) <= MAX_CODE)
        .ok_or_else(|| format!("code required (<= {MAX_CODE} chars)"))?;
    let base_config = body
        .get("baseConfig")
        .filter(|v| v.is_object() || v.is_array())
        .ok_or("baseConfig required")?;
    if js_length(&base_config.to_string()) > MAX_CONFIG {
        return Err("baseConfig too large".into());
    }
    let price = match body.get("price") {
        None => 0,
        // `as_f64`, because JavaScript reads 5.0 as the integer 5.
        Some(value) => value
            .as_f64()
            .filter(|n| n.fract() == 0.0 && (0.0..=100_000.0).contains(n))
            .ok_or("price must be an integer between 0 and 100000")? as i32,
    };
    Ok(PublishTheme {
        id,
        name,
        author,
        version,
        sdk_version,
        code,
        base_config: base_config.clone(),
        price,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn valid() -> Value {
        json!({
            "id": "community:me:blue", "name": "Blue", "author": "me", "version": "1.0.0",
            "sdkVersion": "1.0.0", "code": "export default {}", "baseConfig": {}
        })
    }

    fn with(key: &str, value: Value) -> Result<PublishTheme, String> {
        let mut body = valid();
        body[key] = value;
        validate_publish(&body)
    }

    #[test]
    fn accepts_a_valid_theme_and_defaults_the_price() {
        assert_eq!(validate_publish(&valid()).unwrap().price, 0);
        assert_eq!(with("price", json!(5.0)).unwrap().price, 5);
    }

    #[test]
    fn rejects_each_broken_field() {
        let cases = [
            ("id", json!("official:blue"), "id must"),
            ("id", json!("community:"), "id must"),
            ("id", json!("community:é"), "id must"),
            ("name", json!(""), "name"),
            ("author", json!(3), "author"),
            ("version", json!("1"), "version"),
            ("sdkVersion", json!(null), "sdkVersion"),
            ("code", json!("x".repeat(MAX_CODE + 1)), "code"),
            ("baseConfig", json!("x"), "baseConfig required"),
            (
                "baseConfig",
                json!({ "k": "x".repeat(MAX_CONFIG) }),
                "baseConfig too large",
            ),
            ("price", json!(-1), "price"),
            ("price", json!(1.5), "price"),
            ("price", json!(100_001), "price"),
            ("price", json!(null), "price"),
        ];
        for (key, value, message) in cases {
            let error = with(key, value.clone()).unwrap_err();
            assert!(error.starts_with(message), "{key}: {error}");
        }
        assert_eq!(validate_publish(&json!(null)).unwrap_err(), "invalid body");
    }

    #[test]
    fn lengths_count_utf16_units() {
        assert!(with("name", json!("é".repeat(80))).is_ok());
        assert!(with("name", json!("🎨".repeat(40))).is_ok());
        assert!(with("name", json!("🎨".repeat(41))).is_err());
    }
}
