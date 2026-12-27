//! Fixed texts for `--demo`, chosen to exercise the popup's text rendering.

/// One text shown by the demo popup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    pub label: &'static str,
    pub text: &'static str,
    /// Whether the text reads from right to left.
    pub right_to_left: bool,
}

/// The demo texts, in display order.
pub const SAMPLES: &[Sample] = &[
    Sample {
        label: "Español",
        text: "¡Qué mañana! El pingüino bebió café y jamón rápido.",
        right_to_left: false,
    },
    Sample {
        label: "日本語",
        text: "選択した文章を、すぐに翻訳します。",
        right_to_left: false,
    },
    Sample {
        label: "العربية",
        text: "مرحباً، هذه ترجمة النص المحدد.",
        right_to_left: true,
    },
    Sample {
        label: "Emoji",
        text: "🦊 👍🏽 👩\u{200d}💻 🇯🇵",
        right_to_left: false,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(label: &str) -> &'static Sample {
        SAMPLES
            .iter()
            .find(|sample| sample.label == label)
            .unwrap_or_else(|| panic!("no {label} sample"))
    }

    #[test]
    fn samples_are_spanish_japanese_arabic_and_emoji() {
        let labels: Vec<_> = SAMPLES.iter().map(|sample| sample.label).collect();
        assert_eq!(labels, ["Español", "日本語", "العربية", "Emoji"]);
    }

    #[test]
    fn spanish_has_accents_and_opening_punctuation() {
        let text = sample("Español").text;
        assert!(text.contains('á') && text.contains('ñ') && text.contains('¡'));
    }

    #[test]
    fn japanese_mixes_kanji_and_kana() {
        let text = sample("日本語").text;
        assert!(text.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)));
        assert!(text.chars().any(|c| ('\u{3040}'..='\u{309f}').contains(&c)));
    }

    /// Presentation forms are already joined, so they would hide a shaping defect.
    #[test]
    fn arabic_uses_plain_letters_that_the_renderer_must_join() {
        let text = sample("العربية").text;
        assert!(text.chars().any(|c| ('\u{0620}'..='\u{064a}').contains(&c)));
        assert!(!text.chars().any(|c| {
            ('\u{fb50}'..='\u{fdff}').contains(&c) || ('\u{fe70}'..='\u{fefe}').contains(&c)
        }));
    }

    #[test]
    fn only_arabic_is_right_to_left() {
        let right_to_left: Vec<_> = SAMPLES
            .iter()
            .filter(|sample| sample.right_to_left)
            .map(|sample| sample.label)
            .collect();
        assert_eq!(right_to_left, ["العربية"]);
    }

    #[test]
    fn emoji_sample_includes_a_joined_sequence() {
        assert!(sample("Emoji").text.contains("👩\u{200d}💻"));
    }
}
