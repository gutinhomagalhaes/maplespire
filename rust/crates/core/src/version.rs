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

//! Port of `src/plugins/sdk/version.ts`.

use std::cmp::Ordering;

/// The Theme SDK version this app implements (`src/plugins/types.ts`).
pub const SDK_VERSION: &str = "1.0.0";

/// JavaScript's `Number(part) || 0`, for the parts a semver string can hold.
fn number_or_zero(part: Option<&str>) -> f64 {
    part.and_then(|p| p.trim().parse::<f64>().ok())
        .filter(|n| !n.is_nan())
        .unwrap_or(0.0)
}

/// Compares the three numeric parts. As in the TypeScript, a part that is not
/// a plain number (`3-beta`) counts as 0.
pub fn compare_semver(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.split('.'), b.split('.'));
    for _ in 0..3 {
        let order = number_or_zero(a.next()).total_cmp(&number_or_zero(b.next()));
        if order != Ordering::Equal {
            return order;
        }
    }
    Ordering::Equal
}

/// A theme loads if the SDK major version it targets is not newer than ours.
pub fn is_sdk_compatible(theme_sdk_version: &str) -> bool {
    number_or_zero(theme_sdk_version.split('.').next())
        <= number_or_zero(SDK_VERSION.split('.').next())
}

/// `/^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/`
pub fn is_semver(value: &str) -> bool {
    let (numbers, pre_release) = match value.split_once('-') {
        Some((numbers, rest)) => (numbers, Some(rest)),
        None => (value, None),
    };
    let parts: Vec<&str> = numbers.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        && pre_release.is_none_or(|p| {
            !p.is_empty()
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_numerically_not_lexically() {
        assert_eq!(compare_semver("1.10.0", "1.9.9"), Ordering::Greater);
        assert_eq!(compare_semver("1.0", "1.0.0"), Ordering::Equal);
        assert_eq!(compare_semver("1.0.0", "2.0.0"), Ordering::Less);
        assert_eq!(compare_semver("1.0.3-beta", "1.0.0"), Ordering::Equal);
    }

    #[test]
    fn sdk_compatibility_is_by_major() {
        assert!(is_sdk_compatible("1.9.0"));
        assert!(is_sdk_compatible("0.1.0"));
        assert!(!is_sdk_compatible("2.0.0"));
    }

    #[test]
    fn semver_shape() {
        for ok in ["1.0.0", "10.20.30", "1.0.0-beta.1", "1.0.0--"] {
            assert!(is_semver(ok), "{ok}");
        }
        for bad in [
            "", "1.0", "1.0.0.0", "v1.0.0", "1.0.0-", "1.0.0+b", "1..0", "1.0.0\n",
        ] {
            assert!(!is_semver(bad), "{bad:?}");
        }
    }
}
