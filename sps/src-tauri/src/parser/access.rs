use self::error::Error;
use crate::parser::tokenizer::Parser;
use crate::parser::{Context, tokenizer::Tokenizer};
use crate::util;
use duckdb::ToSql;
use std::borrow::Cow;
use std::hint::cold_path;
use std::net::Ipv4Addr;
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
    fn as_str(&self) -> &'static str {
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
    fn as_str(&self) -> &'static str {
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

    pub fn from_bytes_with_context(data: &'a [u8], ctx: Context) -> Result<Self, Utf8Error> {
        let data = std::str::from_utf8(data)?;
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

            let _ = tok.get_line();
            self.1 = ParserState::Entry;
            break;
        }

        if let ParserState::Initial = self.1 {
            return None;
        }

        let line = tok.get_line()?;
        self.1 = ParserState::Entry;
        let entry = AccessLog::parse_with(line, &self.2);
        if let Err(_) = entry {
            dbg!(line);
        }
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
        let date = tok.take_until_fallible(" ")?;
        let time = tok.take_until_fallible(" ")?;
        let timestamp = util::unix_timestamp_millis(
            time,
            date,
            ACCESS_LOG_TIME_FORMAT,
            ACCESS_LOG_DATE_FORMAT,
            ctx.zone,
        )?;
        let user = tok.take_until_fallible(" ")?;
        let user = if user == "null" || user.is_empty() {
            None
        } else {
            Some(user.parse::<u64>()?)
        };
        let span_ms = tok.take_until_fallible(" ")?.parse::<f32>()?;
        let span_ms = (span_ms * 1000.0f32).trunc() as u64;
        let method = tok.take_until_fallible(" ")?.parse::<HttpMethod>()?;
        let encoding = tok.take_within("\"", "\"")?.parse::<Encoding>()?;
        tok.skip_whitespace();
        let status_code = tok.take_until_fallible(" ")?.parse::<u16>()?;
        let uri = tok.take_until_fallible(" ")?.into();

        let client_ip = tok.take_until_fallible(" ")?.parse::<Ipv4Addr>()?.to_bits();
        let server_ip = tok.take_until_fallible(" ")?.parse::<Ipv4Addr>()?.to_bits();
        tok.skip_whitespace();
        let sent_bytes = tok.take_until_fallible(" ")?.trim();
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

pub mod error {
    use std::net::AddrParseError;
    use std::num::ParseFloatError;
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

        #[error("Invalid TimeElapsed/Float: {0}")]
        InvalidTimeElapsed(#[from] ParseFloatError),

        #[error("Invalid HTTP Method: {0}")]
        InvalidHttpMethod(String),

        #[error("Invalid Encoding: {0}")]
        InvalidEncoding(String),

        #[error("Invalid IP address: {0}")]
        InvalidIPAddr(#[from] AddrParseError),
    }
}

#[cfg(test)]
mod test {
    use crate::parser::access::AccessLogParser;
    use crate::util;
    use std::ops::Deref;
    use std::assert_matches;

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
        assert_eq!(count, 32185);
    }
}
