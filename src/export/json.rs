use std::fmt;
use std::io::{self, Read};

/// Minimal pull parser. Unlike common JSON crates it accepts strings that are not
/// valid UTF-8 and never recurses, whatever the nesting depth.
pub struct Json<R> {
    input: R,
    buf: Vec<u8>,
    pos: usize,
    len: usize,
    /// Bytes consumed before the current buffer.
    base: u64,
}

#[derive(Debug)]
pub enum JsonError {
    Io(io::Error),
    Syntax { offset: u64, message: &'static str },
}

impl fmt::Display for JsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            JsonError::Io(err) => err.fmt(f),
            JsonError::Syntax { offset, message } => write!(f, "{message} at byte {offset}"),
        }
    }
}

impl std::error::Error for JsonError {}

type Result<T> = std::result::Result<T, JsonError>;

impl<R: Read> Json<R> {
    pub fn new(input: R) -> Self {
        Json {
            input,
            buf: vec![0; 64 * 1024],
            pos: 0,
            len: 0,
            base: 0,
        }
    }

    pub fn error<T>(&self, message: &'static str) -> Result<T> {
        Err(JsonError::Syntax {
            offset: self.base + self.pos as u64,
            message,
        })
    }

    /// Next significant byte, without consuming it. `None` at the end of the input.
    pub fn peek(&mut self) -> Result<Option<u8>> {
        while let Some(byte) = self.peek_raw()? {
            if !matches!(byte, b' ' | b'\t' | b'\r' | b'\n') {
                return Ok(Some(byte));
            }
            self.pos += 1;
        }
        Ok(None)
    }

    /// Consumes `byte` if it comes next.
    pub fn eat(&mut self, byte: u8) -> Result<bool> {
        let found = self.peek()? == Some(byte);
        if found {
            self.pos += 1;
        }
        Ok(found)
    }

    pub fn expect(&mut self, byte: u8, message: &'static str) -> Result<()> {
        if self.eat(byte)? {
            Ok(())
        } else {
            self.error(message)
        }
    }

    /// Reads a string into `out`, replacing its contents.
    pub fn string(&mut self, out: &mut Vec<u8>) -> Result<()> {
        out.clear();
        self.expect(b'"', "expected a string")?;
        loop {
            match self.next_raw()? {
                b'"' => return Ok(()),
                b'\\' => self.escape(out)?,
                0..0x20 => return self.error("control character in string"),
                byte => out.push(byte),
            }
        }
    }

    /// Reads a number. Fractions are dropped, values out of range are clamped.
    pub fn number(&mut self) -> Result<i128> {
        let negative = self.eat(b'-')?;
        let mut value: i128 = 0;
        let mut digits = 0;
        while let Some(byte @ b'0'..=b'9') = self.peek_raw()? {
            value = value
                .saturating_mul(10)
                .saturating_add(i128::from(byte - b'0'));
            digits += 1;
            self.pos += 1;
        }
        if digits == 0 {
            return self.error("expected a number");
        }
        if self.peek_raw()? == Some(b'.') {
            self.pos += 1;
            while let Some(b'0'..=b'9') = self.peek_raw()? {
                self.pos += 1;
            }
        }
        if let Some(b'e' | b'E') = self.peek_raw()? {
            return self.error("exponents are not supported");
        }
        Ok(if negative { -value } else { value })
    }

    pub fn boolean(&mut self) -> Result<bool> {
        if self.peek()? == Some(b't') {
            self.literal(b"true")?;
            return Ok(true);
        }
        self.literal(b"false")?;
        Ok(false)
    }

    /// Skips one value of any type.
    pub fn skip(&mut self) -> Result<()> {
        let mut depth = 0u64;
        let mut scratch = Vec::new();
        loop {
            match self.peek()? {
                Some(b'"') => self.string(&mut scratch)?,
                Some(b'[' | b'{') => {
                    self.pos += 1;
                    depth += 1;
                }
                Some(b']' | b'}' | b',' | b':') if depth > 0 => {
                    if matches!(self.next_raw()?, b']' | b'}') {
                        depth -= 1;
                    }
                }
                Some(b't' | b'f') => {
                    self.boolean()?;
                }
                Some(b'n') => self.literal(b"null")?,
                Some(_) => {
                    self.number()?;
                }
                None => return self.error("unexpected end of file"),
            }
            if depth == 0 {
                return Ok(());
            }
        }
    }

    fn literal(&mut self, word: &[u8]) -> Result<()> {
        for &byte in word {
            if self.peek_raw()? != Some(byte) {
                return self.error("unexpected value");
            }
            self.pos += 1;
        }
        Ok(())
    }

    fn escape(&mut self, out: &mut Vec<u8>) -> Result<()> {
        let byte = match self.next_raw()? {
            byte @ (b'"' | b'\\' | b'/') => byte,
            b'b' => 0x08,
            b'f' => 0x0c,
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'u' => return self.unicode_escape(out),
            _ => return self.error("invalid escape in string"),
        };
        out.push(byte);
        Ok(())
    }

    fn unicode_escape(&mut self, out: &mut Vec<u8>) -> Result<()> {
        let first = self.hex4()?;
        let code = match first {
            0xd800..0xdc00 => {
                if self.next_raw()? != b'\\' || self.next_raw()? != b'u' {
                    return self.error("unpaired surrogate in string");
                }
                let second = self.hex4()?;
                if !(0xdc00..0xe000).contains(&second) {
                    return self.error("unpaired surrogate in string");
                }
                0x10000 + ((first - 0xd800) << 10) + (second - 0xdc00)
            }
            _ => first,
        };
        match char::from_u32(code) {
            Some(c) => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
            None => return self.error("unpaired surrogate in string"),
        }
        Ok(())
    }

    fn hex4(&mut self) -> Result<u32> {
        let mut code = 0;
        for _ in 0..4 {
            let Some(digit) = char::from(self.next_raw()?).to_digit(16) else {
                return self.error("invalid escape in string");
            };
            code = code * 16 + digit;
        }
        Ok(code)
    }

    fn next_raw(&mut self) -> Result<u8> {
        match self.peek_raw()? {
            Some(byte) => {
                self.pos += 1;
                Ok(byte)
            }
            None => self.error("unexpected end of file"),
        }
    }

    fn peek_raw(&mut self) -> Result<Option<u8>> {
        if self.pos == self.len {
            self.base += self.len as u64;
            self.pos = 0;
            self.len = 0;
            self.len = loop {
                match self.input.read(&mut self.buf) {
                    Ok(len) => break len,
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                    Err(err) => return Err(JsonError::Io(err)),
                }
            };
        }
        Ok((self.pos < self.len).then(|| self.buf[self.pos]))
    }
}
