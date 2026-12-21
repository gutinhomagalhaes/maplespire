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

//! Session claims carried by the `maplespire_session` cookie. Port of the
//! payload checks in `server/src/auth/tokens.ts`.

use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub struct Impersonation {
    /// The platform admin who is viewing the app as someone else.
    pub by: String,
    pub global_epoch: f64,
}

/// Epochs are the revocation counters pinned when the session was signed. A
/// cookie that predates one has no value for it, which reads as 1.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionClaims {
    pub user_id: String,
    pub org_id: Option<String>,
    pub is_platform_admin: bool,
    pub org_epoch: f64,
    pub user_epoch: f64,
    pub global_epoch: f64,
    pub impersonation: Option<Impersonation>,
}

fn epoch(payload: &Value, key: &str) -> Option<f64> {
    match payload.get(key) {
        None => Some(1.0),
        Some(value) => value.as_f64(),
    }
}

impl SessionClaims {
    /// `None` when any field has the wrong shape: a malformed marker rejects
    /// the whole session instead of being dropped.
    pub fn from_payload(payload: &Value) -> Option<Self> {
        Some(Self {
            user_id: payload.get("userId")?.as_str()?.to_owned(),
            org_id: match payload.get("orgId")? {
                Value::Null => None,
                value => Some(value.as_str()?.to_owned()),
            },
            is_platform_admin: payload.get("isPlatformAdmin")?.as_bool()?,
            org_epoch: payload.get("epoch")?.as_f64()?,
            user_epoch: epoch(payload, "uepoch")?,
            global_epoch: epoch(payload, "gepoch")?,
            impersonation: match payload.get("imp") {
                None => None,
                Some(imp) => Some(Impersonation {
                    by: imp.get("by")?.as_str()?.to_owned(),
                    global_epoch: epoch(imp, "gepoch")?,
                }),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn old_cookies_read_missing_epochs_as_one() {
        let claims = SessionClaims::from_payload(
            &json!({ "userId": "u", "orgId": null, "isPlatformAdmin": false, "epoch": 3 }),
        )
        .unwrap();
        assert_eq!(
            (claims.org_epoch, claims.user_epoch, claims.global_epoch),
            (3.0, 1.0, 1.0)
        );
        assert_eq!(claims.org_id, None);
    }

    #[test]
    fn malformed_payloads_are_refused() {
        let valid = json!({ "userId": "u", "orgId": "o", "isPlatformAdmin": false, "epoch": 1 });
        for (key, value) in [
            ("userId", json!(1)),
            ("orgId", json!(1)),
            ("isPlatformAdmin", json!("true")),
            ("epoch", json!("1")),
            ("uepoch", json!(null)),
            ("gepoch", json!("1")),
            ("imp", json!(null)),
            ("imp", json!({})),
            ("imp", json!({ "by": "a", "gepoch": "1" })),
        ] {
            let mut payload = valid.clone();
            payload[key] = value;
            assert_eq!(SessionClaims::from_payload(&payload), None, "{key}");
        }
        let mut missing_org = valid;
        missing_org.as_object_mut().unwrap().remove("orgId");
        assert_eq!(SessionClaims::from_payload(&missing_org), None);
    }
}
