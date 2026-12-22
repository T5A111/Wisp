/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::sync::{Arc, LazyLock};

use dwrote::{Font, FontCollection, FontSimulations, FontStretch, FontStyle};
use fonts_traits::LocalFontIdentifier;
use servo_base::text::{UnicodeBlock, UnicodeBlockMethod, unicode_plane};
use style::values::computed::font::GenericFontFamily;
use style::values::computed::{FontStyle as StyleFontStyle, FontWeight as StyleFontWeight};
use style::values::specified::font::FontWidthKeyword;

use crate::{
    CjkLocale, EmojiPresentationPreference, FallbackFontSelectionOptions, FontIdentifier, FontTemplate,
    FontTemplateDescriptor, LowercaseFontFamilyName,
};

pub(crate) fn for_each_available_family<F>(mut callback: F)
where
    F: FnMut(&str),
{
    let system_fc = FontCollection::system();
    for family in system_fc.families_iter() {
        if let Ok(family_name) = family.family_name() {
            callback(&family_name);
        }
    }
}

/// DirectWrite accepts a family name in any language the font provides, while
/// [`for_each_available_family`] lists each family once, in the user's language.
/// Return the listed name, so that `Microsoft JhengHei` finds `微軟正黑體`.
pub(crate) fn listed_family_name(family_name: &str) -> Option<String> {
    FontCollection::system()
        .font_family_by_name(family_name)
        .ok()??
        .family_name()
        .ok()
}

static USER_CJK_LOCALE: LazyLock<CjkLocale> = LazyLock::new(|| {
    let mut name = [0u16; winapi::um::winnt::LOCALE_NAME_MAX_LENGTH];
    // SAFETY: The pointer and the length describe the same local buffer.
    let length = unsafe {
        winapi::um::winnls::GetUserDefaultLocaleName(name.as_mut_ptr(), name.len() as i32)
    };
    let length = usize::try_from(length - 1).unwrap_or(0);
    CjkLocale::from_tag(&String::from_utf16_lossy(&name[..length]))
});

/// The font of the user's own menus and messages, such as Microsoft JhengHei UI.
static SYSTEM_UI_FAMILY: LazyLock<String> = LazyLock::new(|| {
    use winapi::um::winuser::{
        NONCLIENTMETRICSW, SPI_GETNONCLIENTMETRICS, SystemParametersInfoW,
    };
    // SAFETY: The structure holds only integers, and its size is given twice as required.
    let name = unsafe {
        let mut metrics: NONCLIENTMETRICSW = std::mem::zeroed();
        metrics.cbSize = std::mem::size_of::<NONCLIENTMETRICSW>() as u32;
        let done = SystemParametersInfoW(
            SPI_GETNONCLIENTMETRICS,
            metrics.cbSize,
            (&raw mut metrics).cast(),
            0,
        );
        (done != 0).then_some(metrics.lfMessageFont.lfFaceName)
    };
    let name = name
        .map(|name| {
            let length = name.iter().position(|unit| *unit == 0).unwrap_or(name.len());
            String::from_utf16_lossy(&name[..length])
        })
        .unwrap_or_default();
    if name.is_empty() { "Segoe UI".into() } else { name }
});

/// Unified ideographs and shared CJK punctuation differ by region. Prefer the
/// content's own region, then the user's.
fn push_cjk_families(families: &mut Vec<&'static str>, locale: CjkLocale) {
    let locale = match locale {
        CjkLocale::Unknown => *USER_CJK_LOCALE,
        locale => locale,
    };
    // Windows 11 installs the Noto fonts. They have every weight, while the bold face of
    // Microsoft JhengHei is hardly heavier than its regular one. Chrome prefers them too.
    match locale {
        CjkLocale::TraditionalChinese => {
            families.extend(["Noto Sans TC", "Noto Sans CJK TC", "Noto Sans HK"])
        },
        CjkLocale::Japanese => families.extend(["Noto Sans JP", "Noto Sans CJK JP"]),
        CjkLocale::Korean => families.extend(["Noto Sans KR", "Noto Sans CJK KR"]),
        CjkLocale::SimplifiedChinese => families.extend(["Noto Sans SC", "Noto Sans CJK SC"]),
        CjkLocale::Unknown => {},
    }
    const HANT: &str = "Microsoft JhengHei";
    const HANS: &str = "Microsoft YaHei";
    families.extend(match locale {
        CjkLocale::TraditionalChinese => [HANT, HANS, "Yu Gothic", "Malgun Gothic"],
        CjkLocale::Japanese => ["Yu Gothic", "Meiryo", HANT, HANS],
        CjkLocale::Korean => ["Malgun Gothic", HANS, HANT, "Yu Gothic"],
        CjkLocale::SimplifiedChinese | CjkLocale::Unknown => {
            [HANS, "Yu Gothic", HANT, "Malgun Gothic"]
        },
    });
}

pub(crate) fn for_each_variation<F>(family_name: &str, mut callback: F)
where
    F: FnMut(FontTemplate),
{
    let system_fc = FontCollection::system();
    if let Ok(Some(family)) = system_fc.font_family_by_name(family_name) {
        let count = family.get_font_count();
        for i in 0..count {
            let Ok(font) = family.font(i) else {
                continue;
            };
            // DirectWrite also lists faces it would make up, such as a bold PMingLiU. Servo
            // makes them itself, but only for a face that does not claim to be bold already.
            if font.simulations() != FontSimulations::None {
                continue;
            }
            let template_descriptor = font_template_descriptor_from_font(&font);
            let local_font_identifier = LocalFontIdentifier {
                font_descriptor: Arc::new(font.to_descriptor()),
            };
            callback(FontTemplate::new(
                FontIdentifier::Local(local_font_identifier),
                template_descriptor,
                None,
            ))
        }
    }
}

// Based on gfxWindowsPlatform::GetCommonFallbackFonts() in Gecko
pub fn fallback_font_families(options: FallbackFontSelectionOptions) -> Vec<&'static str> {
    let mut families = Vec::new();
    if options.presentation_preference == EmojiPresentationPreference::Emoji {
        families.push("Segoe UI Emoji");
    }

    families.push("Arial");
    match unicode_plane(options.character) {
        // https://en.wikipedia.org/wiki/Plane_(Unicode)#Basic_Multilingual_Plane
        0 => {
            if let Some(block) = options.character.block() {
                match block {
                    UnicodeBlock::CyrillicSupplement |
                    UnicodeBlock::Armenian |
                    UnicodeBlock::Hebrew => {
                        families.push("Estrangelo Edessa");
                        families.push("Cambria");
                    },

                    UnicodeBlock::Arabic | UnicodeBlock::ArabicSupplement => {
                        families.push("Microsoft Uighur");
                    },

                    UnicodeBlock::Syriac => {
                        families.push("Estrangelo Edessa");
                    },

                    UnicodeBlock::Thaana => {
                        families.push("MV Boli");
                    },

                    UnicodeBlock::NKo => {
                        families.push("Ebrima");
                    },

                    UnicodeBlock::Devanagari | UnicodeBlock::Bengali => {
                        families.push("Nirmala UI");
                        families.push("Utsaah");
                        families.push("Aparajita");
                    },

                    UnicodeBlock::Gurmukhi |
                    UnicodeBlock::Gujarati |
                    UnicodeBlock::Oriya |
                    UnicodeBlock::Tamil |
                    UnicodeBlock::Telugu |
                    UnicodeBlock::Kannada |
                    UnicodeBlock::Malayalam |
                    UnicodeBlock::Sinhala |
                    UnicodeBlock::Lepcha |
                    UnicodeBlock::OlChiki |
                    UnicodeBlock::CyrillicExtendedC |
                    UnicodeBlock::SundaneseSupplement |
                    UnicodeBlock::VedicExtensions => {
                        families.push("Nirmala UI");
                    },

                    UnicodeBlock::Thai => {
                        families.push("Leelawadee UI");
                    },

                    UnicodeBlock::Lao => {
                        families.push("Lao UI");
                    },

                    UnicodeBlock::Myanmar |
                    UnicodeBlock::MyanmarExtendedA |
                    UnicodeBlock::MyanmarExtendedB => {
                        families.push("Myanmar Text");
                    },

                    UnicodeBlock::HangulJamo |
                    UnicodeBlock::HangulJamoExtendedA |
                    UnicodeBlock::HangulSyllables |
                    UnicodeBlock::HangulJamoExtendedB |
                    UnicodeBlock::HangulCompatibilityJamo => {
                        families.push("Malgun Gothic");
                    },

                    UnicodeBlock::Ethiopic |
                    UnicodeBlock::EthiopicSupplement |
                    UnicodeBlock::EthiopicExtended |
                    UnicodeBlock::EthiopicExtendedA => {
                        families.push("Nyala");
                    },

                    UnicodeBlock::Cherokee => {
                        families.push("Plantagenet Cherokee");
                    },

                    UnicodeBlock::UnifiedCanadianAboriginalSyllabics |
                    UnicodeBlock::UnifiedCanadianAboriginalSyllabicsExtended => {
                        families.push("Euphemia");
                        families.push("Segoe UI");
                    },

                    UnicodeBlock::Khmer | UnicodeBlock::KhmerSymbols => {
                        families.push("Khmer UI");
                        families.push("Leelawadee UI");
                    },

                    UnicodeBlock::Mongolian => {
                        families.push("Mongolian Baiti");
                    },

                    UnicodeBlock::TaiLe => {
                        families.push("Microsoft Tai Le");
                    },

                    UnicodeBlock::NewTaiLue => {
                        families.push("Microsoft New Tai Lue");
                    },

                    UnicodeBlock::Buginese |
                    UnicodeBlock::TaiTham |
                    UnicodeBlock::CombiningDiacriticalMarksExtended => {
                        families.push("Leelawadee UI");
                    },

                    UnicodeBlock::GeneralPunctuation |
                    UnicodeBlock::SuperscriptsandSubscripts |
                    UnicodeBlock::CurrencySymbols |
                    UnicodeBlock::CombiningDiacriticalMarksforSymbols |
                    UnicodeBlock::LetterlikeSymbols |
                    UnicodeBlock::NumberForms |
                    UnicodeBlock::Arrows |
                    UnicodeBlock::MathematicalOperators |
                    UnicodeBlock::MiscellaneousTechnical |
                    UnicodeBlock::ControlPictures |
                    UnicodeBlock::OpticalCharacterRecognition |
                    UnicodeBlock::EnclosedAlphanumerics |
                    UnicodeBlock::BoxDrawing |
                    UnicodeBlock::BlockElements |
                    UnicodeBlock::GeometricShapes |
                    UnicodeBlock::MiscellaneousSymbols |
                    UnicodeBlock::Dingbats |
                    UnicodeBlock::MiscellaneousMathematicalSymbolsA |
                    UnicodeBlock::SupplementalArrowsA |
                    UnicodeBlock::SupplementalArrowsB |
                    UnicodeBlock::MiscellaneousMathematicalSymbolsB |
                    UnicodeBlock::SupplementalMathematicalOperators |
                    UnicodeBlock::MiscellaneousSymbolsandArrows |
                    UnicodeBlock::Glagolitic |
                    UnicodeBlock::LatinExtendedC |
                    UnicodeBlock::Coptic => {
                        families.push("Segoe UI");
                        families.push("Segoe UI Symbol");
                        families.push("Cambria");
                        families.push("Meiryo");
                        families.push("Lucida Sans Unicode");
                        families.push("Ebrima");
                    },

                    UnicodeBlock::GeorgianSupplement |
                    UnicodeBlock::Tifinagh |
                    UnicodeBlock::CyrillicExtendedA |
                    UnicodeBlock::SupplementalPunctuation |
                    UnicodeBlock::CJKRadicalsSupplement |
                    UnicodeBlock::KangxiRadicals |
                    UnicodeBlock::IdeographicDescriptionCharacters => {
                        families.push("Segoe UI");
                        families.push("Segoe UI Symbol");
                        families.push("Meiryo");
                    },

                    UnicodeBlock::BraillePatterns => {
                        families.push("Segoe UI Symbol");
                    },

                    UnicodeBlock::CJKSymbolsandPunctuation |
                    UnicodeBlock::Hiragana |
                    UnicodeBlock::Katakana |
                    UnicodeBlock::Bopomofo |
                    UnicodeBlock::Kanbun |
                    UnicodeBlock::BopomofoExtended |
                    UnicodeBlock::CJKStrokes |
                    UnicodeBlock::KatakanaPhoneticExtensions |
                    UnicodeBlock::CJKCompatibility |
                    UnicodeBlock::CJKCompatibilityIdeographs |
                    UnicodeBlock::CJKUnifiedIdeographsExtensionA |
                    UnicodeBlock::CJKUnifiedIdeographs => {
                        push_cjk_families(&mut families, options.cjk_locale);
                        families.push("MingLiU");
                        families.push("SimSun");
                    },

                    UnicodeBlock::EnclosedCJKLettersandMonths => {
                        families.push("Malgun Gothic");
                        push_cjk_families(&mut families, options.cjk_locale);
                    },

                    UnicodeBlock::YijingHexagramSymbols => {
                        families.push("Segoe UI Symbol");
                    },

                    UnicodeBlock::YiSyllables | UnicodeBlock::YiRadicals => {
                        families.push("Microsoft Yi Baiti");
                        families.push("Segoe UI");
                    },

                    UnicodeBlock::Vai |
                    UnicodeBlock::CyrillicExtendedB |
                    UnicodeBlock::Bamum |
                    UnicodeBlock::ModifierToneLetters |
                    UnicodeBlock::LatinExtendedD => {
                        families.push("Ebrima");
                        families.push("Segoe UI");
                        families.push("Cambria Math");
                    },

                    UnicodeBlock::SylotiNagri |
                    UnicodeBlock::CommonIndicNumberForms |
                    UnicodeBlock::Phagspa |
                    UnicodeBlock::Saurashtra |
                    UnicodeBlock::DevanagariExtended => {
                        families.push("Microsoft PhagsPa");
                        families.push("Nirmala UI");
                    },

                    UnicodeBlock::KayahLi | UnicodeBlock::Rejang | UnicodeBlock::Javanese => {
                        families.push("Malgun Gothic");
                        families.push("Javanese Text");
                        families.push("Leelawadee UI");
                    },

                    UnicodeBlock::AlphabeticPresentationForms => {
                        families.push("Microsoft Uighur");
                        families.push("Gabriola");
                        families.push("Sylfaen");
                    },

                    UnicodeBlock::ArabicPresentationFormsA |
                    UnicodeBlock::ArabicPresentationFormsB => {
                        families.push("Traditional Arabic");
                        families.push("Arabic Typesetting");
                    },

                    UnicodeBlock::VariationSelectors |
                    UnicodeBlock::VerticalForms |
                    UnicodeBlock::CombiningHalfMarks |
                    UnicodeBlock::CJKCompatibilityForms |
                    UnicodeBlock::SmallFormVariants |
                    UnicodeBlock::HalfwidthandFullwidthForms |
                    UnicodeBlock::Specials => {
                        push_cjk_families(&mut families, options.cjk_locale);
                        families.push("Segoe UI Symbol");
                    },

                    _ => {},
                }
            }
        },

        // https://en.wikipedia.org/wiki/Plane_(Unicode)#Supplementary_Multilingual_Plane
        1 => {
            families.push("Segoe UI Symbol");
            families.push("Ebrima");
            families.push("Nirmala UI");
            families.push("Cambria Math");
        },

        // Supplementary and Tertiary Ideographic Planes
        2 | 3 => {
            push_cjk_families(&mut families, options.cjk_locale);
            families.push("MingLiU-ExtB");
            families.push("SimSun-ExtB");
            families.push("SimSun-ExtG");
        },

        _ => {},
    }

    families.push("Arial Unicode MS");
    families
}

fn font_template_descriptor_from_font(font: &Font) -> FontTemplateDescriptor {
    let style = match font.style() {
        FontStyle::Normal => StyleFontStyle::NORMAL,
        FontStyle::Oblique => StyleFontStyle::OBLIQUE,
        FontStyle::Italic => StyleFontStyle::ITALIC,
    };
    let weight = StyleFontWeight::from_float(font.weight().to_u32() as f32);
    let width = match font.stretch() {
        FontStretch::Undefined => FontWidthKeyword::Normal,
        FontStretch::UltraCondensed => FontWidthKeyword::UltraCondensed,
        FontStretch::ExtraCondensed => FontWidthKeyword::ExtraCondensed,
        FontStretch::Condensed => FontWidthKeyword::Condensed,
        FontStretch::SemiCondensed => FontWidthKeyword::SemiCondensed,
        FontStretch::Normal => FontWidthKeyword::Normal,
        FontStretch::SemiExpanded => FontWidthKeyword::SemiExpanded,
        FontStretch::Expanded => FontWidthKeyword::Expanded,
        FontStretch::ExtraExpanded => FontWidthKeyword::ExtraExpanded,
        FontStretch::UltraExpanded => FontWidthKeyword::UltraExpanded,
    }
    .compute();
    FontTemplateDescriptor::new(weight, width, style)
}

pub(crate) fn default_system_generic_font_family(
    generic: GenericFontFamily,
) -> LowercaseFontFamilyName {
    match generic {
        GenericFontFamily::None | GenericFontFamily::Serif => "Times New Roman",
        GenericFontFamily::SansSerif => "Arial",
        GenericFontFamily::Monospace => "Consolas",
        GenericFontFamily::Cursive => "Comic Sans MS",
        GenericFontFamily::Fantasy => "Impact",
        GenericFontFamily::SystemUi => return SYSTEM_UI_FAMILY.as_str().into(),
    }
    .into()
}
