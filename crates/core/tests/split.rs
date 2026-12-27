use univerxetranxlate_core::split::split_text;

const LIMIT: usize = 500;

/// Splits and checks what must hold for every text.
fn split(text: &str) -> Vec<&str> {
    let pieces = split_text(text, LIMIT);
    assert_eq!(pieces.concat(), text, "text was lost, repeated or moved");
    for piece in &pieces {
        assert!(!piece.is_empty());
        assert!(piece.len() <= LIMIT, "a piece has {} bytes", piece.len());
    }
    pieces
}

#[test]
fn text_within_the_limit_is_one_piece() {
    assert!(split("").is_empty());
    assert_eq!(split("Hi. There."), ["Hi. There."]);
    let exact = "a".repeat(LIMIT);
    assert_eq!(split(&exact), [exact.as_str()]);
}

#[test]
fn one_byte_over_the_limit_makes_two_pieces() {
    let text = "a".repeat(LIMIT + 1);
    let lengths: Vec<_> = split(&text).iter().map(|piece| piece.len()).collect();
    assert_eq!(lengths, [LIMIT, 1]);
}

#[test]
fn sentences_stay_whole_when_they_fit() {
    let first = format!("{}end. ", "word ".repeat(60));
    let second = format!("More {}end.", "more ".repeat(60));
    let text = format!("{first}{second}");
    assert_eq!(split(&text), [first.as_str(), second.as_str()]);
}

#[test]
fn a_long_sentence_is_cut_between_words() {
    let text = "palabra ".repeat(200);
    for piece in split(&text) {
        assert!(piece.trim().split(' ').all(|word| word == "palabra"));
    }
}

#[test]
fn a_word_ending_at_the_limit_keeps_its_piece() {
    let first = format!("{}{}", "a ".repeat(200), "b".repeat(100));
    assert_eq!(first.len(), LIMIT);
    let text = format!("{first} c");
    assert_eq!(split(&text), [first.as_str(), " c"]);
}

#[test]
fn japanese_is_cut_after_a_sentence() {
    // Each sentence has 51 bytes, so the limit falls inside the tenth one and inside a character.
    let sentence = "選択した文章を、すぐに翻訳します。";
    assert_eq!(sentence.len(), 51);
    let text = sentence.repeat(20);
    let pieces = split(&text);
    assert_eq!(
        pieces,
        [sentence.repeat(9), sentence.repeat(9), sentence.repeat(2)]
    );
}

#[test]
fn japanese_without_sentence_ends_is_still_cut() {
    let text = "選択した文章を翻訳".repeat(40);
    assert!(split(&text).len() > 1);
}

#[test]
fn arabic_is_cut_between_words() {
    let word = "ترجمة";
    let text = vec![word; 200].join(" ");
    for piece in split(&text) {
        assert!(piece.trim().split(' ').all(|part| part == word));
    }
}

#[test]
fn arabic_is_cut_after_a_question() {
    let sentence = "هل هذه ترجمة النص المحدد؟ ";
    let text = sentence.repeat(30);
    for piece in split(&text) {
        assert!(piece.ends_with("؟ "));
    }
}

#[test]
fn emoji_sequences_are_never_cut() {
    for emoji in ["🦊", "👍🏽", "👩\u{200d}💻", "🇯🇵"] {
        // The odd first byte puts the limit inside an emoji.
        let text = format!("a{}", emoji.repeat(200));
        for (index, piece) in split(&text).into_iter().enumerate() {
            let piece = if index == 0 { &piece[1..] } else { piece };
            assert_eq!(piece, emoji.repeat(piece.len() / emoji.len()));
        }
    }
}

#[test]
fn a_word_longer_than_the_limit_is_cut_without_loss() {
    let text = format!("before {} after", "ñ".repeat(600));
    let pieces = split(&text);
    assert_eq!(pieces.first(), Some(&"before "));
    assert!(pieces.last().unwrap().ends_with(" after"));
}

#[test]
fn a_character_with_endless_accents_is_cut_between_characters() {
    split(&format!("a{}", "\u{301}".repeat(600)));
}

#[test]
fn whitespace_stays_in_the_pieces() {
    split(&format!(
        "  a\r\n\r\n{}\t{}  ",
        "b c\n".repeat(200),
        " ".repeat(700)
    ));
}

#[test]
fn a_limit_smaller_than_a_character_still_ends() {
    assert_eq!(split_text("日本", 1), ["日", "本"]);
}
