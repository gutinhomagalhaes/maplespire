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

//! Community theme gallery: browse and report.
//!
//! Installing stays in the React theme shop. It changes that app's in-memory
//! theme registry, and the preview runs theme code in its worker sandbox.

use leptos::{prelude::*, task::spawn_local};
use maplespire_core::{themes::ThemeRecord, version::is_sdk_compatible};

use crate::{
    api::{self, ApiError},
    i18n::Language,
};

/// The backdrop React uses when a theme sets none.
const DEFAULT_BACKDROP: &str = "#0b1220";

fn backdrop(theme: &ThemeRecord) -> String {
    theme
        .base_config
        .pointer("/canvas/bg")
        .and_then(|value| value.as_str())
        .unwrap_or(DEFAULT_BACKDROP)
        .to_owned()
}

#[component]
pub fn GalleryPage() -> impl IntoView {
    let language = expect_context::<Language>();
    let themes = LocalResource::new(api::themes);
    let notice = RwSignal::new(None::<String>);

    let report = Callback::new(move |(id, name): (String, String)| {
        let question = language.with("shop.communityGallery.confirmReport", "name", &name);
        if !window().confirm_with_message(&question).unwrap_or(false) {
            return;
        }
        spawn_local(async move {
            let message = match api::report(&id).await {
                Ok(()) => {
                    themes.refetch();
                    language.with("shop.communityGallery.reportedNotice", "name", &name)
                }
                Err(_) => language.text("gallery.reportFailed"),
            };
            notice.set(Some(message));
        });
    });

    view! {
        <header>
            <a class="back" href="/app">
                {language.text("gallery.backToEditor")}
            </a>
            <h1>{language.text("gallery.heading")}</h1>
            <p>{language.text("gallery.intro")}</p>
        </header>
        <main>
            <p class="notice" role="status">
                {notice}
            </p>
            {move || match themes.get() {
                None => {
                    view! {
                        <p class="state">{language.text("shop.communityGallery.loadingGallery")}</p>
                    }
                        .into_any()
                }
                Some(Err(ApiError::SignedOut)) => {
                    view! {
                        <div class="state">
                            <p>{language.text("gallery.signInNeeded")}</p>
                            <a class="button" href="/login">
                                {language.text("gallery.signIn")}
                            </a>
                        </div>
                    }
                        .into_any()
                }
                Some(Err(ApiError::Unavailable)) => {
                    view! {
                        <div class="state">
                            <p>{language.text("gallery.offline")}</p>
                            <button class="button" on:click=move |_| themes.refetch()>
                                {language.text("gallery.retry")}
                            </button>
                        </div>
                    }
                        .into_any()
                }
                Some(Ok(list)) if list.is_empty() => {
                    view! { <p class="state">{language.text("gallery.empty")}</p> }.into_any()
                }
                Some(Ok(list)) => {
                    let cards = list
                        .into_iter()
                        .map(|theme| view! { <ThemeCard theme report /> })
                        .collect_view();
                    view! { <ul class="grid">{cards}</ul> }.into_any()
                }
            }}
        </main>
    }
}

#[component]
fn ThemeCard(theme: ThemeRecord, report: Callback<(String, String)>) -> impl IntoView {
    let language = expect_context::<Language>();
    let price = if theme.price > 0 {
        language.with("gallery.price", "price", &theme.price.to_string())
    } else {
        language.text("gallery.free")
    };
    let subject = (theme.id.clone(), theme.name.clone());
    let report_label = language.text("shop.communityCard.reportTitle");

    view! {
        <li class="card">
            // Theme authors choose this value. `background-color` accepts a
            // colour only, so it cannot make the browser fetch a URL.
            <div class="swatch" style:background-color=backdrop(&theme)></div>
            <div class="details">
                <h2>{theme.name.clone()}</h2>
                <p>{language.with("shop.communityCard.byAuthor", "author", &theme.author)}</p>
                <p class="facts">
                    <span>{language.with("gallery.version", "version", &theme.version)}</span>
                    <span>{price}</span>
                    <span>
                        {language.with("gallery.installs", "count", &theme.installs.to_string())}
                    </span>
                </p>
                {(!is_sdk_compatible(&theme.sdk_version))
                    .then(|| {
                        view! {
                            <p class="warning">
                                {language.text("shop.communityGallery.needsNewerApp")}
                            </p>
                        }
                    })}
                <button
                    class="report"
                    aria-label=format!("{report_label}: {}", theme.name)
                    on:click=move |_| report.run(subject.clone())
                >
                    {report_label.clone()}
                </button>
            </div>
        </li>
    }
}
