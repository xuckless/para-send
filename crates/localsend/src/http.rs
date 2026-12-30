//! As much of HTTP/1.1 as LocalSend speaks, both ways. Everything read here was written by a stranger.

use std::io::{self, BufRead, Read, Write};

const LONGEST_HEAD: u64 = 16 << 10;
/// Room for a list of many thousand files, and a bound on what a stranger can make us hold.
const LONGEST_JSON: u64 = 16 << 20;

/// The first line and the headers.
pub struct Head {
    pub first: String,
    headers: Vec<(String, String)>,
}

impl Head {
    /// `None` when the other side closed the connection instead of saying more.
    pub fn read(from: &mut impl BufRead) -> io::Result<Option<Self>> {
        let mut from = from.take(LONGEST_HEAD);
        let first = line(&mut from)?;
        if first.is_empty() {
            return Ok(None);
        }
        let mut headers = Vec::new();
        loop {
            let header = line(&mut from)?;
            if header.is_empty() {
                return if from.limit() == 0 {
                    Err(bad("too many headers"))
                } else {
                    Ok(Some(Self { first, headers }))
                };
            }
            let (name, value) = header.split_once(':').ok_or_else(|| bad("a header without a name"))?;
            headers.push((name.to_ascii_lowercase(), value.trim().to_owned()));
        }
    }

    fn says(&self, name: &str, value: &str) -> bool {
        self.header(name).is_some_and(|said| said.eq_ignore_ascii_case(value))
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(known, _)| known == name).map(|(_, value)| value.as_str())
    }

    pub fn is_last(&self) -> bool {
        self.says("connection", "close")
    }

    pub fn body<'a, R: BufRead>(&self, from: &'a mut R) -> io::Result<Body<'a, R>> {
        let (left, ends) = match self.header("content-length") {
            _ if self.says("transfer-encoding", "chunked") => (0, Ends::AfterEmptyChunk),
            Some(length) => (length.parse().map_err(|_| bad("a length that is no number"))?, Ends::Here),
            None => (0, Ends::Here),
        };
        Ok(Body { from, left, ends })
    }

    pub fn json(&self, from: &mut impl BufRead) -> io::Result<Vec<u8>> {
        let mut json = Vec::new();
        self.body(from)?.take(LONGEST_JSON + 1).read_to_end(&mut json)?;
        if json.len() as u64 > LONGEST_JSON { Err(bad("too long a message")) } else { Ok(json) }
    }
}

/// What follows a head, up to its end and no further.
pub struct Body<'a, R> {
    from: &'a mut R,
    /// Of this chunk, or of all of it when it has no chunks.
    left: u64,
    ends: Ends,
}

/// Where it ends once nothing is [left](Body::left).
#[derive(PartialEq)]
enum Ends {
    Here,
    AfterEmptyChunk,
}

impl<R: BufRead> Read for Body<'_, R> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 && self.ends == Ends::AfterEmptyChunk {
            let size = line(&mut self.from.take(LONGEST_HEAD))?;
            let size = size.split(';').next().unwrap_or_default().trim();
            self.left = u64::from_str_radix(size, 16).map_err(|_| bad("a chunk without a size"))?;
            if self.left == 0 {
                let mut trailers = self.from.take(LONGEST_HEAD);
                while !line(&mut trailers)?.is_empty() {}
                self.ends = Ends::Here;
            }
        }
        let count = self.from.take(self.left).read(into)?;
        self.left -= count as u64;
        if count > 0
            && self.left == 0
            && self.ends == Ends::AfterEmptyChunk
            && !line(&mut self.from.take(2))?.is_empty()
        {
            return Err(bad("a chunk longer than it said"));
        }
        Ok(count)
    }
}

/// Without its end. Empty at the end of the connection, too.
fn line(from: &mut impl BufRead) -> io::Result<String> {
    let mut line = String::new();
    from.read_line(&mut line)?;
    Ok(line.trim_end_matches(['\r', '\n']).to_owned())
}

fn bad(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

pub fn write_request(to: &mut (impl Write + ?Sized), path: &str, kind: &str, length: u64) -> io::Result<()> {
    write!(to, "POST {path} HTTP/1.1\r\nHost: localsend\r\nContent-Type: {kind}\r\nContent-Length: {length}\r\n\r\n")
}

pub fn write_answer(to: &mut (impl Write + ?Sized), status: u16, json: &[u8], is_last: bool) -> io::Result<()> {
    let connection = if is_last { "Connection: close\r\n" } else { "" };
    // An answer without a body has no length either.
    let length = if status == 204 { String::new() } else { format!("Content-Length: {}\r\n", json.len()) };
    // The words after the number are for people, and nobody reads them.
    write!(to, "HTTP/1.1 {status} .\r\nContent-Type: application/json\r\n{length}{connection}\r\n")?;
    to.write_all(json)?;
    to.flush()
}

/// `text` as it can stand in an address.
pub fn escaped(text: &str) -> String {
    let safe = |byte: u8| byte.is_ascii_alphanumeric() || b"-._~".contains(&byte);
    text.bytes().map(|byte| if safe(byte) { char::from(byte).to_string() } else { format!("%{byte:02X}") }).collect()
}

/// What `name` is in the part of an address after the `?`. Ours are plain letters, so nothing is unescaped.
pub fn asked<'a>(query: &'a str, name: &str) -> Option<&'a str> {
    query.split('&').filter_map(|pair| pair.split_once('=')).find(|(known, _)| *known == name).map(|(_, value)| value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_body_ends_where_it_says() {
        for (name, message, expected) in [
            ("sized", "Content-Length: 5\r\n\r\nhellomore", Some("hello")),
            ("none", "\r\nmore", Some("")),
            ("chunked", "Transfer-Encoding: chunked\r\n\r\n3\r\nhel\r\n2;x=y\r\nlo\r\n0\r\n\r\nmore", Some("hello")),
            ("trailers", "transfer-encoding: chunked\r\n\r\n1\r\nh\r\n0\r\nA: b\r\n\r\nmore", Some("h")),
            ("chunk without a size", "Transfer-Encoding: chunked\r\n\r\nx\r\nhel\r\n", None),
            ("chunk too long", "Transfer-Encoding: chunked\r\n\r\n2\r\nhello\r\n0\r\n\r\n", None),
            ("length of nothing", "Content-Length: many\r\n\r\n", None),
        ] {
            let message = format!("POST / HTTP/1.1\r\n{message}");
            let mut from = message.as_bytes();
            let head = Head::read(&mut from).unwrap().unwrap();
            let body = head.json(&mut from).ok().map(|body| String::from_utf8(body).unwrap());
            assert_eq!(body.as_deref(), expected, "{name}");
            if expected.is_some() {
                assert_eq!(from, b"more", "{name}: the next message is left alone");
            }
        }
    }

    #[test]
    fn heads_are_bounded() {
        let endless = format!("GET / HTTP/1.1\r\nA: {}", "a".repeat(1 << 20));
        for (name, message, is_fine) in [
            ("gone", "", true),
            ("no name", "GET / HTTP/1.1\r\nnonsense\r\n\r\n", false),
            ("endless", endless.as_str(), false),
        ] {
            assert_eq!(Head::read(&mut message.as_bytes()).is_ok_and(|head| head.is_none()), is_fine, "{name}");
        }
    }
}
