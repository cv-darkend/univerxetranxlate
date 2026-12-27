//! A local HTTP server that stands in for MyMemory.

// Each test file compiles its own copy and uses a part of it.
#![allow(dead_code)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use percent_encoding::percent_decode_str;
use serde_json::json;
use univerxetranxlate_core::mymemory::MyMemory;

/// The query parameters of one received request, decoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Received {
    pub q: String,
    pub langpair: String,
    pub other_parameters: Vec<String>,
}

pub struct Server {
    url: String,
    received: Arc<Mutex<Vec<Received>>>,
}

impl Server {
    /// Answers each request with the raw HTTP response that `answer` returns.
    pub fn start(answer: impl Fn(&Received) -> String + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/get", listener.local_addr().unwrap());
        let received = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&received);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let Some(Ok(request_line)) = lines.next() else {
                    continue;
                };
                while lines.next().is_some_and(|line| !line.unwrap().is_empty()) {}
                let request = parse(&request_line);
                log.lock().unwrap().push(request.clone());
                // The client may already be gone, as in the timeout test.
                let _ = stream.write_all(answer(&request).as_bytes());
            }
        });
        Self { url, received }
    }

    pub fn translator(&self) -> MyMemory {
        MyMemory::with_endpoint(&self.url, Duration::from_secs(10))
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn received(&self) -> Vec<Received> {
        self.received.lock().unwrap().clone()
    }
}

/// A server that answers the start of each TLS connection with these raw bytes. Returns its
/// `https` address and the number of connections so far.
pub fn start_tls(answer: Vec<u8>) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("https://{}/get", listener.local_addr().unwrap());
    let connections = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&connections);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            count.fetch_add(1, Ordering::SeqCst);
            // One record: its type, its version, the length of the rest and the rest.
            let mut header = [0; 5];
            stream.read_exact(&mut header).unwrap();
            let mut hello = vec![0; u16::from_be_bytes([header[3], header[4]]).into()];
            stream.read_exact(&mut hello).unwrap();
            stream.write_all(&answer).unwrap();
            // Closing first could reset the connection before the client reads the answer.
            let _ = stream.read_to_end(&mut Vec::new());
        }
    });
    (url, connections)
}

/// A server's side of a TLS 1.2 handshake up to where the client checks the certificate, which
/// that version sends unencrypted.
pub fn tls_handshake_with_certificate(certificate: &[u8]) -> Vec<u8> {
    let with_length = |bytes: &[u8]| {
        let length = u32::try_from(bytes.len()).unwrap().to_be_bytes();
        [&length[1..], bytes].concat()
    };
    let hello = [
        &[3, 3][..],      // TLS 1.2
        &[7; 32],         // Random
        &[0],             // No session
        &[0xc0, 0x2b, 0], // ECDHE-ECDSA with AES-128-GCM, no compression
    ]
    .concat();
    let key_exchange = [
        &[3, 0, 0x1d, 32][..], // X25519
        &[9; 32],              // Key
        &[4, 3, 0, 8],         // ECDSA with SHA-256
        &[1; 8],               // Signature
    ]
    .concat();
    let messages = [
        (2, hello),
        (11, with_length(&with_length(certificate))),
        (12, key_exchange),
        (14, Vec::new()),
    ]
    .map(|(kind, body)| [&[kind][..], &with_length(&body)].concat())
    .concat();
    let length = u16::try_from(messages.len()).unwrap().to_be_bytes();
    [&[22, 3, 3][..], &length, &messages].concat()
}

fn parse(request_line: &str) -> Received {
    let target = request_line.split(' ').nth(1).unwrap();
    let mut request = Received {
        q: String::new(),
        langpair: String::new(),
        other_parameters: Vec::new(),
    };
    for parameter in target.split_once('?').unwrap().1.split('&') {
        let (name, value) = parameter.split_once('=').unwrap();
        let value = percent_decode_str(value)
            .decode_utf8()
            .unwrap()
            .into_owned();
        match name {
            "q" => request.q = value,
            "langpair" => request.langpair = value,
            _ => request.other_parameters.push(name.to_owned()),
        }
    }
    request
}

pub fn http(status: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// The shape the real service returned on 2026-12-27, without its `matches`.
pub fn translated(text: &str) -> String {
    let body = json!({
        "responseData": {"translatedText": text, "match": 0.85, "detectedLanguage": "en"},
        "quotaFinished": false,
        "mtLangSupported": null,
        "responseDetails": "",
        "responseStatus": 200,
        "responderId": null,
        "exception_code": null,
        "matches": [],
    });
    http("200 OK", &body.to_string())
}

/// An error inside a 200 response. MyMemory writes the message in both fields.
pub fn refused(status: serde_json::Value, message: &str) -> String {
    let body = json!({
        "responseData": {"translatedText": message},
        "quotaFinished": null,
        "responseDetails": message,
        "responseStatus": status,
        "matches": "",
    });
    http("200 OK", &body.to_string())
}
