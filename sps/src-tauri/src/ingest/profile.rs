//! Flattens a stored thread profile into rows for the trace view.
//!
//! A profile is the JSON text Glowroot's `MutableProfile.toJson()` wrote:
//! `{"unfilteredSampleCount": n, "rootNodes": [node, …]}`, every node
//! `{"stackTraceElement", "sampleCount", "leafThreadState"?,
//! "ellipsedSampleCount"?, "childNodes"?: [node, …]}`. A tree is as deep as the
//! deepest sampled stack, well past serde_json's recursion limit, so this reads
//! the text with its own small tokenizer and an explicit stack instead of
//! building a `Value`.

use serde::Serialize;

/// One node, in pre-order: a node's children follow it, one level deeper.
#[derive(Serialize, Debug, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ProfileRow {
    pub depth: u32,
    pub frame: String,
    pub samples: u64,
    pub leaf_state: Option<String>,
    pub ellipsed: Option<u64>,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProfileTree {
    /// Samples in the whole tree: the root nodes' counts added up.
    pub sample_count: u64,
    pub rows: Vec<ProfileRow>,
}

#[derive(Debug, PartialEq)]
enum Token {
    BeginObject,
    EndObject,
    BeginArray,
    EndArray,
    Str(String),
    Num(f64),
    /// true, false or null: never needed by the walk
    Literal,
}

struct Lexer<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Lexer<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            bytes: text.as_bytes(),
            pos: 0,
        }
    }

    /// The next token, skipping whitespace, commas and colons: the walk keeps
    /// track of keys and values itself.
    fn next(&mut self) -> Result<Option<Token>, String> {
        while let Some(&b) = self.bytes.get(self.pos) {
            match b {
                b' ' | b'\n' | b'\r' | b'\t' | b',' | b':' => self.pos += 1,
                _ => break,
            }
        }
        let Some(&b) = self.bytes.get(self.pos) else {
            return Ok(None);
        };
        let token = match b {
            b'{' => {
                self.pos += 1;
                Token::BeginObject
            }
            b'}' => {
                self.pos += 1;
                Token::EndObject
            }
            b'[' => {
                self.pos += 1;
                Token::BeginArray
            }
            b']' => {
                self.pos += 1;
                Token::EndArray
            }
            b'"' => Token::Str(self.string()?),
            b'-' | b'0'..=b'9' => Token::Num(self.number()?),
            b't' | b'f' | b'n' => {
                let word = self.bytes[self.pos..]
                    .iter()
                    .take_while(|c| c.is_ascii_alphabetic())
                    .count();
                match &self.bytes[self.pos..self.pos + word] {
                    b"true" | b"false" | b"null" => {}
                    _ => return Err(format!("unexpected word at byte {}", self.pos)),
                }
                self.pos += word;
                Token::Literal
            }
            _ => return Err(format!("unexpected byte {b:#04x} at {}", self.pos)),
        };
        Ok(Some(token))
    }

    fn number(&mut self) -> Result<f64, String> {
        let start = self.pos;
        while let Some(&b) = self.bytes.get(self.pos) {
            match b {
                b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9' => self.pos += 1,
                _ => break,
            }
        }
        // the slice is ASCII digits and signs, so always valid UTF-8
        let text = std::str::from_utf8(&self.bytes[start..self.pos]).unwrap_or_default();
        text.parse()
            .map_err(|_| format!("bad number {text:?} at byte {start}"))
    }

    fn string(&mut self) -> Result<String, String> {
        let start = self.pos;
        self.pos += 1; // opening quote
        let mut out = Vec::new();
        loop {
            let Some(&b) = self.bytes.get(self.pos) else {
                return Err(format!("unterminated string from byte {start}"));
            };
            self.pos += 1;
            match b {
                b'"' => break,
                b'\\' => {
                    let Some(&escape) = self.bytes.get(self.pos) else {
                        return Err(format!("unterminated string from byte {start}"));
                    };
                    self.pos += 1;
                    match escape {
                        b'"' | b'\\' | b'/' => out.push(escape),
                        b'b' => out.push(0x08),
                        b'f' => out.push(0x0c),
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'u' => {
                            let c = self.unicode_escape()?;
                            let mut buf = [0; 4];
                            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                        }
                        _ => return Err(format!("bad escape at byte {}", self.pos - 1)),
                    }
                }
                _ => out.push(b),
            }
        }
        String::from_utf8(out).map_err(|_| format!("string from byte {start} is not UTF-8"))
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let digits = self
            .bytes
            .get(self.pos..self.pos + 4)
            .and_then(|d| std::str::from_utf8(d).ok())
            .and_then(|d| u32::from_str_radix(d, 16).ok())
            .ok_or_else(|| format!("bad \\u escape at byte {}", self.pos))?;
        self.pos += 4;
        Ok(digits)
    }

    /// The character after `\u`, joining a surrogate pair. A lone surrogate
    /// becomes U+FFFD rather than failing the whole profile.
    fn unicode_escape(&mut self) -> Result<char, String> {
        let first = self.hex4()?;
        if (0xD800..0xDC00).contains(&first)
            && self.bytes.get(self.pos..self.pos + 2) == Some(b"\\u")
        {
            let save = self.pos;
            self.pos += 2;
            let second = self.hex4()?;
            if (0xDC00..0xE000).contains(&second) {
                let c = 0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00);
                return Ok(char::from_u32(c).unwrap_or('\u{FFFD}'));
            }
            self.pos = save;
        }
        Ok(char::from_u32(first).unwrap_or('\u{FFFD}'))
    }
}

/// What an open object or array is, for the walk.
enum Role {
    /// the top-level object
    Top,
    /// an array of nodes whose members sit at this depth
    Nodes(u32),
    /// a node: its row and depth
    Node(usize, u32),
    /// anything else, skipped
    Other,
}

struct Open {
    role: Role,
    is_object: bool,
    /// in an object: the key whose value comes next
    key: Option<String>,
}

pub fn flatten_profile(text: &str) -> Result<ProfileTree, String> {
    let mut lexer = Lexer::new(text);
    let mut rows: Vec<ProfileRow> = Vec::new();
    let mut stack: Vec<Open> = Vec::new();

    while let Some(token) = lexer.next()? {
        // An object's string is its next key unless a key is waiting for its value.
        if let (Token::Str(s), Some(open)) = (&token, stack.last_mut())
            && open.is_object
            && open.key.is_none()
        {
            open.key = Some(s.clone());
            continue;
        }
        let key = stack.last_mut().and_then(|open| open.key.take());
        let parent = stack.last().map(|open| &open.role);

        match token {
            Token::BeginObject | Token::BeginArray => {
                let is_object = token == Token::BeginObject;
                let role = match (parent, key.as_deref(), is_object) {
                    (None, _, true) => Role::Top,
                    (Some(Role::Top), Some("rootNodes"), false) => Role::Nodes(0),
                    (Some(Role::Node(_, depth)), Some("childNodes"), false) => {
                        Role::Nodes(depth + 1)
                    }
                    (Some(&Role::Nodes(depth)), None, true) => {
                        rows.push(ProfileRow {
                            depth,
                            ..ProfileRow::default()
                        });
                        Role::Node(rows.len() - 1, depth)
                    }
                    _ => Role::Other,
                };
                stack.push(Open {
                    role,
                    is_object,
                    key: None,
                });
            }
            Token::EndObject | Token::EndArray => {
                let closes_object = token == Token::EndObject;
                if stack
                    .pop()
                    .is_none_or(|open| open.is_object != closes_object)
                {
                    return Err(format!("unbalanced brackets before byte {}", lexer.pos));
                }
            }
            Token::Str(s) => {
                if let (Some(&Role::Node(row, _)), Some(key)) = (parent, key.as_deref()) {
                    match key {
                        "stackTraceElement" => rows[row].frame = s,
                        "leafThreadState" => rows[row].leaf_state = Some(s),
                        _ => {}
                    }
                }
            }
            Token::Num(n) => {
                if let (Some(&Role::Node(row, _)), Some(key)) = (parent, key.as_deref()) {
                    match key {
                        "sampleCount" => rows[row].samples = n as u64,
                        "ellipsedSampleCount" => rows[row].ellipsed = Some(n as u64),
                        _ => {}
                    }
                }
            }
            Token::Literal => {}
        }
    }
    if !stack.is_empty() {
        return Err("the profile text ends early".to_owned());
    }
    let sample_count = rows
        .iter()
        .filter(|r| r.depth == 0)
        .map(|r| r.samples)
        .sum();
    Ok(ProfileTree { sample_count, rows })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(depth: u32, frame: &str, samples: u64) -> ProfileRow {
        ProfileRow {
            depth,
            frame: frame.to_owned(),
            samples,
            ..ProfileRow::default()
        }
    }

    #[test]
    fn nodes_come_out_in_pre_order_with_their_depth() {
        let text = r#"{"unfilteredSampleCount":5,"rootNodes":[
            {"stackTraceElement":"a.run","sampleCount":5,"childNodes":[
                {"stackTraceElement":"b.call","sampleCount":3,"leafThreadState":"RUNNABLE"},
                {"sampleCount":2,"stackTraceElement":"c.wait","childNodes":[
                    {"stackTraceElement":"d.park","sampleCount":2,"ellipsedSampleCount":1}]}]}]}"#;
        let tree = flatten_profile(text).unwrap();
        assert_eq!(tree.sample_count, 5);
        let mut b = row(1, "b.call", 3);
        b.leaf_state = Some("RUNNABLE".to_owned());
        let mut d = row(2, "d.park", 2);
        d.ellipsed = Some(1);
        assert_eq!(
            tree.rows,
            vec![row(0, "a.run", 5), b, row(1, "c.wait", 2), d]
        );
    }

    #[test]
    fn unknown_keys_and_nested_values_are_skipped() {
        let text = r#"{"x":{"rootNodes":[{"stackTraceElement":"no"}]},"rootNodes":[
            {"stackTraceElement":"a","extra":[1,{"childNodes":[{"stackTraceElement":"no"}]}],
             "flag":true,"none":null,"sampleCount":1e0}]}"#;
        let tree = flatten_profile(text).unwrap();
        assert_eq!(tree.rows, vec![row(0, "a", 1)]);
    }

    #[test]
    fn escapes_are_decoded() {
        let text = r#"{"rootNodes":[{"stackTraceElement":"a\"b\\cé😀\n","sampleCount":1}]}"#;
        let tree = flatten_profile(text).unwrap();
        assert_eq!(tree.rows[0].frame, "a\"b\\c\u{e9}\u{1F600}\n");
    }

    #[test]
    fn a_tree_far_deeper_than_serde_allows_is_read() {
        let depth = 50_000;
        let mut text = String::from(r#"{"rootNodes":["#);
        for i in 0..depth {
            text.push_str(&format!(
                r#"{{"stackTraceElement":"f{i}","sampleCount":1,"childNodes":["#
            ));
        }
        text.push_str(&"]}".repeat(depth));
        text.push_str("]}");
        let tree = flatten_profile(&text).unwrap();
        assert_eq!(tree.rows.len(), depth);
        assert_eq!(tree.rows[depth - 1].depth, depth as u32 - 1);
        assert_eq!(tree.sample_count, 1);
    }

    #[test]
    fn broken_text_is_an_error() {
        assert!(flatten_profile(r#"{"rootNodes":[{"stackTraceElement":"a""#).is_err());
        assert!(flatten_profile("{]]").is_err());
        assert!(flatten_profile(r#"{"rootNodes":[}"#).is_err());
        assert!(flatten_profile(r#"{"a":tru}"#).is_err());
    }
}
