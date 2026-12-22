/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! The fonts the user prefers to read web pages in.

use std::sync::atomic::{AtomicUsize, Ordering};

use parking_lot::RwLock;
use style::Atom;
use style::values::computed::font::{
    FamilyName, FontFamilyNameSyntax, GenericFontFamily, SingleFontFamily,
};

/// Empty names leave the choice to the browser.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct UserFonts {
    /// The font for text where the page does not name an installed one.
    pub text: String,
    /// The same for text in a monospace font.
    pub monospace: String,
    /// Prefer these fonts over the ones that pages name.
    pub everywhere: bool,
}

static USER_FONTS: RwLock<UserFonts> = RwLock::new(UserFonts {
    text: String::new(),
    monospace: String::new(),
    everywhere: false,
});
static CHANGES: AtomicUsize = AtomicUsize::new(0);

pub fn user_fonts() -> UserFonts {
    USER_FONTS.read().clone()
}

/// Takes effect for styles that are resolved from now on, so pages need to be loaded again.
pub fn set_user_fonts(fonts: UserFonts) {
    *USER_FONTS.write() = fonts;
    CHANGES.fetch_add(1, Ordering::Release);
}

/// Increases whenever cached font selections are outdated.
pub(crate) fn changes() -> usize {
    CHANGES.load(Ordering::Acquire)
}

/// The names of all installed font families in the user's language.
pub fn installed_families() -> Vec<String> {
    let mut names = Vec::new();
    crate::platform::font_list::for_each_available_family(|name| names.push(name.to_owned()));
    names.sort_by_key(|name| name.to_lowercase());
    names.dedup();
    names
}

/// Fonts whose characters or ligatures are pictures. Another font would show the raw text.
fn is_pictorial(name: &str) -> bool {
    const PARTS: [&str; 14] = [
        "icon", "symbol", "awesome", "glyph", "fontello", "emoji", "dingbat", "webding", "wingding",
        "marlett", "mdl2", "math", "music", "braille",
    ];
    let name = name.to_lowercase();
    // Common abbreviations for icon fonts.
    let short = matches!(name.as_str(), "fa" | "fab" | "fas" | "far" | "mdi" | "eicons");
    short || PARTS.iter().any(|part| name.contains(part))
}

/// Add the fonts of the user to the families of a style.
pub(crate) fn apply(families: &[SingleFontFamily]) -> Vec<SingleFontFamily> {
    let fonts = USER_FONTS.read();
    if fonts.text.is_empty() && fonts.monospace.is_empty() {
        return families.to_vec();
    }
    let named = |name: &str| {
        (!name.is_empty()).then(|| {
            SingleFontFamily::FamilyName(FamilyName {
                name: Atom::from(name),
                syntax: FontFamilyNameSyntax::Quoted,
            })
        })
    };
    let preferred = |family: &SingleFontFamily| match family {
        SingleFontFamily::Generic(GenericFontFamily::Monospace) => named(&fonts.monospace),
        SingleFontFamily::Generic(
            GenericFontFamily::None
            | GenericFontFamily::Serif
            | GenericFontFamily::SansSerif
            | GenericFontFamily::SystemUi,
        ) => named(&fonts.text),
        _ => None,
    };

    let mut result = Vec::with_capacity(families.len() + 2);
    let pictorial = families.iter().any(|family| {
        matches!(family, SingleFontFamily::FamilyName(family) if is_pictorial(&family.name))
    });
    if fonts.everywhere && !pictorial {
        let is_monospace = families.iter().any(|family| {
            matches!(
                family,
                SingleFontFamily::Generic(GenericFontFamily::Monospace)
            )
        });
        result.extend(named(if is_monospace {
            &fonts.monospace
        } else {
            &fonts.text
        }));
    }
    for family in families {
        result.extend(preferred(family));
        result.push(family.clone());
    }
    // Characters that the fonts above lack.
    result.extend(named(&fonts.text));
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_keep_their_font() {
        assert!(is_pictorial("Material Symbols Outlined"));
        assert!(is_pictorial("Font Awesome 6 Free"));
        assert!(is_pictorial("swiper-icons"));
        assert!(!is_pictorial("Noto Sans TC"));
        assert!(!is_pictorial("Fabric Sans"));
    }
}
