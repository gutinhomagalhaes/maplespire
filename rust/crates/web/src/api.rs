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

//! Calls to the API, on the same origin so the session cookie goes along.

use gloo_net::http::{Request, Response};
use maplespire_core::themes::{ThemeList, ThemeRecord};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiError {
    /// The session is missing or has ended.
    SignedOut,
    Unavailable,
}

fn check(response: Result<Response, gloo_net::Error>) -> Result<Response, ApiError> {
    match response {
        Ok(response) if response.ok() => Ok(response),
        Ok(response) if response.status() == 401 => Err(ApiError::SignedOut),
        _ => Err(ApiError::Unavailable),
    }
}

pub async fn themes() -> Result<Vec<ThemeRecord>, ApiError> {
    check(Request::get("/api/themes").send().await)?
        .json::<ThemeList>()
        .await
        .map(|list| list.themes)
        .map_err(|_| ApiError::Unavailable)
}

pub async fn report(id: &str) -> Result<(), ApiError> {
    let id = String::from(js_sys::encode_uri_component(id));
    check(
        Request::post(&format!("/api/themes/{id}/report"))
            .send()
            .await,
    )
    .map(drop)
}
