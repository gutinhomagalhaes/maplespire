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

//! Session check for the ported routes. Port of `requireAuth`
//! (`server/src/auth/middleware.ts`), the cookie code in `tokens.ts` and the
//! revocation check in `sessionEpoch.ts`.
//!
//! None of the ported paths is on Node's anonymous allowlist. A route that is
//! needs that exemption added when it is ported.

use axum::{
    Json,
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, get_current_timestamp};
use maplespire_core::session::SessionClaims;
use percent_encoding::percent_decode_str;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::{
    AppState,
    config::{AuthStage, Config},
    error,
};

/// Who is calling. `None` below stage `on`: the caller may be anonymous.
pub type Caller = Option<SessionClaims>;

/// AI tokens (`Authorization: Bearer bvr_…`) carry their own scopes, which are
/// not ported. A request with this header goes to Node.
pub fn needs_node(headers: &HeaderMap) -> bool {
    headers.contains_key(header::AUTHORIZATION)
}

/// The last cookie of that name wins, as in Node.
fn session_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|part| part.split_once('='))
        .rfind(|(key, _)| key.trim() == name)
        .map(|(_, value)| {
            let value = value.trim();
            percent_decode_str(value)
                .decode_utf8()
                .map_or_else(|_| value.to_owned(), |decoded| decoded.into_owned())
        })
        .filter(|token| !token.is_empty())
}

fn verify(token: &str, secret: &str) -> Option<SessionClaims> {
    let mut validation = Validation::new(Algorithm::HS256);
    validation.leeway = 0;
    validation.validate_nbf = true;
    validation.validate_aud = false;
    let key = DecodingKey::from_secret(secret.as_bytes()).ok()?;
    let payload = jsonwebtoken::decode::<Value>(token, &key, &validation)
        .ok()?
        .claims;
    // The library still accepts a token in the very second it expires.
    if payload.get("exp")?.as_f64()? <= get_current_timestamp() as f64 {
        return None;
    }
    SessionClaims::from_payload(&payload)
}

/// Whether nothing the session depends on was revoked since it was signed: the
/// user, the person impersonating them, the organization, and the user's access
/// to it. Read on every request, where Node may reuse an answer for 500 ms.
async fn is_current(db: &PgPool, claims: &SessionClaims) -> Result<bool, sqlx::Error> {
    let by = claims.impersonation.as_ref();
    let (user, impersonator, org, member): (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT
           COALESCE((SELECT epoch FROM auth_global_epochs WHERE user_id = $1), 1)::bigint,
           COALESCE((SELECT epoch FROM auth_global_epochs WHERE user_id = $2), 1)::bigint,
           COALESCE((SELECT epoch FROM auth_epochs WHERE org_id = $3), 1)::bigint,
           COALESCE((SELECT epoch FROM auth_user_epochs WHERE org_id = $3 AND user_id = $1), 1)::bigint",
    )
    .bind(&claims.user_id)
    .bind(by.map(|b| &b.by))
    .bind(&claims.org_id)
    .fetch_one(db)
    .await?;
    Ok(claims.global_epoch == user as f64
        && by.is_none_or(|b| b.global_epoch == impersonator as f64)
        && (claims.org_id.is_none()
            || (claims.org_epoch == org as f64 && claims.user_epoch == member as f64)))
}

/// 401 that also signs the browser out. The short-lived `_ended` cookie lets
/// the login page say why.
fn stale_session(config: &Config) -> Response {
    let name = &config.cookie_name;
    let attributes = if config.cookie_secure {
        "Path=/; HttpOnly; SameSite=Lax; Secure"
    } else {
        "Path=/; HttpOnly; SameSite=Lax"
    };
    let mut response = (
        StatusCode::UNAUTHORIZED,
        Json(json!({
            "error": "Session permissions changed; sign in again",
            "code": "session_stale"
        })),
    )
        .into_response();
    for cookie in [
        format!("{name}_ended=stale; {attributes}; Max-Age=120"),
        format!("{name}=; {attributes}; Max-Age=0; Expires=Thu, 01 Jan 1970 00:00:00 GMT"),
    ] {
        let value = HeaderValue::from_str(&cookie).expect("the cookie name is validated at boot");
        response.headers_mut().append(header::SET_COOKIE, value);
    }
    response
}

/// Admits the request or returns the refusal to send. The refusal is boxed
/// because a `Response` is large and this path is rare.
pub async fn authenticate(
    state: &AppState,
    method: &Method,
    headers: &HeaderMap,
) -> Result<Caller, Box<Response>> {
    let config = &state.config;
    let required = match config.auth_stage {
        AuthStage::Off => return Ok(None),
        AuthStage::Dual => false,
        AuthStage::On => true,
    };
    let refuse = |status, message| Err(Box::new(error(status, message)));

    let Some(token) = session_cookie(headers, &config.cookie_name) else {
        return if required {
            refuse(StatusCode::UNAUTHORIZED, "Authentication required")
        } else {
            Ok(None)
        };
    };
    let secret = config.auth_secret.as_deref().unwrap_or_default();
    let Some(claims) = verify(&token, secret) else {
        return if required {
            refuse(StatusCode::UNAUTHORIZED, "Invalid or expired session")
        } else {
            Ok(None)
        };
    };
    if required {
        match is_current(&state.db, &claims).await {
            Ok(true) => {}
            Ok(false) => return Err(Box::new(stale_session(config))),
            Err(cause) => {
                tracing::error!(error = %cause, "session check failed");
                return refuse(StatusCode::SERVICE_UNAVAILABLE, "Session check unavailable");
            }
        }
    }
    if claims.impersonation.is_some() && !method.is_safe() {
        return refuse(StatusCode::FORBIDDEN, "impersonation-read-only");
    }
    Ok(Some(claims))
}

/// Port of `requireOrgAdmin` (`server/src/rbac/workspaceGate.ts`): an admin of
/// the session's organization, or a platform admin.
pub async fn require_org_admin(state: &AppState, caller: &Caller) -> Result<(), Box<Response>> {
    let Some(claims) = caller else { return Ok(()) };
    if claims.is_platform_admin {
        return Ok(());
    }
    let allowed = match &claims.org_id {
        None => false,
        Some(org_id) => sqlx::query_as::<_, (bool,)>(
            "SELECT m.role = 'admin' AND o.status IS DISTINCT FROM 'suspended'
             FROM org_members m JOIN orgs o ON o.id = m.org_id
             WHERE m.org_id = $1 AND m.user_id = $2",
        )
        .bind(org_id)
        .bind(&claims.user_id)
        .fetch_optional(&state.db)
        .await
        .map_err(|cause| {
            tracing::error!(error = %cause, "org-admin check failed");
            Box::new(error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "access check failed",
            ))
        })?
        .is_some_and(|(admin,)| admin),
    };
    // Stage `dual` observes and does not enforce.
    if allowed || state.config.auth_stage != AuthStage::On {
        Ok(())
    } else {
        Err(Box::new(error(StatusCode::FORBIDDEN, "forbidden")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jsonwebtoken::{EncodingKey, Header, encode};

    fn sign(algorithm: Algorithm, secret: &str, exp: Option<u64>) -> String {
        let mut payload =
            json!({ "userId": "u", "orgId": "o", "isPlatformAdmin": false, "epoch": 1 });
        if let Some(exp) = exp {
            payload["exp"] = json!(exp);
        }
        let key = EncodingKey::from_secret(secret.as_bytes()).unwrap();
        encode(&Header::new(algorithm), &payload, &key).unwrap()
    }

    #[test]
    fn verifies_only_live_hs256_tokens_signed_with_our_secret() {
        let now = get_current_timestamp();
        assert!(verify(&sign(Algorithm::HS256, "s", Some(now + 60)), "s").is_some());
        assert!(verify(&sign(Algorithm::HS256, "other", Some(now + 60)), "s").is_none());
        assert!(verify(&sign(Algorithm::HS512, "s", Some(now + 60)), "s").is_none());
        assert!(verify(&sign(Algorithm::HS256, "s", Some(now)), "s").is_none());
        assert!(verify(&sign(Algorithm::HS256, "s", None), "s").is_none());
        assert!(verify("not.a.token", "s").is_none());
    }

    #[test]
    fn reads_the_last_cookie_with_the_exact_name() {
        let mut headers = HeaderMap::new();
        headers.append(
            header::COOKIE,
            HeaderValue::from_static("xsession=no; session=one"),
        );
        headers.append(
            header::COOKIE,
            HeaderValue::from_static("session=t%77o; broken"),
        );
        assert_eq!(session_cookie(&headers, "session").as_deref(), Some("two"));
        assert_eq!(session_cookie(&headers, "sess"), None);
        headers.append(header::COOKIE, HeaderValue::from_static("session="));
        assert_eq!(session_cookie(&headers, "session"), None);
    }
}
