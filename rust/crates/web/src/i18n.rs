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

//! Texts in English and French. The React app's own files are compiled in, so
//! a ported screen keeps its translations; `locales/` holds the new texts.

use std::sync::LazyLock;

use serde_json::Value;

/// The key and values `src/lib/i18n/index.ts` uses.
const STORAGE_KEY: &str = "maplespire:language";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    English,
    French,
}

type Texts = [Value; 2];

fn parse(files: [&str; 2]) -> Texts {
    files.map(|file| serde_json::from_str(file).expect("locale files are valid JSON"))
}

static ENGLISH: LazyLock<Texts> = LazyLock::new(|| {
    parse([
        include_str!("../locales/en.json"),
        include_str!("../../../../src/lib/i18n/locales/en/shop.json"),
    ])
});
static FRENCH: LazyLock<Texts> = LazyLock::new(|| {
    parse([
        include_str!("../locales/fr.json"),
        include_str!("../../../../src/lib/i18n/locales/fr/shop.json"),
    ])
});

impl Language {
    /// `fr`, `fr-CA`… is French; everything else is English.
    fn from_tag(tag: &str) -> Self {
        match tag.to_ascii_lowercase().split('-').next() {
            Some("fr") => Self::French,
            _ => Self::English,
        }
    }

    /// The choice made in the app, or else the browser's language.
    pub fn detect() -> Self {
        let window = leptos::prelude::window();
        let stored = window
            .local_storage()
            .ok()
            .flatten()
            .and_then(|storage| storage.get_item(STORAGE_KEY).ok().flatten());
        Self::from_tag(
            &stored
                .or_else(|| window.navigator().language())
                .unwrap_or_default(),
        )
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::French => "fr",
        }
    }

    /// The text at a dotted path. An unknown path returns the path itself.
    pub fn text(self, path: &str) -> String {
        let texts = match self {
            Self::English => &*ENGLISH,
            Self::French => &*FRENCH,
        };
        texts
            .iter()
            .find_map(|file| {
                path.split('.')
                    .try_fold(file, |node, key| node.get(key))?
                    .as_str()
            })
            .unwrap_or(path)
            .to_owned()
    }

    /// [`Self::text`] with one `{{name}}` filled in.
    pub fn with(self, path: &str, name: &str, value: &str) -> String {
        self.text(path).replace(&format!("{{{{{name}}}}}"), value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collapses_regional_tags() {
        assert_eq!(Language::from_tag("fr-CA"), Language::French);
        assert_eq!(Language::from_tag("FR"), Language::French);
        assert_eq!(Language::from_tag("pt-BR"), Language::English);
        assert_eq!(Language::from_tag(""), Language::English);
    }

    #[test]
    fn every_text_used_exists_in_both_languages() {
        let source = include_str!("gallery.rs");
        let used: Vec<&str> = source
            .split('"')
            .filter(|s| s.starts_with("gallery.") || s.starts_with("shop."))
            .collect();
        assert!(used.len() > 10);
        for path in used {
            for language in [Language::English, Language::French] {
                assert_ne!(language.text(path), path, "{language:?}");
            }
        }
    }

    #[test]
    fn fills_in_values() {
        assert_eq!(
            Language::French.with("gallery.version", "version", "1.0.0"),
            "v1.0.0"
        );
    }
}
