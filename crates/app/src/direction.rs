//! The reading direction of displayed text, which GPUI does not handle.
//!
//! On Windows GPUI lays every line out from left to right, so the final period of an Arabic
//! sentence lands at its beginning. Everywhere it wraps a line by position on the screen, so the
//! end of a long right-to-left paragraph lands on its first row. The strings made here are only
//! for display: they hold a control character that must not reach the clipboard.

/// Starts right-to-left text, up to the end of the line (RIGHT-TO-LEFT EMBEDDING).
const RIGHT_TO_LEFT: char = '\u{202b}';

/// One line of the original text, however many rows it needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Paragraph<'a> {
    pub text: &'a str,
    pub right_to_left: bool,
}

/// Splits a text into paragraphs, each with the direction of its first letter. One without
/// letters goes with the whole text.
pub fn paragraphs(text: &str) -> Vec<Paragraph<'_>> {
    let default = is_right_to_left(text).unwrap_or(false);
    text.lines()
        .flat_map(|line| line.split('\r'))
        .map(|text| Paragraph {
            text,
            right_to_left: is_right_to_left(text).unwrap_or(default),
        })
        .collect()
}

/// Breaks a right-to-left paragraph into rows, in reading order and marked with their direction.
///
/// `fits` tells whether a row fits. A word that does not fit gets a row of its own.
pub fn right_to_left_rows(paragraph: &str, mut fits: impl FnMut(&str) -> bool) -> Vec<String> {
    let mut rows = Vec::new();
    let mut row = String::from(RIGHT_TO_LEFT);
    for word in paragraph.split_inclusive(' ') {
        let end = row.len();
        row.push_str(word);
        if end > RIGHT_TO_LEFT.len_utf8() && !fits(row.trim_end()) {
            row.truncate(row[..end].trim_end().len());
            rows.push(std::mem::replace(
                &mut row,
                format!("{RIGHT_TO_LEFT}{word}"),
            ));
        }
    }
    rows.push(row);
    rows
}

/// The direction of the first letter or direction mark, if there is one.
fn is_right_to_left(text: &str) -> Option<bool> {
    text.chars().find_map(|c| match c {
        '\u{200e}' => Some(false), // Left-to-right mark
        '\u{200f}' | '\u{061c}' => Some(true), // Right-to-left and Arabic letter marks
        _ if !c.is_alphabetic() => None,
        '\u{0590}'..='\u{08ff}' // Hebrew, Arabic, Syriac, Thaana, N'Ko
        | '\u{fb1d}'..='\u{fdff}' // Their presentation forms
        | '\u{fe70}'..='\u{fefe}'
        | '\u{10800}'..='\u{10fff}' // Historic scripts, Hanifi Rohingya
        | '\u{1e800}'..='\u{1efff}' => Some(true), // Mende Kikakui, Adlam
        _ => Some(false),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directions(text: &str) -> Vec<(&str, bool)> {
        paragraphs(text)
            .into_iter()
            .map(|paragraph| (paragraph.text, paragraph.right_to_left))
            .collect()
    }

    #[test]
    fn the_first_letter_decides_the_direction() {
        for text in [
            "مرحباً، هذه ترجمة النص المحدد.",
            "«שלום», world",
            "3 كتب في 2024!",
            "افتح GitHub الآن.",
            "\u{200f}GitHub",
            "\u{1e900}",
        ] {
            assert_eq!(directions(text), [(text, true)]);
        }
        for text in [
            "Open مرحبا now.",
            "¡Hola!",
            "選択した文章。",
            "1, 2.",
            "🦊",
            "",
        ] {
            assert!(directions(text).iter().all(|(_, rtl)| !rtl), "{text}");
        }
    }

    #[test]
    fn every_paragraph_has_its_own_direction() {
        assert_eq!(
            directions("مرحبا.\r\n\r\nHello.\n1.\rשלום"),
            [
                ("مرحبا.", true),
                ("", true),
                ("Hello.", false),
                ("1.", true),
                ("שלום", true),
            ]
        );
        assert_eq!(
            directions("Hello.\n1.\nمرحبا"),
            [("Hello.", false), ("1.", false), ("مرحبا", true)]
        );
    }

    #[test]
    fn left_to_right_text_is_left_untouched() {
        let text = "¡Hola!  Dos líneas,\n\t2 párrafos. ";
        let shown: Vec<_> = paragraphs(text).iter().map(|p| p.text).collect();
        assert_eq!(shown.join("\n"), text);
    }

    #[test]
    fn a_row_that_fits_only_gets_its_direction() {
        for text in ["مرحباً، هذه ترجمة.", "في 2024 (3 كتب).", "افتح GitHub الآن!"]
        {
            assert_eq!(
                right_to_left_rows(text, |_| true),
                [format!("\u{202b}{text}")]
            );
        }
    }

    #[test]
    fn long_text_breaks_between_words_in_reading_order() {
        let fits = |row: &str| row.chars().count() <= 1 + 9;
        assert_eq!(
            right_to_left_rows("واحد اثنان GitHub ثلاثة  4.", fits),
            [
                "\u{202b}واحد",
                "\u{202b}اثنان",
                "\u{202b}GitHub",
                "\u{202b}ثلاثة  4."
            ]
        );
        assert_eq!(
            right_to_left_rows("و كلمةطويلةجدا و", fits),
            ["\u{202b}و", "\u{202b}كلمةطويلةجدا", "\u{202b}و"]
        );
    }
}
