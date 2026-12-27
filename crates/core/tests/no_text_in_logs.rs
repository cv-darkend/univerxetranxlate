//! Alone in its file because a logger belongs to the whole process.

mod support;

use std::sync::Mutex;

use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use support::{Server, http, translated};
use univerxetranxlate_core::translate::{Language, Translator};

static RECORDS: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Recorder;

impl log::Log for Recorder {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }

    fn log(&self, record: &log::Record) {
        RECORDS.lock().unwrap().push(record.args().to_string());
    }

    fn flush(&self) {}
}

#[test]
fn the_text_and_its_translation_never_reach_the_log() {
    log::set_logger(&Recorder).unwrap();
    log::set_max_level(log::LevelFilter::Trace);

    let target = Language::default();
    let server = Server::start(|_| translated("traducido"));
    server
        .translator()
        .translate("秘密secret", &target)
        .unwrap();
    let server = Server::start(|_| http("500 Internal Server Error", "秘密secret"));
    server
        .translator()
        .translate("秘密secret", &target)
        .unwrap_err();

    let records = RECORDS.lock().unwrap();
    assert!(!records.is_empty(), "the HTTP client logged nothing");
    let encoded = utf8_percent_encode("秘密", NON_ALPHANUMERIC).to_string();
    for record in records.iter() {
        for text in ["secret", "秘密", "traducido", &encoded] {
            assert!(!record.contains(text), "logged: {record}");
        }
    }
}
