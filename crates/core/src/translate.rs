//! What every translation provider offers, independent of the provider.

use std::fmt;
use std::str::FromStr;

/// A translation provider.
///
/// Both functions block until the answer arrives or fails, so call them from a background thread.
pub trait Translator: Send + Sync {
    /// Translates `text` into `target`, detecting the source language.
    ///
    /// Text without any visible character is returned as it is, without a request.
    fn translate(&self, text: &str, target: &Language) -> Result<String, TranslateError> {
        self.translate_while_wanted(text, target, &|| true)
    }

    /// Like [`translate`](Self::translate), but asks `is_wanted` before each request and fails
    /// with [`TranslateError::Cancelled`] as soon as it says no. A request that was already sent
    /// is not interrupted.
    fn translate_while_wanted(
        &self,
        text: &str,
        target: &Language,
        is_wanted: &dyn Fn() -> bool,
    ) -> Result<String, TranslateError>;
}

/// A language code such as `es` or `zh-CN`. The default is Spanish.
///
/// Parsing checks only the shape of the code; the provider decides whether it supports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Language(String);

impl Language {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for Language {
    fn default() -> Self {
        Self("es".to_owned())
    }
}

impl fmt::Display for Language {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for Language {
    type Err = InvalidLanguage;

    fn from_str(code: &str) -> Result<Self, Self::Err> {
        let mut parts = code.split('-');
        let language = parts.next().unwrap_or_default();
        let valid = (2..=3).contains(&language.len())
            && language.bytes().all(|b| b.is_ascii_alphabetic())
            && parts.all(|part| {
                (2..=8).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_alphanumeric())
            });
        if valid {
            Ok(Self(code.to_owned()))
        } else {
            Err(InvalidLanguage)
        }
    }
}

/// The given text does not have the shape of a language code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidLanguage;

impl fmt::Display for InvalidLanguage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not a language code; use one like \"es\" or \"zh-CN\"")
    }
}

impl std::error::Error for InvalidLanguage {}

/// Why a translation failed. `Display` is the message for the user.
///
/// It never holds the text, nor the provider's or the HTTP client's own message, because those
/// can repeat it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TranslateError {
    /// The service could not be reached, or the connection broke.
    Network,
    /// No secure connection: the TLS handshake failed or the certificate was not accepted.
    Tls,
    /// The service did not answer in time.
    Timeout,
    /// The service answered with this HTTP status, in the response or inside its body.
    Status(u16),
    /// The service's free limit is used up.
    Quota,
    /// The answer was not the expected JSON, or had no translation.
    MalformedResponse,
    /// The text is already in the target language.
    SameLanguage,
    /// The service does not know the target language.
    UnsupportedLanguage(Language),
    /// The text has more characters than the provider sends for one translation.
    TooLong { limit: usize },
    /// Nobody wants the translation any more.
    Cancelled,
}

impl fmt::Display for TranslateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::Network => {
                "Could not reach the translation service. Check your internet connection."
            }
            Self::Tls => {
                "Could not make a secure connection to the translation service. Check this \
                 computer's date and time, and its antivirus or proxy."
            }
            Self::Timeout => "The translation service took too long to answer. Try again.",
            Self::Status(status) => {
                return write!(
                    f,
                    "The translation service answered with an error (HTTP status {status})."
                );
            }
            Self::Quota => "The translation service's free limit is used up. Try again later.",
            Self::MalformedResponse => {
                "The translation service sent an answer that could not be read."
            }
            Self::SameLanguage => "The text is already in the target language.",
            Self::Cancelled => "The translation was cancelled.",
            Self::UnsupportedLanguage(language) => {
                return write!(
                    f,
                    "The translation service does not support the language \"{language}\"."
                );
            }
            Self::TooLong { limit } => {
                return write!(
                    f,
                    "The text is too long to translate. The limit is {limit} characters."
                );
            }
        };
        f.write_str(message)
    }
}

impl std::error::Error for TranslateError {}
