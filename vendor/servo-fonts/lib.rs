/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

#![deny(unsafe_code)]

mod font;
mod font_context;
pub mod font_feature_values;
mod font_store;
mod glyph;
#[expect(unsafe_code)]
pub mod platform; // Public because integration tests need this
mod shapers;
mod system_font_service;
mod system_font_service_proxy;
mod user_fonts;

// These items are not meant to be part of the public API but are used for integration tests
pub use font::{
    BaselineSet, Font, FontFamilyDescriptor, FontGroup, FontMetrics, FontRef, FontSearchScope,
    LAST_RESORT_GLYPH_ADVANCE, PlatformFontMethods, ShapingFlags, ShapingOptions, TypographicMode,
};
pub use font_context::{
    CspViolationHandler, FinishedWebFontLoad, FontContext, FontContextWebFontMethods,
    NetworkTimingHandler, WebFontDocumentContext,
};
pub use font_store::FontTemplates;
pub use fonts_traits::*;
pub(crate) use glyph::*;
pub use glyph::{GlyphInfo, ShapedText, ShapedTextSlice, ShapedTextSlicer, TrailingWhiteSpace};
use icu_locale_core::subtags::Language;
pub use platform::font_list::fallback_font_families;
pub(crate) use shapers::*;
pub use system_font_service::SystemFontService;
pub use system_font_service_proxy::SystemFontServiceProxy;
pub use user_fonts::{UserFonts, installed_families, set_user_fonts, user_fonts};
use unicode_properties::{EmojiStatus, UnicodeEmoji, emoji};

/// Whether or not font fallback selection prefers the emoji or text representation
/// of a character. If `None` then either presentation is acceptable.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum EmojiPresentationPreference {
    None,
    Text,
    Emoji,
}

/// Which regional glyph shapes unified ideographs should fall back to.
#[derive(Clone, Copy, Debug, Default, Eq, malloc_size_of_derive::MallocSizeOf, PartialEq)]
pub(crate) enum CjkLocale {
    #[default]
    Unknown,
    TraditionalChinese,
    SimplifiedChinese,
    Japanese,
    Korean,
}

impl CjkLocale {
    /// Read a BCP 47 tag. A bare `zh` does not name a script, so it stays
    /// `Unknown` and the platform decides from the user's own locale.
    pub(crate) fn from_tag(tag: &str) -> Self {
        let mut subtags = tag.split(['-', '_']);
        let is = |subtag: &str, names: &[&str]| {
            names.iter().any(|name| subtag.eq_ignore_ascii_case(name))
        };
        let language = subtags.next().unwrap_or_default();
        if is(language, &["ja"]) {
            return Self::Japanese;
        }
        if is(language, &["ko"]) {
            return Self::Korean;
        }
        if is(language, &["yue"]) {
            return Self::TraditionalChinese;
        }
        if !is(language, &["zh"]) {
            return Self::Unknown;
        }
        for subtag in subtags {
            if is(subtag, &["hant", "tw", "hk", "mo"]) {
                return Self::TraditionalChinese;
            }
            if is(subtag, &["hans", "cn", "sg", "my"]) {
                return Self::SimplifiedChinese;
            }
        }
        Self::Unknown
    }
}

#[derive(Clone, Debug)]
pub struct FallbackFontSelectionOptions {
    pub(crate) character: char,
    pub(crate) presentation_preference: EmojiPresentationPreference,
    pub(crate) language: Language,
    pub(crate) cjk_locale: CjkLocale,
}

impl Default for FallbackFontSelectionOptions {
    fn default() -> Self {
        Self {
            character: ' ',
            presentation_preference: EmojiPresentationPreference::None,
            language: Language::UNKNOWN,
            cjk_locale: CjkLocale::Unknown,
        }
    }
}

impl FallbackFontSelectionOptions {
    pub fn new(character: char, next_character: Option<char>, language: Language) -> Self {
        let presentation_preference = match next_character {
            Some(next_character) if emoji::is_emoji_presentation_selector(next_character) => {
                EmojiPresentationPreference::Emoji
            },
            Some(next_character) if emoji::is_text_presentation_selector(next_character) => {
                EmojiPresentationPreference::Text
            },
            // We don't want to select emoji prsentation for any possible character that might be an emoji, because
            // that includes characters such as '0' that are also used outside of emoji clusters. Instead, only
            // select the emoji font for characters that explicitly have an emoji presentation (in the absence
            // of the emoji presentation selectors above).
            _ if matches!(
                character.emoji_status(),
                EmojiStatus::EmojiPresentation |
                    EmojiStatus::EmojiPresentationAndModifierBase |
                    EmojiStatus::EmojiPresentationAndEmojiComponent |
                    EmojiStatus::EmojiPresentationAndModifierAndEmojiComponent
            ) =>
            {
                EmojiPresentationPreference::Emoji
            },
            _ if character.is_emoji_char() => EmojiPresentationPreference::Text,
            _ => EmojiPresentationPreference::None,
        };
        Self {
            character,
            presentation_preference,
            language,
            cjk_locale: CjkLocale::Unknown,
        }
    }
}

pub(crate) fn float_to_fixed(before: usize, f: f64) -> i32 {
    ((1i32 << before) as f64 * f) as i32
}

pub(crate) fn fixed_to_float(before: usize, f: i32) -> f64 {
    f as f64 * 1.0f64 / ((1i32 << before) as f64)
}
