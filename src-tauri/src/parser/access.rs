use self::error::Error;
use crate::parser::tokenizer::{self, Parser};
use crate::parser::{Context, tokenizer::Tokenizer};
use crate::util;
use duckdb::ToSql;
use std::borrow::Cow;
use std::hint::cold_path;
use std::str::{FromStr, Utf8Error};
use time::format_description::BorrowedFormatItem;
use time::macros::format_description;

const ACCESS_LOG_TIME_FORMAT: &[BorrowedFormatItem] =
    format_description!("[hour]:[minute]:[second]");
const ACCESS_LOG_DATE_FORMAT: &[BorrowedFormatItem] = format_description!("[year]-[month]-[day]");

#[derive(Debug)]
pub enum HttpMethod {
    GET,
    POST,
    DELETE,
    PATCH,
    PUT,
    HEAD,
    CONNECT,
    OPTIONS,
    TRACE,
    // Not yet implemented by browsers, but will be in the future ig
    QUERY,
}

impl ToSql for HttpMethod {
    fn to_sql(&self) -> duckdb::Result<duckdb::types::ToSqlOutput<'_>> {
        Ok(self.as_str().into())
    }
}

impl HttpMethod {
    pub fn as_str(&self) -> &'static str {
        match self {
            HttpMethod::GET => "GET",
            HttpMethod::POST => "POST",
            HttpMethod::DELETE => "DELETE",
            HttpMethod::PATCH => "PATCH",
            HttpMethod::PUT => "PUT",
            HttpMethod::HEAD => "HEAD",
            HttpMethod::CONNECT => "CONNECT",
            HttpMethod::OPTIONS => "OPTIONS",
            HttpMethod::TRACE => "TRACE",
            HttpMethod::QUERY => "QUERY",
        }
    }
}

impl FromStr for HttpMethod {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "GET" => Ok(HttpMethod::GET),
            "POST" => Ok(HttpMethod::POST),
            "DELETE" => Ok(HttpMethod::DELETE),
            "PATCH" => Ok(HttpMethod::PATCH),
            "PUT" => Ok(HttpMethod::PUT),
            "HEAD" => Ok(HttpMethod::HEAD),
            "CONNECT" => Ok(HttpMethod::CONNECT),
            "OPTIONS" => Ok(HttpMethod::OPTIONS),
            "TRACE" => Ok(HttpMethod::TRACE),
            "QUERY" => Ok(HttpMethod::QUERY),
            _ => Err(Error::InvalidHttpMethod(String::from(s))),
        }
    }
}

#[derive(Debug)]
pub enum Encoding {
    UTF8,
    UTF16,
    UTF32,
    ASCII,
}

impl FromStr for Encoding {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "UTF-8" => Ok(Encoding::UTF8),
            "UTF-16" => Ok(Encoding::UTF16),
            "UTF-32" => Ok(Encoding::UTF32),
            "ASCII" => Ok(Encoding::ASCII),
            _ => Err(Error::InvalidEncoding(String::from(s))),
        }
    }
}

impl Encoding {
    pub fn as_str(&self) -> &'static str {
        match self {
            Encoding::UTF8 => "UTF-8",
            Encoding::UTF16 => "UTF-16",
            Encoding::UTF32 => "UTF-32",
            Encoding::ASCII => "ASCII",
        }
    }
}

impl ToSql for Encoding {
    fn to_sql(&self) -> duckdb::Result<duckdb::types::ToSqlOutput<'_>> {
        Ok(self.as_str().into())
    }
}

#[derive(Debug)]
pub struct AccessLog<'a> {
    pub timestamp: u64,
    pub user: Option<u64>,
    pub span_ms: u64,
    pub method: HttpMethod,
    pub encoding: Encoding,
    pub status_code: u16,
    pub uri: Cow<'a, str>,
    pub client_ip: u32,
    pub server_ip: u32,
    pub sent_bytes: Option<u32>,
    pub query_params: Option<Cow<'a, str>>,
    pub headers: Option<Cow<'a, str>>,
}

#[derive(Debug)]
pub struct AccessLogParser<'a>(&'a str, ParserState, Context);

#[derive(Debug)]
enum ParserState {
    Initial,
    Entry,
}

impl<'a> AccessLogParser<'a> {
    pub fn new(data: &'a str) -> Self {
        Self(data, ParserState::Initial, Context::EMPTY)
    }

    pub fn with_context(data: &'a str, ctx: Context) -> Self {
        Self(data, ParserState::Initial, ctx)
    }

    pub fn from_bytes(data: &'a [u8]) -> Result<Self, Utf8Error> {
        let data = tokenizer::from_utf8(data)?;
        Ok(Self::with_context(data, Context::EMPTY))
    }

    pub fn from_bytes_with_context(data: &'a [u8], ctx: Context) -> Result<Self, Utf8Error> {
        let data = tokenizer::from_utf8(data)?;
        Ok(Self::with_context(data, ctx))
    }
}

impl<'a> Iterator for AccessLogParser<'a> {
    type Item = Result<AccessLog<'a>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let mut tok = Tokenizer::new(self.0);
        tok.skip_whitespace();
        if tok.is_empty() {
            return None;
        }

        self.1 = ParserState::Initial;

        while let Some(line) = tok.peek_line() {
            if line.starts_with("#") {
                cold_path();
                let _ = tok.get_line();
                continue;
            }

            self.1 = ParserState::Entry;
            break;
        }

        if let ParserState::Initial = self.1 {
            return None;
        }

        let line = tok.get_line()?;
        self.1 = ParserState::Entry;
        let entry = AccessLog::parse_with(line, &self.2);
        self.0 = tok.remaining();
        Some(entry)
    }
}

impl<'a> Parser<'a> for AccessLog<'a> {
    type Context = Context;
    type Error = Error;

    fn parse_with(data: &'a str, ctx: &Self::Context) -> Result<Self, Self::Error>
    where
        Self::Context: Clone,
    {
        let mut tok = Tokenizer::new(data);
        let date = tok.take_until_space()?;
        let time = tok.take_until_space()?;
        let timestamp = util::unix_timestamp_millis(
            time,
            date,
            ACCESS_LOG_TIME_FORMAT,
            ACCESS_LOG_DATE_FORMAT,
            ctx.zone,
        )?;
        let user = tok.take_until_space()?;
        let user = if user == "null" || user.is_empty() {
            None
        } else {
            Some(user.parse::<u64>()?)
        };
        let span_ms = parse_seconds_as_millis(tok.take_until_space()?)?;
        let method = tok.take_until_space()?.parse::<HttpMethod>()?;
        let encoding = tok.take_within("\"", "\"")?.parse::<Encoding>()?;
        tok.skip_whitespace();
        let status_code = tok.take_until_space()?.parse::<u16>()?;
        let uri = tok.take_until_space()?.into();

        let client_ip = parse_ipv4(tok.take_until_space()?)?;
        let server_ip = parse_ipv4(tok.take_until_space()?)?;
        tok.skip_whitespace();
        let sent_bytes = tok.take_until_space()?.trim();
        let sent_bytes = if sent_bytes == "-" {
            cold_path();
            None
        } else {
            Some(sent_bytes.parse::<u32>()?)
        };
        tok.skip_whitespace();
        let query_params = if tok.peek("-") {
            None
        } else {
            Some(tok.take_within("{", "}")?.into())
        };
        tok.skip_whitespace();
        let headers = if tok.peek("-") {
            None
        } else {
            Some(tok.take_within("{", "}")?.into())
        };

        Ok(AccessLog {
            timestamp,
            user,
            span_ms,
            method,
            encoding,
            status_code,
            uri,
            client_ip,
            server_ip,
            sent_bytes,
            query_params,
            headers,
        })
    }
}

/// Logged seconds, such as `12.8900`, to whole milliseconds (`12890`).
/// Digits past the third decimal are truncated. Integer arithmetic only, so
/// it is exact where the old `f32` path was not (`0.29` gave 289).
///
/// No branch depends on a digit: every byte is folded in and a bad byte only
/// sets a flag, checked once at the end. The loops still branch on length.
fn parse_seconds_as_millis(text: &str) -> Result<u64, Error> {
    let bytes = text.as_bytes();
    let (whole, fraction) = match memchr::memchr(b'.', bytes) {
        Some(dot) => (&bytes[..dot], &bytes[dot + 1..]),
        None => (bytes, &[][..]),
    };

    // More than 15 digits of seconds would overflow once multiplied by 1000.
    let mut bad = whole.is_empty() | (whole.len() > 15);
    let mut seconds: u64 = 0;
    for &b in whole {
        let digit = b.wrapping_sub(b'0');
        bad |= digit > 9;
        seconds = seconds.wrapping_mul(10).wrapping_add(u64::from(digit));
    }

    for &b in fraction {
        bad |= b.wrapping_sub(b'0') > 9;
    }
    // The first three decimals, padded with '0' when there are fewer.
    let mut millis = [b'0'; 3];
    let kept = fraction.len().min(3);
    millis[..kept].copy_from_slice(&fraction[..kept]);
    let millis = u64::from(millis[0].wrapping_sub(b'0')) * 100
        + u64::from(millis[1].wrapping_sub(b'0')) * 10
        + u64::from(millis[2].wrapping_sub(b'0'));

    if bad {
        cold_path();
        return Err(Error::InvalidTimeElapsed(text.to_owned()));
    }
    Ok(seconds * 1000 + millis)
}

/// A dotted IPv4 address to the same u32 as `Ipv4Addr::to_bits` (first
/// octet in the high byte). Like `parse_seconds_as_millis`, no branch depends
/// on a digit; a bad byte, an empty or over-long octet, an octet above 255 or
/// a count other than four only sets a flag.
fn parse_ipv4(text: &str) -> Result<u32, Error> {
    let mut ip: u32 = 0;
    let mut octets = 0u32;
    let mut bad = false;
    for octet in text.as_bytes().split(|&b| b == b'.') {
        let mut value: u32 = 0;
        for &b in octet {
            let digit = b.wrapping_sub(b'0');
            bad |= digit > 9;
            value = value.wrapping_mul(10).wrapping_add(u32::from(digit));
        }
        bad |= octet.is_empty() | (octet.len() > 3) | (value > 255);
        ip = (ip << 8) | (value & 0xff);
        octets += 1;
    }
    bad |= octets != 4;

    if bad {
        cold_path();
        return Err(Error::InvalidIPAddr(text.to_owned()));
    }
    Ok(ip)
}

pub mod error {
    use std::num::ParseIntError;

    use crate::{parser::tokenizer, types};

    #[derive(Debug, thiserror::Error)]
    pub enum Error {
        #[error("Invalid Format in Log File: {0}")]
        InvalidFormat(#[from] tokenizer::error::Error),

        #[error("Invalid Timestamp: {0}")]
        InvalidTimestamp(#[from] types::TimestampError),

        #[error("Invalid UserID/Integer: {0}")]
        InvalidID(#[from] ParseIntError),

        #[error("Invalid TimeElapsed (seconds): {0}")]
        InvalidTimeElapsed(String),

        #[error("Invalid HTTP Method: {0}")]
        InvalidHttpMethod(String),

        #[error("Invalid Encoding: {0}")]
        InvalidEncoding(String),

        #[error("Invalid IP address: {0}")]
        InvalidIPAddr(String),
    }
}

#[cfg(test)]
mod test {
    use crate::parser::access::{AccessLogParser, parse_ipv4, parse_seconds_as_millis};
    use crate::util;
    use std::assert_matches;
    use std::net::Ipv4Addr;
    use std::ops::Deref;

    #[test]
    fn seconds_as_millis() {
        assert_eq!(parse_seconds_as_millis("12.8900").unwrap(), 12890);
        // 0.29 * 1000 in f32 truncated to 289
        assert_eq!(parse_seconds_as_millis("0.29").unwrap(), 290);
        assert_eq!(parse_seconds_as_millis("0.0010").unwrap(), 1);
        assert_eq!(parse_seconds_as_millis("0.0009").unwrap(), 0);
        assert_eq!(parse_seconds_as_millis("1.2").unwrap(), 1200);
        assert_eq!(parse_seconds_as_millis("5").unwrap(), 5000);
        assert_eq!(parse_seconds_as_millis("5.").unwrap(), 5000);
        assert_eq!(parse_seconds_as_millis("3.14159").unwrap(), 3141);
        assert_eq!(
            parse_seconds_as_millis("999999999999999.999").unwrap(),
            999_999_999_999_999_999
        );
    }

    #[test]
    fn seconds_as_millis_rejects() {
        for bad in [
            "",
            ".5",
            "-1.0",
            "1.2.3",
            "1,5",
            "12.89a0",
            " 1.0",
            "1e3",
            "1000000000000000.0",
        ] {
            assert!(parse_seconds_as_millis(bad).is_err(), "accepted {bad:?}");
        }
    }

    #[test]
    fn ipv4_matches_std() {
        for ip in [
            "0.0.0.0",
            "127.0.0.1",
            "10.20.30.40",
            "192.168.1.255",
            "255.255.255.255",
        ] {
            let expected = ip.parse::<Ipv4Addr>().unwrap().to_bits();
            assert_eq!(parse_ipv4(ip).unwrap(), expected, "{ip}");
        }
    }

    #[test]
    fn ipv4_rejects() {
        for bad in [
            "",
            "1.2.3",
            "1.2.3.4.5",
            "256.0.0.1",
            "1.2.3.999",
            "1..3.4",
            ".1.2.3",
            "1.2.3.",
            "1.2.3.4 ",
            "a.b.c.d",
            "1.2.3.-4",
            "1000.2.3.4",
        ] {
            assert!(parse_ipv4(bad).is_err(), "accepted {bad:?}");
        }
    }

    #[test]
    fn access_log_file_single() {
        let path = "test/access/access/access_log_2026-11-14-13.txt";
        let mmap = util::map_file(path).unwrap();
        let body = std::str::from_utf8(mmap.deref()).unwrap();
        let parser = AccessLogParser::new(body);
        let mut count = 0;
        for entry in parser {
            assert_matches!(entry, Ok(_), "{count}");
            count += 1;
        }
        assert_eq!(count, 64371);
    }
}
