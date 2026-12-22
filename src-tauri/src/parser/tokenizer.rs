use crate::parser::tokenizer::error::Error;
use std::hint::cold_path;
use std::str::Utf8Error;

/// UTF-8 validation with simdutf8's SIMD validator. On invalid input it
/// validates again with std, only to return std's `Utf8Error` (with its
/// position), so callers keep the std error type.
pub fn from_utf8(data: &[u8]) -> Result<&str, Utf8Error> {
    match simdutf8::basic::from_utf8(data) {
        Ok(text) => Ok(text),
        Err(_) => {
            cold_path();
            std::str::from_utf8(data)
        }
    }
}

pub trait Parser<'a>: Sized {
    type Context;
    type Error;

    fn parse_with(data: &'a str, ctx: &Self::Context) -> Result<Self, Self::Error>
    where
        Self::Context: Clone;

    fn parse(data: &'a str) -> Result<Self, Self::Error>
    where
        Self: Parser<'a, Context = ()>,
    {
        Self::parse_with(data, &())
    }
}

pub struct Tokenizer<'a>(&'a str);

impl<'a> Tokenizer<'a> {
    pub fn new(data: &'a str) -> Self {
        Self(data)
    }

    pub fn from_bytes(data: &'a [u8]) -> Result<Self, Utf8Error> {
        let parsed = from_utf8(data)?;
        Ok(Self(parsed))
    }

    pub fn skip_whitespace(&mut self) {
        self.0 = self.0.trim_start();
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn expect(&mut self, expect: &str) -> Result<(), Error> {
        if self.0.len() < expect.len() {
            return Err(Error::NotEnoughData);
        }
        self.0 = self.0.strip_prefix(expect).ok_or_else(|| Error::Expected {
            got: String::from(&self.0[..expect.len()]),
            expected: String::from(expect),
        })?;
        Ok(())
    }

    pub fn take_until_exclusive(&mut self, needle: &str) -> Result<&'a str, Error> {
        let idx = self
            .0
            .find(needle)
            .ok_or_else(|| Error::DelimiterNotFound(String::from(needle)))?;
        let (data, rest) = self.0.split_at(idx);
        self.0 = rest;
        Ok(data)
    }

    pub fn take_until(&mut self, needle: &str) -> Option<&'a str> {
        self.take_until_fallible(needle).ok()
    }

    pub fn take_until_fallible(&mut self, needle: &str) -> Result<&'a str, Error> {
        let Some((data, rest)) = self.0.split_once(needle) else {
            return Err(Error::DelimiterNotFound(needle.to_owned()));
        };

        self.0 = rest;
        Ok(data)
    }

    /// `take_until_fallible(" ")`, searching for the byte with memchr.
    pub fn take_until_space(&mut self) -> Result<&'a str, Error> {
        let Some(idx) = memchr::memchr(b' ', self.0.as_bytes()) else {
            return Err(Error::DelimiterNotFound(" ".to_owned()));
        };
        // NOTE: ' ' is ASCII, so idx and idx + 1 are char boundaries.
        let data = &self.0[..idx];
        self.0 = &self.0[idx + 1..];
        Ok(data)
    }

    pub fn get_line(&mut self) -> Option<&'a str> {
        self.take_until("\n")
    }

    pub fn peek(&mut self, needle: &str) -> bool {
        self.0.starts_with(needle)
    }

    pub fn peek_until(&mut self, needle: &str) -> Option<&'a str> {
        let (data, _) = self.0.split_once(needle)?;
        Some(data)
    }

    pub fn peek_line(&mut self) -> Option<&'a str> {
        self.peek_until("\n")
    }

    pub fn take_within(&mut self, open: &str, close: &str) -> Result<&'a str, Error> {
        let (_, rest) = self
            .0
            .split_once(open)
            .ok_or_else(|| Error::DelimiterNotFound(String::from(open)))?;
        let (data, rest) = rest
            .split_once(close)
            .ok_or_else(|| Error::DelimiterNotFound(String::from(close)))?;
        self.0 = rest;
        Ok(data)
    }

    pub fn take_within_exclusive(&mut self, open: &str, close: &str) -> Result<&'a str, Error> {
        let (_, rest) = self
            .0
            .split_once(open)
            .ok_or_else(|| Error::DelimiterNotFound(String::from(open)))?;

        let idx = rest
            .find(close)
            .ok_or_else(|| Error::DelimiterNotFound(String::from(close)))?;

        let within = &rest[..idx];
        self.0 = &rest[idx..];

        Ok(within)
    }

    pub fn remaining(self) -> &'a str {
        self.0
    }
}

#[cfg(test)]
mod test {
    use crate::parser::tokenizer::{Tokenizer, from_utf8};

    #[test]
    fn take_until_space_matches_take_until_fallible() {
        let line = "2026-11-14 13:00:01 null 12.8900 GET";
        let mut fast = Tokenizer::new(line);
        let mut slow = Tokenizer::new(line);
        for _ in 0..4 {
            assert_eq!(
                fast.take_until_space().unwrap(),
                slow.take_until_fallible(" ").unwrap()
            );
        }
        assert!(fast.take_until_space().is_err());
        assert_eq!(fast.remaining(), "GET");
    }

    #[test]
    fn take_until_space_multibyte() {
        let mut tok = Tokenizer::new("héllo wörld x");
        assert_eq!(tok.take_until_space().unwrap(), "héllo");
        assert_eq!(tok.take_until_space().unwrap(), "wörld");
        assert_eq!(tok.remaining(), "x");
    }

    #[test]
    fn from_utf8_matches_std() {
        let valid = "plain ascii, ünïcödé, 日本語".as_bytes();
        assert_eq!(
            from_utf8(valid).unwrap(),
            std::str::from_utf8(valid).unwrap()
        );

        let invalid = b"abc\xffdef";
        let ours = from_utf8(invalid).unwrap_err();
        let theirs = std::str::from_utf8(invalid).unwrap_err();
        assert_eq!(ours.valid_up_to(), theirs.valid_up_to());
        assert_eq!(ours.valid_up_to(), 3);
    }
}

pub mod error {
    #[non_exhaustive]
    #[derive(Debug, thiserror::Error)]
    pub enum Error {
        #[error("Not Enough Data in the Tokenizer")]
        NotEnoughData,
        #[error("Tokenizer expected: {expected}, got: {got}")]
        Expected { expected: String, got: String },
        #[error("Delimiter not found: {0}")]
        DelimiterNotFound(String),
    }
}
