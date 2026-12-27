mod support;

use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::json;
use support::{
    Received, Server, http, refused, start_tls, tls_handshake_with_certificate, translated,
};
use univerxetranxlate_core::mymemory::MyMemory;
use univerxetranxlate_core::translate::{Language, TranslateError, Translator};

const SECRET: &str = "Selected secret & 秘密";

/// A server that gives the first response to its first request and "Hola" to the later ones.
fn failing_once(first: impl Fn() -> String + Send + 'static) -> Server {
    let requests = AtomicUsize::new(0);
    Server::start(
        move |_: &Received| match requests.fetch_add(1, Ordering::SeqCst) {
            0 => first(),
            _ => translated("Hola"),
        },
    )
}

/// Translates `SECRET` against a server that always gives this response.
fn error_for(response: String) -> TranslateError {
    let server = Server::start(move |_| response.clone());
    server
        .translator()
        .translate(SECRET, &Language::default())
        .unwrap_err()
}

#[test]
fn the_real_service_is_reached_over_https() {
    assert_eq!(
        MyMemory::ENDPOINT,
        "https://api.mymemory.translated.net/get"
    );
}

#[test]
fn asks_for_detection_and_the_target_and_returns_the_translation() {
    let server = Server::start(|_| translated("Buenos días"));
    let text = "Tom & Ana: 50% + \"más\"? #1\nこんにちは";
    let answer = server.translator().translate(text, &Language::default());
    assert_eq!(answer.as_deref(), Ok("Buenos días"));

    let french = "fr".parse().unwrap();
    server.translator().translate("Hi", &french).unwrap();

    let received = server.received();
    assert_eq!(received.len(), 2);
    assert_eq!(received[0].q, text);
    assert_eq!(received[0].langpair, "Autodetect|es");
    assert_eq!(received[1].langpair, "Autodetect|fr");
    assert!(received[0].other_parameters.is_empty());
}

#[test]
fn works_from_a_background_thread_as_a_trait_object() {
    let server = Server::start(|_| translated("Hola"));
    let translator: Box<dyn Translator> = Box::new(server.translator());
    let answer = thread::spawn(move || translator.translate("Hi", &Language::default()));
    assert_eq!(answer.join().unwrap().as_deref(), Ok("Hola"));
}

#[test]
fn text_without_visible_characters_makes_no_request() {
    let server = Server::start(|_| translated("unexpected"));
    for text in ["", " \n\t "] {
        let answer = server.translator().translate(text, &Language::default());
        assert_eq!(answer.as_deref(), Ok(text));
    }
    assert!(server.received().is_empty());
}

#[test]
fn long_text_goes_in_pieces_and_keeps_the_whitespace_between_them() {
    let server = Server::start(|request| translated(&request.q.to_uppercase()));
    let paragraph = "The quick brown fox jumps over the lazy dog. ".repeat(20);
    let text = format!("  {}\n\n{}\n", paragraph.trim_end(), paragraph.trim_end());
    let answer = server.translator().translate(&text, &Language::default());
    assert_eq!(answer, Ok(text.to_uppercase()));

    let received = server.received();
    assert!(received.len() > 1);
    for request in received {
        assert!(request.q.len() <= 500);
        assert_eq!(request.q, request.q.trim());
        assert!(request.q.ends_with('.'), "cut inside a sentence");
    }
}

#[test]
fn pieces_of_japanese_get_a_space_only_when_the_target_uses_spaces() {
    let text = "選択した文章を、すぐに翻訳します。".repeat(20);

    let server = Server::start(|_| translated("Hola."));
    let spanish = server.translator().translate(&text, &Language::default());
    let pieces = server.received().len();
    assert!(pieces > 1);
    assert_eq!(spanish.unwrap(), vec!["Hola."; pieces].join(" "));

    let server = Server::start(|_| translated("你好。"));
    let chinese = "zh-CN".parse().unwrap();
    let answer = server.translator().translate(&text, &chinese);
    assert_eq!(answer.unwrap(), "你好。".repeat(pieces));
}

#[test]
fn a_word_longer_than_the_limit_is_not_given_extra_spaces() {
    let server = Server::start(|request| translated(&request.q));
    let word = "a".repeat(1200);
    let answer = server.translator().translate(&word, &Language::default());
    assert_eq!(answer, Ok(word));
    assert_eq!(server.received().len(), 3);
}

#[test]
fn a_failure_in_a_later_piece_fails_the_translation() {
    let server = Server::start(|request| {
        if request.q.contains("last") {
            http("500 Internal Server Error", "")
        } else {
            translated("ok")
        }
    });
    let text = format!("{}The last one.", "A sentence. ".repeat(60));
    let answer = server.translator().translate(&text, &Language::default());
    assert_eq!(answer, Err(TranslateError::Status(500)));
}

#[test]
fn an_unreachable_service_is_a_network_error() {
    let port = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let endpoint = format!("http://127.0.0.1:{port}/get");
    let translator = MyMemory::with_endpoint(&endpoint, Duration::from_secs(10));
    let error = translator
        .translate(SECRET, &Language::default())
        .unwrap_err();
    assert_eq!(error, TranslateError::Network);
    assert_eq!(
        error.to_string(),
        "Could not reach the translation service. Check your internet connection."
    );
}

#[test]
fn a_silent_service_is_a_timeout() {
    let server = Server::start(|_| {
        thread::sleep(Duration::from_secs(3));
        translated("late")
    });
    let translator = MyMemory::with_endpoint(server.url(), Duration::from_millis(200));
    let error = translator
        .translate(SECRET, &Language::default())
        .unwrap_err();
    assert_eq!(error, TranslateError::Timeout);
    assert_eq!(
        error.to_string(),
        "The translation service took too long to answer. Try again."
    );
}

#[test]
fn http_failures_report_their_status() {
    let error = error_for(http("503 Service Unavailable", "<html>busy</html>"));
    assert_eq!(error, TranslateError::Status(503));
    assert_eq!(
        error.to_string(),
        "The translation service answered with an error (HTTP status 503)."
    );
}

#[test]
fn a_failure_status_inside_a_200_response_is_not_a_translation() {
    for status in [json!(403), json!("403")] {
        let error = error_for(refused(status, "SOMETHING WENT WRONG"));
        assert_eq!(error, TranslateError::Status(403));
    }
}

#[test]
fn quota_is_recognized_in_every_place_it_can_appear() {
    let warning = "MYMEMORY WARNING: YOU USED ALL AVAILABLE FREE TRANSLATIONS FOR TODAY.";
    let finished = json!({
        "responseData": {"translatedText": "x"},
        "quotaFinished": true,
        "responseStatus": 200,
    });
    for response in [
        http("429 Too Many Requests", ""),
        refused(json!(429), "anything"),
        refused(json!("429"), "anything"),
        refused(json!(403), warning),
        refused(json!(200), warning),
        http("200 OK", &finished.to_string()),
    ] {
        let error = error_for(response);
        assert_eq!(error, TranslateError::Quota);
        assert_eq!(
            error.to_string(),
            "The translation service's free limit is used up. Try again later."
        );
    }
}

#[test]
fn unusable_answers_are_malformed() {
    let no_status = json!({"responseData": {"translatedText": "x"}}).to_string();
    let no_text = json!({"responseData": {}, "responseStatus": 200}).to_string();
    let null_text =
        json!({"responseData": {"translatedText": null}, "responseStatus": 200}).to_string();
    let empty_text =
        json!({"responseData": {"translatedText": " "}, "responseStatus": 200}).to_string();
    for body in [
        "",
        "<html>",
        "[]",
        &no_status,
        &no_text,
        &null_text,
        &empty_text,
    ] {
        let error = error_for(http("200 OK", body));
        assert_eq!(error, TranslateError::MalformedResponse, "for {body:?}");
        assert_eq!(
            error.to_string(),
            "The translation service sent an answer that could not be read."
        );
    }
    let not_http = error_for("not HTTP at all\r\n\r\n".to_owned());
    assert_eq!(not_http, TranslateError::MalformedResponse);
}

#[test]
fn text_already_in_the_target_language_is_explained() {
    let error = error_for(refused(
        json!("403"),
        "PLEASE SELECT TWO DISTINCT LANGUAGES",
    ));
    assert_eq!(error, TranslateError::SameLanguage);
    assert_eq!(
        error.to_string(),
        "The text is already in the target language."
    );
}

#[test]
fn a_piece_already_in_the_target_language_stays_as_it_is() {
    let server = Server::start(|request| {
        if request.q.contains("Hola") {
            refused(json!("403"), "PLEASE SELECT TWO DISTINCT LANGUAGES")
        } else {
            translated("traducido")
        }
    });
    let spanish = "Hola. ".repeat(82);
    let text = format!("{spanish}\n{}", "Other words. ".repeat(38).trim_end());
    let answer = server.translator().translate(&text, &Language::default());
    assert_eq!(answer, Ok(format!("{spanish}\ntraducido")));
}

#[test]
fn an_unknown_target_language_is_named() {
    let server = Server::start(|_| refused(json!("403"), "'XX' IS AN INVALID TARGET LANGUAGE ."));
    let target: Language = "xx".parse().unwrap();
    let error = server.translator().translate(SECRET, &target).unwrap_err();
    assert_eq!(error, TranslateError::UnsupportedLanguage(target));
    assert_eq!(
        error.to_string(),
        "The translation service does not support the language \"xx\"."
    );
}

#[test]
fn text_over_the_total_limit_makes_no_request() {
    let server = Server::start(|request| translated(&request.q));
    let translator = server.translator();
    // Characters count, not bytes, and the whitespace around the text does not.
    for longest in ["é ".repeat(1000), format!("\n{}\n", "é".repeat(2000))] {
        let answer = translator.translate(&longest, &Language::default());
        assert_eq!(answer, Ok(longest));
    }
    let blank = " ".repeat(2001);
    let answer = translator.translate(&blank, &Language::default());
    assert_eq!(answer, Ok(blank));

    let requests = server.received().len();
    let error = translator
        .translate(&"é".repeat(2001), &Language::default())
        .unwrap_err();
    assert_eq!(error, TranslateError::TooLong { limit: 2000 });
    assert_eq!(
        error.to_string(),
        "The text is too long to translate. The limit is 2000 characters."
    );
    assert_eq!(server.received().len(), requests);
}

#[test]
fn a_piece_that_fails_for_a_moment_is_sent_once_more() {
    let dropped = failing_once(String::new);
    let unavailable = failing_once(|| http("503 Service Unavailable", ""));
    let unavailable_inside = failing_once(|| refused(json!("500"), "SOMETHING WENT WRONG"));
    for server in [dropped, unavailable, unavailable_inside] {
        let answer = server.translator().translate("Hi", &Language::default());
        assert_eq!(answer.as_deref(), Ok("Hola"));
        let received = server.received();
        assert_eq!(received.len(), 2);
        assert_eq!(received[0], received[1]);
    }
}

#[test]
fn a_piece_that_takes_too_long_is_sent_once_more() {
    let server = failing_once(|| {
        thread::sleep(Duration::from_millis(600));
        translated("late")
    });
    let translator = MyMemory::with_endpoint(server.url(), Duration::from_millis(500));
    let answer = translator.translate("Hi", &Language::default());
    assert_eq!(answer.as_deref(), Ok("Hola"));
    assert_eq!(server.received().len(), 2);
}

#[test]
fn a_piece_is_never_sent_a_third_time() {
    let server = Server::start(|request| {
        if request.q.contains("last") {
            http("502 Bad Gateway", "")
        } else {
            translated("ok")
        }
    });
    let text = format!("{}The last one.", "A sentence. ".repeat(60));
    let answer = server.translator().translate(&text, &Language::default());
    assert_eq!(answer, Err(TranslateError::Status(502)));
    let received = server.received();
    assert_eq!(received.len(), 3);
    assert_eq!(received[1], received[2]);
}

#[test]
fn a_failure_that_would_repeat_is_not_sent_again() {
    for (response, error) in [
        (http("429 Too Many Requests", ""), TranslateError::Quota),
        (
            refused(json!(503), "MYMEMORY WARNING: YOU USED ALL"),
            TranslateError::Quota,
        ),
        (http("404 Not Found", ""), TranslateError::Status(404)),
        (http("302 Found", ""), TranslateError::Status(302)),
        (refused(json!(403), "INVALID"), TranslateError::Status(403)),
        (http("200 OK", "{"), TranslateError::MalformedResponse),
        (
            refused(json!(403), "PLEASE SELECT TWO DISTINCT LANGUAGES"),
            TranslateError::SameLanguage,
        ),
    ] {
        let server = Server::start(move |_| response.clone());
        let answer = server.translator().translate("Hi", &Language::default());
        assert_eq!(answer, Err(error.clone()));
        assert_eq!(server.received().len(), 1, "for {error:?}");
    }
}

#[test]
fn one_deadline_covers_every_piece() {
    let server = Server::start(|_| {
        thread::sleep(Duration::from_millis(100));
        translated("ok")
    });
    let translator = server
        .translator()
        .with_deadline(Duration::from_millis(250));
    // Four pieces, each one faster than the deadline.
    let answer = translator.translate(&"a".repeat(2000), &Language::default());
    assert_eq!(answer, Err(TranslateError::Timeout));
    assert!(server.received().len() < 4);
}

#[test]
fn the_deadline_also_covers_the_second_try() {
    let server = Server::start(|_| {
        thread::sleep(Duration::from_secs(3));
        translated("late")
    });
    let translator = MyMemory::with_endpoint(server.url(), Duration::from_millis(400))
        .with_deadline(Duration::from_millis(500));
    let start = Instant::now();
    let answer = translator.translate("Hi", &Language::default());
    assert_eq!(answer, Err(TranslateError::Timeout));
    let elapsed = start.elapsed();
    assert!(elapsed >= Duration::from_millis(490), "no second try");
    assert!(elapsed < Duration::from_millis(790), "took {elapsed:?}");
}

#[test]
fn nothing_more_is_sent_once_nobody_wants_the_translation() {
    let text = "One sentence. ".repeat(100);
    let server = Server::start(|_| translated("Una frase."));
    let translator = server.translator();
    let translate = |is_wanted: &dyn Fn() -> bool| {
        translator.translate_while_wanted(&text, &Language::default(), is_wanted)
    };

    assert_eq!(translate(&|| false), Err(TranslateError::Cancelled));
    assert_eq!(server.received().len(), 0);

    let first_piece_only = || server.received().is_empty();
    assert_eq!(translate(&first_piece_only), Err(TranslateError::Cancelled));
    assert_eq!(server.received().len(), 1);

    assert!(translate(&|| true).is_ok());
    assert!(server.received().len() > 2);
}

#[test]
fn a_failed_piece_is_not_sent_again_once_nobody_wants_it() {
    let server = failing_once(|| http("503 Service Unavailable", ""));
    let answer = server
        .translator()
        .translate_while_wanted("Hello", &Language::default(), &|| {
            server.received().is_empty()
        });
    assert_eq!(answer, Err(TranslateError::Cancelled));
    assert_eq!(server.received().len(), 1);
}

#[test]
fn a_connection_that_is_not_secure_is_explained_and_not_tried_again() {
    let not_tls = http("200 OK", SECRET).into_bytes();
    let bad_certificate = tls_handshake_with_certificate(b"not a certificate");
    for answer in [not_tls, bad_certificate] {
        let (url, connections) = start_tls(answer);
        let translator = MyMemory::with_endpoint(&url, Duration::from_secs(10));
        let error = translator
            .translate(SECRET, &Language::default())
            .unwrap_err();
        assert_eq!(error, TranslateError::Tls);
        assert_eq!(
            error.to_string(),
            "Could not make a secure connection to the translation service. Check this \
             computer's date and time, and its antivirus or proxy."
        );
        assert_eq!(connections.load(Ordering::SeqCst), 1);
    }
}

#[test]
fn errors_never_repeat_the_text() {
    let unreachable = MyMemory::with_endpoint("http://127.0.0.1:1/get", Duration::from_secs(10));
    let bad_endpoint = MyMemory::with_endpoint("not a url", Duration::from_secs(10));
    let target = Language::default();
    let mut errors = vec![
        unreachable.translate(SECRET, &target).unwrap_err(),
        bad_endpoint.translate(SECRET, &target).unwrap_err(),
    ];
    for response in [
        http("400 Bad Request", SECRET),
        http("200 OK", SECRET),
        refused(json!(403), SECRET),
        refused(json!(429), SECRET),
        // Redirects are not followed: the new address could repeat the text or drop HTTPS.
        format!(
            "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/?q=Selected\r\n{}\r\n",
            "Content-Length: 0\r\n"
        ),
    ] {
        errors.push(error_for(response));
    }
    for error in errors {
        let shown = format!("{error} {error:?}");
        assert!(!shown.contains("Selected") && !shown.contains("秘密"));
        assert!(std::error::Error::source(&error).is_none());
        assert!(!error.to_string().is_empty());
    }
}

#[test]
fn language_codes_are_checked_before_any_request() {
    assert_eq!(Language::default().as_str(), "es");
    for code in ["es", "fil", "zh-CN", "pt-BR", "sr-Latn-RS"] {
        assert_eq!(code.parse::<Language>().unwrap().to_string(), code);
    }
    for code in ["", "e", "español", "es|fr", "es fr", "es-", "-es", "es&q=x"] {
        let error = code.parse::<Language>().unwrap_err();
        assert_eq!(
            error.to_string(),
            "not a language code; use one like \"es\" or \"zh-CN\""
        );
    }
}
