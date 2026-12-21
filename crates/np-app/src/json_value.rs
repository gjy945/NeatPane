//! Port of the legacy `src/json_value.h` parser.
//!
//! A small strict JSON parser used by the layout and settings storage files.
//! Error strings keep the legacy `"<message> at byte <n>"` shape.

use std::collections::HashMap;

/// JSON value kinds.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum JsonType {
    #[default]
    Null,
    Boolean,
    Number,
    String,
    Array,
    Object,
}

/// A parsed JSON value.
#[derive(Clone, Debug, Default)]
pub struct JsonValue {
    pub kind: JsonType,
    pub boolean: bool,
    pub number: f64,
    pub string: String,
    pub array: Vec<JsonValue>,
    pub object: HashMap<String, JsonValue>,
}

impl JsonValue {
    #[must_use]
    pub fn is_null(&self) -> bool {
        self.kind == JsonType::Null
    }

    #[must_use]
    pub fn is_boolean(&self) -> bool {
        self.kind == JsonType::Boolean
    }

    #[must_use]
    pub fn is_number(&self) -> bool {
        self.kind == JsonType::Number
    }

    #[must_use]
    pub fn is_string(&self) -> bool {
        self.kind == JsonType::String
    }

    #[must_use]
    pub fn is_array(&self) -> bool {
        self.kind == JsonType::Array
    }

    #[must_use]
    pub fn is_object(&self) -> bool {
        self.kind == JsonType::Object
    }

    #[must_use]
    pub fn find(&self, key: &str) -> Option<&JsonValue> {
        if !self.is_object() {
            return None;
        }
        self.object.get(key)
    }
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

fn is_digit(byte: u8) -> bool {
    byte.is_ascii_digit()
}

struct Parser<'a> {
    text: &'a [u8],
    position: usize,
}

impl<'a> Parser<'a> {
    fn new(text: &'a [u8]) -> Self {
        let position = if text.len() >= 3 && text[0] == 0xEF && text[1] == 0xBB && text[2] == 0xBF {
            3
        } else {
            0
        };
        Self { text, position }
    }

    fn parse(&mut self) -> Result<JsonValue, String> {
        self.skip_whitespace();
        let value = self.parse_value()?;
        self.skip_whitespace();
        if self.position != self.text.len() {
            return self.fail("unexpected trailing characters");
        }
        Ok(value)
    }

    fn parse_value(&mut self) -> Result<JsonValue, String> {
        self.skip_whitespace();
        let Some(&byte) = self.text.get(self.position) else {
            return self.fail("unexpected end of input");
        };

        match byte {
            b'{' => self.parse_object(),
            b'[' => self.parse_array(),
            b'"' => {
                let string = self.parse_string()?;
                Ok(JsonValue {
                    kind: JsonType::String,
                    string,
                    ..JsonValue::default()
                })
            }
            b't' => self.parse_literal(b"true", JsonType::Boolean, true),
            b'f' => self.parse_literal(b"false", JsonType::Boolean, false),
            b'n' => self.parse_literal(b"null", JsonType::Null, false),
            _ if byte == b'-' || is_digit(byte) => self.parse_number(),
            _ => self.fail("unexpected token"),
        }
    }

    fn parse_object(&mut self) -> Result<JsonValue, String> {
        self.position += 1;
        let mut object = HashMap::new();
        self.skip_whitespace();
        if self.consume(b'}') {
            return Ok(JsonValue {
                kind: JsonType::Object,
                object,
                ..JsonValue::default()
            });
        }

        while self.position < self.text.len() {
            let key = self.parse_string()?;
            self.skip_whitespace();
            if !self.consume(b':') {
                return self.fail("expected ':' after object key");
            }

            let value = self.parse_value()?;
            if object.insert(key, value).is_some() {
                return self.fail("duplicate object key");
            }

            self.skip_whitespace();
            if self.consume(b'}') {
                return Ok(JsonValue {
                    kind: JsonType::Object,
                    object,
                    ..JsonValue::default()
                });
            }
            if !self.consume(b',') {
                return self.fail("expected ',' or '}' in object");
            }
            self.skip_whitespace();
        }
        self.fail("unterminated object")
    }

    fn parse_array(&mut self) -> Result<JsonValue, String> {
        self.position += 1;
        let mut array = Vec::new();
        self.skip_whitespace();
        if self.consume(b']') {
            return Ok(JsonValue {
                kind: JsonType::Array,
                array,
                ..JsonValue::default()
            });
        }

        while self.position < self.text.len() {
            array.push(self.parse_value()?);

            self.skip_whitespace();
            if self.consume(b']') {
                return Ok(JsonValue {
                    kind: JsonType::Array,
                    array,
                    ..JsonValue::default()
                });
            }
            if !self.consume(b',') {
                return self.fail("expected ',' or ']' in array");
            }
            self.skip_whitespace();
        }
        self.fail("unterminated array")
    }

    fn parse_string(&mut self) -> Result<String, String> {
        if !self.consume(b'"') {
            return self.fail("expected string");
        }
        let mut output = String::new();

        while self.position < self.text.len() {
            let byte = self.text[self.position];
            self.position += 1;
            if byte == b'"' {
                return Ok(output);
            }
            if byte < 0x20 {
                return self.fail("control character in string");
            }
            if byte != b'\\' {
                // Rebuild bytes so non-ASCII UTF-8 passes through unchanged.
                let start = self.position - 1;
                let mut end = self.position;
                while end < self.text.len()
                    && self.text[end] != b'"'
                    && self.text[end] != b'\\'
                    && self.text[end] >= 0x20
                {
                    end += 1;
                }
                output.push_str(&String::from_utf8_lossy(&self.text[start..end]));
                self.position = end;
                continue;
            }

            let Some(&escaped) = self.text.get(self.position) else {
                return self.fail("unterminated escape sequence");
            };
            self.position += 1;
            match escaped {
                b'"' => output.push('"'),
                b'\\' => output.push('\\'),
                b'/' => output.push('/'),
                b'b' => output.push('\u{8}'),
                b'f' => output.push('\u{c}'),
                b'n' => output.push('\n'),
                b'r' => output.push('\r'),
                b't' => output.push('\t'),
                b'u' => {
                    let mut code_point = self.parse_hex4()?;
                    if (0xD800..=0xDBFF).contains(&code_point) {
                        if self.position + 2 > self.text.len()
                            || self.text[self.position] != b'\\'
                            || self.text[self.position + 1] != b'u'
                        {
                            return self.fail("missing low surrogate");
                        }
                        self.position += 2;
                        let low = self.parse_hex4()?;
                        if !(0xDC00..=0xDFFF).contains(&low) {
                            return self.fail("invalid low surrogate");
                        }
                        code_point = 0x10000 + ((code_point - 0xD800) << 10) + (low - 0xDC00);
                    } else if (0xDC00..=0xDFFF).contains(&code_point) {
                        return self.fail("unexpected low surrogate");
                    }
                    match char::from_u32(code_point) {
                        Some(ch) => output.push(ch),
                        None => output.push('\u{FFFD}'),
                    }
                }
                _ => return self.fail("invalid escape sequence"),
            }
        }
        self.fail("unterminated string")
    }

    fn parse_hex4(&mut self) -> Result<u32, String> {
        if self.position + 4 > self.text.len() {
            return self.fail("incomplete unicode escape");
        }
        let mut output = 0u32;
        for _ in 0..4 {
            let byte = self.text[self.position];
            self.position += 1;
            output <<= 4;
            match byte {
                b'0'..=b'9' => output |= u32::from(byte - b'0'),
                b'a'..=b'f' => output |= u32::from(byte - b'a' + 10),
                b'A'..=b'F' => output |= u32::from(byte - b'A' + 10),
                _ => return self.fail("invalid unicode escape"),
            }
        }
        Ok(output)
    }

    fn parse_number(&mut self) -> Result<JsonValue, String> {
        let start = self.position;
        if self.text[self.position] == b'-' {
            self.position += 1;
        }
        if self.position >= self.text.len() {
            return self.fail("incomplete number");
        }

        if self.text[self.position] == b'0' {
            self.position += 1;
        } else {
            if !is_digit(self.text[self.position]) {
                return self.fail("invalid number");
            }
            while self.position < self.text.len() && is_digit(self.text[self.position]) {
                self.position += 1;
            }
        }

        if self.position < self.text.len() && self.text[self.position] == b'.' {
            self.position += 1;
            if self.position >= self.text.len() || !is_digit(self.text[self.position]) {
                return self.fail("invalid fractional number");
            }
            while self.position < self.text.len() && is_digit(self.text[self.position]) {
                self.position += 1;
            }
        }

        if self.position < self.text.len()
            && (self.text[self.position] == b'e' || self.text[self.position] == b'E')
        {
            self.position += 1;
            if self.position < self.text.len()
                && (self.text[self.position] == b'+' || self.text[self.position] == b'-')
            {
                self.position += 1;
            }
            if self.position >= self.text.len() || !is_digit(self.text[self.position]) {
                return self.fail("invalid exponent");
            }
            while self.position < self.text.len() && is_digit(self.text[self.position]) {
                self.position += 1;
            }
        }

        let token = std::str::from_utf8(&self.text[start..self.position]).unwrap_or("");
        let Ok(number) = token.parse::<f64>() else {
            return self.fail("number out of range");
        };
        if !number.is_finite() {
            return self.fail("number out of range");
        }
        Ok(JsonValue {
            kind: JsonType::Number,
            number,
            ..JsonValue::default()
        })
    }

    fn parse_literal(
        &mut self,
        literal: &[u8],
        kind: JsonType,
        boolean: bool,
    ) -> Result<JsonValue, String> {
        if self.text.get(self.position..self.position + literal.len()) != Some(literal) {
            return self.fail("invalid literal");
        }
        self.position += literal.len();
        Ok(JsonValue {
            kind,
            boolean,
            ..JsonValue::default()
        })
    }

    fn skip_whitespace(&mut self) {
        while self.position < self.text.len() && is_space(self.text[self.position]) {
            self.position += 1;
        }
    }

    fn consume(&mut self, expected: u8) -> bool {
        if self.position < self.text.len() && self.text[self.position] == expected {
            self.position += 1;
            true
        } else {
            false
        }
    }

    fn fail<T>(&self, message: &str) -> Result<T, String> {
        Err(format!("{message} at byte {}", self.position))
    }
}

/// Parses one complete JSON value.
pub fn parse_json(text: &str) -> Result<JsonValue, String> {
    Parser::new(text.as_bytes()).parse()
}

#[cfg(test)]
mod tests {
    use super::{parse_json, JsonType};

    #[test]
    fn parses_scalars_arrays_and_objects() {
        let root = parse_json(r#"{"a":[true,false,null,-12.5e2,"x"]}"#).unwrap();
        assert_eq!(root.kind, JsonType::Object);
        let array = &root.find("a").unwrap().array;
        assert!(array[0].boolean);
        assert!(!array[1].boolean);
        assert!(array[2].is_null());
        assert_eq!(array[3].number, -1250.0);
        assert_eq!(array[4].string, "x");
    }

    #[test]
    fn decodes_escapes_and_surrogate_pairs() {
        let root = parse_json(r#""中😀\t""#).unwrap();
        assert_eq!(root.string, "中😀\t");
    }

    #[test]
    fn skips_the_utf8_bom() {
        let root = parse_json("\u{feff}42").unwrap();
        assert_eq!(root.number, 42.0);
    }

    #[test]
    fn rejects_duplicate_keys_and_trailing_input() {
        assert_eq!(
            parse_json(r#"{"a":1,"a":2}"#).unwrap_err(),
            "duplicate object key at byte 12"
        );
        assert_eq!(
            parse_json("1 2").unwrap_err(),
            "unexpected trailing characters at byte 2"
        );
    }

    #[test]
    fn reports_number_errors() {
        assert!(parse_json("01")
            .unwrap_err()
            .starts_with("unexpected trailing characters"));
        assert!(parse_json("1e999")
            .unwrap_err()
            .starts_with("number out of range"));
        assert!(parse_json("-")
            .unwrap_err()
            .starts_with("incomplete number"));
    }
}
