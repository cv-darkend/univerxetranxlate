//! The MyMemory provider: <https://mymemory.translated.net/doc/spec.php>.

use std::io::ErrorKind;
use std::time::{Duration, Instant};

use serde_json::Value;
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig};

use crate::split::split_text;
use crate::translate::{Language, TranslateError, Translator};

/// The service's documented limit for the `q` parameter, in UTF-8 bytes before URL encoding.
const MAX_TEXT_BYTES: usize = 500;
/// Far above a real answer, which repeats 500 bytes of text a few times.
const MAX_RESPONSE_BYTES: u64 = 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(15);
/// Enough for one piece to time out twice.
const DEADLINE: Duration = Duration::from_secs(30);
/// The longest text to translate, in Unicode characters (`char`), without the whitespace around
/// it, which is never sent. The documentation gives 5000 characters a day for anonymous use but
/// not how it counts them. With this limit one text cannot use them all, even if every piece is
/// sent twice.
const MAX_TEXT_CHARS: usize = 2000;

/// Translates with MyMemory's free service: anonymous, limited to 5000 characters a day.
///
/// Text over 2000 characters is refused without a request. Long text needs several requests, sent
/// one after another. A request that times out, cannot reach the service or gets a 5xx status is
/// sent once more.
pub struct MyMemory {
    agent: Agent,
    endpoint: String,
    timeout: Duration,
    deadline: Duration,
}

impl MyMemory {
    pub const ENDPOINT: &str = "https://api.mymemory.translated.net/get";

    /// Uses the real service, with 15 seconds for each request and 30 for a whole translation.
    pub fn new() -> Self {
        Self::with_endpoint(Self::ENDPOINT, TIMEOUT)
    }

    /// Uses another server that speaks the same protocol, such as a test server. `timeout` covers
    /// one whole request, from the name lookup to the last byte. A whole translation has 30
    /// seconds; [`with_deadline`](Self::with_deadline) changes that.
    pub fn with_endpoint(endpoint: &str, timeout: Duration) -> Self {
        let tls = TlsConfig::builder()
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        let agent = Agent::config_builder()
            .tls_config(tls)
            .timeout_global(Some(timeout))
            .user_agent(concat!("univerxetranxlate/", env!("CARGO_PKG_VERSION")))
            // The body of a failure can explain it.
            .http_status_as_error(false)
            // A redirect could take the text to another host.
            .max_redirects(0)
            .max_redirects_will_error(false)
            .build()
            .new_agent();
        Self {
            agent,
            endpoint: endpoint.to_owned(),
            timeout,
            deadline: DEADLINE,
        }
    }

    /// Changes the time that one whole translation may take, with all its requests.
    pub fn with_deadline(mut self, deadline: Duration) -> Self {
        self.deadline = deadline;
        self
    }

    /// Translates one text within the size limit, for a translation that began at `start`. Tries
    /// once more if the failure can be a passing one.
    fn request(
        &self,
        text: &str,
        target: &Language,
        start: Instant,
        is_wanted: &dyn Fn() -> bool,
    ) -> Result<String, TranslateError> {
        match self.request_once(text, target, start, is_wanted) {
            Err(
                TranslateError::Timeout
                | TranslateError::Network
                | TranslateError::Status(500..=599),
            ) => self.request_once(text, target, start, is_wanted),
            result => result,
        }
    }

    fn request_once(
        &self,
        text: &str,
        target: &Language,
        start: Instant,
        is_wanted: &dyn Fn() -> bool,
    ) -> Result<String, TranslateError> {
        if !is_wanted() {
            return Err(TranslateError::Cancelled);
        }
        let left = self.deadline.saturating_sub(start.elapsed());
        if left.is_zero() {
            return Err(TranslateError::Timeout);
        }
        let mut request = self.agent.get(&self.endpoint);
        // Only when needed: with its own settings, a request that opens a connection loads the
        // system's certificates again.
        if left < self.timeout {
            request = request.config().timeout_global(Some(left)).build();
        }
        let mut response = request
            .query("q", text)
            // "Autodetect" is not in the documentation, but the service accepts it and reports
            // the language it found.
            .query("langpair", format!("Autodetect|{target}"))
            .call()
            .map_err(readable)?;
        let status = response.status().as_u16();
        let body = response
            .body_mut()
            .with_config()
            .limit(MAX_RESPONSE_BYTES)
            .read_to_vec()
            .map_err(readable)?;
        interpret(status, &body, target)
    }
}

impl Default for MyMemory {
    fn default() -> Self {
        Self::new()
    }
}

impl Translator for MyMemory {
    /// Sends the text in pieces if it is over the service's limit. The whitespace around each
    /// piece is not sent: it is copied to the result, so line breaks between pieces survive.
    fn translate_while_wanted(
        &self,
        text: &str,
        target: &Language,
        is_wanted: &dyn Fn() -> bool,
    ) -> Result<String, TranslateError> {
        if text.trim().chars().count() > MAX_TEXT_CHARS {
            return Err(TranslateError::TooLong {
                limit: MAX_TEXT_CHARS,
            });
        }
        let start = Instant::now();
        let mut result = String::new();
        let mut previous = None;
        let mut any_translated = false;
        let mut any_in_target = false;
        for piece in split_text(text, MAX_TEXT_BYTES) {
            let words = piece.trim();
            if words.is_empty() {
                result.push_str(piece);
                previous = None;
                continue;
            }
            let translated = match self.request(words, target, start, is_wanted) {
                Ok(translated) => {
                    any_translated = true;
                    translated
                }
                Err(TranslateError::SameLanguage) => {
                    any_in_target = true;
                    words.to_owned()
                }
                Err(error) => return Err(error),
            };
            let leading = &piece[..piece.len() - piece.trim_start().len()];
            let trailing = &piece[piece.trim_end().len()..];
            if leading.is_empty()
                && previous.is_some_and(is_written_without_spaces)
                && !uses_no_spaces(target)
            {
                result.push(' ');
            }
            result.push_str(leading);
            result.push_str(translated.trim());
            result.push_str(trailing);
            previous = piece.chars().next_back();
        }
        if any_in_target && !any_translated {
            return Err(TranslateError::SameLanguage);
        }
        Ok(result)
    }
}

/// Whether the character belongs to a script that puts no space between sentences or words, such
/// as Japanese, Chinese or Thai.
fn is_written_without_spaces(c: char) -> bool {
    matches!(
        c,
        '\u{0e00}'..='\u{0eff}' // Thai, Lao
        | '\u{1000}'..='\u{109f}' // Burmese
        | '\u{1780}'..='\u{17ff}' // Khmer
        | '\u{3001}'..='\u{30ff}' // CJK punctuation, kana
        | '\u{3400}'..='\u{9fff}' // CJK ideographs
        | '\u{f900}'..='\u{faff}'
        | '\u{ff00}'..='\u{ffef}' // Full-width punctuation, half-width kana
        | '\u{20000}'..='\u{3ffff}'
    )
}

fn uses_no_spaces(language: &Language) -> bool {
    let code = language.as_str();
    let primary = code.split('-').next().unwrap_or(code);
    ["ja", "zh", "th", "lo", "my", "km"]
        .iter()
        .any(|other| primary.eq_ignore_ascii_case(other))
}

/// Reads an answer, which can carry a failure even when the HTTP status is 200.
fn interpret(http_status: u16, body: &[u8], target: &Language) -> Result<String, TranslateError> {
    let answer: Value = serde_json::from_slice(body).unwrap_or_default();
    // A number in good answers, sometimes a string in failures.
    let status = match &answer["responseStatus"] {
        Value::String(status) => status.parse().ok(),
        status => status.as_u64().and_then(|status| status.try_into().ok()),
    };
    let text = answer["responseData"]["translatedText"]
        .as_str()
        .unwrap_or_default();

    // The service puts its own notices where the translation should be.
    if http_status == 429
        || status == Some(429)
        || answer["quotaFinished"] == true
        || text.starts_with("MYMEMORY WARNING:")
    {
        return Err(TranslateError::Quota);
    }
    let failure = match status {
        _ if !(200..300).contains(&http_status) => http_status,
        Some(200) if !text.trim().is_empty() => return Ok(text.to_owned()),
        Some(200) | None => return Err(TranslateError::MalformedResponse),
        Some(status) => status,
    };
    let details = answer["responseDetails"].as_str().unwrap_or(text);
    Err(if details.contains("TWO DISTINCT LANGUAGES") {
        TranslateError::SameLanguage
    } else if details.contains("INVALID TARGET LANGUAGE") {
        TranslateError::UnsupportedLanguage(target.clone())
    } else {
        TranslateError::Status(failure)
    })
}

/// Drops the HTTP client's message, which can hold the URL and so the text.
fn readable(error: ureq::Error) -> TranslateError {
    match error {
        ureq::Error::Timeout(_) => TranslateError::Timeout,
        ureq::Error::Protocol(_)
        | ureq::Error::BodyExceedsLimit(_)
        | ureq::Error::LargeResponseHeader(..) => TranslateError::MalformedResponse,
        ureq::Error::Tls(_) | ureq::Error::Rustls(_) | ureq::Error::Pem(_) => TranslateError::Tls,
        // How rustls reports a failed handshake or a refused certificate through the socket.
        ureq::Error::Io(error) if error.kind() == ErrorKind::InvalidData => TranslateError::Tls,
        _ => TranslateError::Network,
    }
}
