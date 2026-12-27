//! Cuts a long text into pieces that fit a provider's size limit.

use unicode_segmentation::UnicodeSegmentation;

/// How far past the limit to read so that the boundaries before it are found correctly.
const LOOKAHEAD: usize = 64;

/// Splits `text` into pieces of at most `max_bytes` UTF-8 bytes.
///
/// The pieces joined together are exactly `text`: whitespace stays in the piece where it was.
/// Each cut is made at the last sentence end that fits, or else next to the last whitespace, then
/// at the last word start (for scripts without spaces), then between visible characters. Only a
/// visible character longer than the limit is cut inside, and never inside a `char`: a limit
/// smaller than one `char` gives pieces of one `char`.
pub fn split_text(text: &str, max_bytes: usize) -> Vec<&str> {
    let mut pieces = Vec::new();
    let mut rest = text;
    while rest.len() > max_bytes {
        let Some(first) = rest.chars().next() else {
            break;
        };
        let cut = last_boundary(rest, max_bytes).unwrap_or(first.len_utf8());
        let (piece, after) = rest.split_at(cut);
        pieces.push(piece);
        rest = after;
    }
    if !rest.is_empty() {
        pieces.push(rest);
    }
    pieces
}

/// The best place to cut `text`, which is longer than `max_bytes`, from 1 to `max_bytes`.
fn last_boundary(text: &str, max_bytes: usize) -> Option<usize> {
    let window = &text[..text.floor_char_boundary(max_bytes.saturating_add(LOOKAHEAD))];
    let starts_with = |cut: usize, test: fn(char) -> bool| window[cut..].starts_with(test);

    let sentence = window.split_sentence_bound_indices().map(|(cut, _)| cut);
    let whitespace = window.char_indices().map(|(cut, _)| cut).filter(|&cut| {
        starts_with(cut, char::is_whitespace) || window[..cut].ends_with(char::is_whitespace)
    });
    let word = window
        .split_word_bound_indices()
        .map(|(cut, _)| cut)
        // Keeps closing punctuation with its word.
        .filter(|&cut| starts_with(cut, char::is_alphanumeric));
    let visible_character = window.grapheme_indices(true).map(|(cut, _)| cut);

    last_fit(sentence, max_bytes)
        .or_else(|| last_fit(whitespace, max_bytes))
        .or_else(|| last_fit(word, max_bytes))
        .or_else(|| last_fit(visible_character, max_bytes))
        .or_else(|| Some(text.floor_char_boundary(max_bytes)).filter(|&cut| cut > 0))
}

/// The last of these ascending cuts that leaves a piece of 1 to `max_bytes` bytes.
fn last_fit(cuts: impl Iterator<Item = usize>, max_bytes: usize) -> Option<usize> {
    cuts.take_while(|&cut| cut <= max_bytes)
        .filter(|&cut| cut > 0)
        .last()
}
