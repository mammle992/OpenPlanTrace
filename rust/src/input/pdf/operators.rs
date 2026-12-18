//! Fast, bounded decoding of the whitespace-separated numeric operations
//! emitted in long runs by CAD exporters. Anything outside this narrow
//! grammar stays with lopdf, including all string and image interpretation.
use lopdf::{
    Object,
    content::{Content, ContentOperations, Operation},
};

pub(super) struct Decoder<'a> {
    rest: &'a [u8],
    operands: Vec<Object>,
    pending: std::vec::IntoIter<Operation>,
    tail: Option<ContentOperations<'a>>,
    current: Option<Operation>,
}

fn whitespace(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\r' | b'\n' | 0 | 12)
}

fn trim(mut data: &[u8]) -> &[u8] {
    while data.first().is_some_and(|&c| whitespace(c)) {
        data = &data[1..];
    }
    data
}

// Only accept a complete operation, delimited at both ends. Parse reals
// at the same f32 precision as lopdf before the drawing transform.
fn numeric<'a>(mut data: &'a [u8], args: &mut Vec<Object>) -> Option<(&'a str, &'a [u8])> {
    args.clear();
    loop {
        let first = *data.first()?;
        let n = data[..data.len().min(33)]
            .iter()
            .position(|&c| whitespace(c))
            .unwrap_or(data.len());
        if n == 0 || n > 32 {
            return None;
        }
        let token = &data[..n];
        data = trim(&data[n..]);
        if first.is_ascii_alphabetic() {
            // Exclude BI and all keyword operands. A short explicit list
            // keeps extensions and malformed tokens on the reference path.
            return match token {
                b"q" | b"Q" | b"cm" | b"m" | b"l" | b"c" | b"v" | b"y" | b"re" | b"h" | b"S"
                | b"s" | b"B" | b"B*" | b"b" | b"b*" | b"f" | b"f*" | b"n" | b"W" | b"W*"
                | b"w" | b"J" | b"j" | b"M" | b"i" | b"g" | b"G" | b"rg" | b"RG" | b"k" | b"K"
                | b"gs" | b"BT" | b"ET" | b"Tc" | b"Tw" | b"Tm" | b"Td" | b"TD" | b"Tr" | b"T*"
                | b"Tz" | b"EMC" => Some((std::str::from_utf8(token).ok()?, data)),
                _ => None,
            };
        }
        if args.len() == 6 {
            return None;
        }
        if first == b'/' && n > 1 && token[1..].iter().all(u8::is_ascii_alphanumeric) {
            args.push(Object::Name(token[1..].to_vec()));
            continue;
        }
        let digits = &token[usize::from(matches!(first, b'+' | b'-'))..];
        if !digits.iter().all(|c| c.is_ascii_digit() || *c == b'.') {
            return None;
        }
        let text = std::str::from_utf8(token).ok()?;
        args.push(if digits.contains(&b'.') {
            Object::Real(text.parse().ok()?)
        } else {
            Object::Integer(text.parse().ok()?)
        });
    }
}

impl<'a> Decoder<'a> {
    pub(super) fn new(data: &'a [u8]) -> Self {
        Self {
            rest: trim(data),
            operands: Vec::with_capacity(6),
            pending: Vec::new().into_iter(),
            tail: None,
            current: None,
        }
    }

    pub(super) fn next(&mut self) -> lopdf::Result<Option<(&str, &[Object])>> {
        // The previous borrow ended before this call. Release a large string
        // or inline image before asking lopdf to allocate the next one.
        self.current = None;
        loop {
            let operation = if let Some(op) = self.pending.next() {
                op
            } else if let Some(tail) = &mut self.tail {
                let Some(op) = tail.next() else {
                    return Ok(None);
                };
                op?
            } else if self.rest.is_empty() {
                return Ok(None);
            } else if let Some((code, rest)) = numeric(self.rest, &mut self.operands) {
                self.rest = rest;
                return Ok(Some((code, &self.operands)));
            } else {
                // Resume after a short line only if lopdf verifies that it
                // contains complete operations. An ambiguous suffix, inline
                // image or multi-line object delegates the entire remainder.
                let prefix = &self.rest[..self.rest.len().min(1024)];
                if let Some(end) = prefix.iter().position(|&c| matches!(c, b'\r' | b'\n'))
                    && !prefix[..end].windows(2).any(|p| p == b"BI")
                    && let Ok(line) = Content::decode_strict(&prefix[..end])
                    && !line.operations.is_empty()
                {
                    self.pending = line.operations.into_iter();
                    self.rest = trim(&self.rest[end..]);
                } else {
                    self.tail = Some(Content::decode_iter(self.rest));
                }
                continue;
            };
            let op = self.current.insert(operation);
            return Ok(Some((&op.operator, &op.operands)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn releases_lopdf_operands_when_numeric_operations_resume_or_input_ends() {
        let mut decoder = Decoder::new(b"(a) Tj\n1 2 m\n(b) Tj");
        assert_eq!(decoder.next().unwrap().unwrap().0, "Tj");
        assert_eq!(decoder.next().unwrap().unwrap().0, "m");
        assert!(decoder.current.is_none());
        assert_eq!(decoder.next().unwrap().unwrap().0, "Tj");
        assert!(decoder.next().unwrap().is_none());
        assert!(decoder.current.is_none());
    }

    #[test]
    fn mixed_streams_match_reference_operation_types_values_and_errors() {
        for data in [
            &b"q 1 0 0 -1 0 812.25 cm\r+0 -2 m 42. 1.00000002 l S Q\n"[..],
            b"/G15 gs\r0.8 0.7 0.6 RG\r/OC /Layer BDC\r0 2 m 4 5 l S EMC",
            b"[(A\\)B) -10 <4a>]TJ\n1.0001 -0.00045 m\n3 4 l S\n",
            b"BT\n(text\r\ncontinued) Tj\nET\n0 0 m 2 2 l S",
            b"0 0 m\n1.00-2 .5 l S\n%comment\n10 20 m 1 2 l S",
            b"q 1 0 0 1 0 0 cm BI /W 1 /H 1 /BPC 8 /CS /G ID X\nEI\nQ",
            b"q\nBI /W 1 /H 1 /BPC 8 /CS /G ID X\nQ",
            b"q\r12 3 l S\n(nonterminated\n",
            b"1 2 3 4 5 6 7 cm\n/G#31 gs\ntrue false null custom\nq Q",
            b"1 2 m\0-0.0 +.0 l S\x0cQ 3 5",
        ] {
            let mut decoder = Decoder::new(data);
            let mut reference = Content::decode_iter(data);
            loop {
                match (decoder.next(), reference.next()) {
                    (Ok(Some((code, args))), Some(Ok(op))) => {
                        assert_eq!(code, op.operator);
                        assert_eq!(format!("{args:?}"), format!("{:?}", op.operands));
                    }
                    (Ok(None), None) | (Err(_), Some(Err(_))) => break,
                    (fast, slow) => panic!("different operation stream {fast:?} {slow:?}"),
                }
            }
        }
    }
}
