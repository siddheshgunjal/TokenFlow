//! Minimal, zero-dependency Protocol Buffers wire-format reader.
//!
//! Antigravity stores per-turn usage in `gen_metadata.data` as a serialized
//! protobuf message. This module decodes just enough of the wire format to walk
//! nested messages without pulling in a protobuf runtime. It is deliberately
//! lenient: malformed fields are skipped rather than aborting the whole blob,
//! because we are parsing files owned by another application.
//!
//! Wire types handled:
//! - `0` varint
//! - `1` 64-bit fixed
//! - `2` length-delimited (bytes / string / embedded message)
//! - `5` 32-bit fixed

/// A single decoded protobuf field.
#[derive(Debug, Clone, Copy)]
pub struct ProtoField<'a> {
    pub number: u32,
    pub wire_type: u8,
    /// Payload for wire type 2 (and the raw bytes for any type when useful).
    pub bytes: &'a [u8],
    /// Decoded value for wire type 0.
    pub varint: u64,
}

impl<'a> ProtoField<'a> {
    pub fn is_varint(&self) -> bool {
        self.wire_type == 0
    }
    pub fn is_len(&self) -> bool {
        self.wire_type == 2
    }

    /// Interprets the payload of a length-delimited field as UTF-8.
    pub fn as_str(&self) -> Option<&'a str> {
        if self.is_len() {
            std::str::from_utf8(self.bytes).ok()
        } else {
            None
        }
    }

    /// Returns the payload of a length-delimited field as raw bytes.
    pub fn as_bytes(&self) -> Option<&'a [u8]> {
        if self.is_len() {
            Some(self.bytes)
        } else {
            None
        }
    }
}

/// Iterates over the top-level fields of a protobuf message.
pub struct ProtoIter<'a> {
    buf: &'a [u8],
    pos: usize,
}

/// Iterates over the fields of a protobuf message byte slice. Malformed bytes
/// terminate iteration (the caller simply sees fewer fields) rather than
/// panicking, which keeps untrusted blobs from crashing the parser worker.
pub fn fields(buf: &[u8]) -> ProtoIter<'_> {
    ProtoIter { buf, pos: 0 }
}

impl<'a> Iterator for ProtoIter<'a> {
    type Item = ProtoField<'a>;

    fn next(&mut self) -> Option<ProtoField<'a>> {
        // Tag: field number (varint) << 3 | wire type.
        let (tag, pos) = read_varint(self.buf, self.pos)?;
        let wire_type = (tag & 0x7) as u8;
        let number = (tag >> 3) as u32;
        if number == 0 {
            return None;
        }

        match wire_type {
            0 => {
                let (value, next) = read_varint(self.buf, pos)?;
                self.pos = next;
                Some(ProtoField {
                    number,
                    wire_type,
                    bytes: &[],
                    varint: value,
                })
            }
            1 => {
                // Advance past the fixed64 payload; the value is never read.
                let (_, next) = read_fixed64(self.buf, pos)?;
                self.pos = next;
                Some(ProtoField {
                    number,
                    wire_type,
                    bytes: &[],
                    varint: 0,
                })
            }
            2 => {
                let (len, next) = read_varint(self.buf, pos)?;
                let len = usize::try_from(len).ok()?;
                let end = next.checked_add(len)?;
                if end > self.buf.len() {
                    return None;
                }
                let payload = &self.buf[next..end];
                self.pos = end;
                Some(ProtoField {
                    number,
                    wire_type,
                    bytes: payload,
                    varint: 0,
                })
            }
            5 => {
                // Advance past the fixed32 payload; the value is never read.
                let (_, next) = read_fixed32(self.buf, pos)?;
                self.pos = next;
                Some(ProtoField {
                    number,
                    wire_type,
                    bytes: &[],
                    varint: 0,
                })
            }
            // Wire types 3 and 4 (deprecated groups) and 6-7 are unsupported;
            // stop rather than risk desynchronizing the stream.
            _ => None,
        }
    }
}

fn read_varint(buf: &[u8], mut pos: usize) -> Option<(u64, usize)> {
    let mut result: u64 = 0;
    let mut shift = 0u32;
    loop {
        let byte = *buf.get(pos)?;
        pos += 1;
        result |= ((byte & 0x7f) as u64) << shift;
        if byte & 0x80 == 0 {
            return Some((result, pos));
        }
        shift += 7;
        if shift >= 64 {
            return None;
        }
    }
}

fn read_fixed64(buf: &[u8], pos: usize) -> Option<(u64, usize)> {
    let slice = buf.get(pos..pos + 8)?;
    let value = u64::from_le_bytes(slice.try_into().ok()?);
    Some((value, pos + 8))
}

fn read_fixed32(buf: &[u8], pos: usize) -> Option<(u32, usize)> {
    let slice = buf.get(pos..pos + 4)?;
    let value = u32::from_le_bytes(slice.try_into().ok()?);
    Some((value, pos + 4))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_varint(mut value: u64, out: &mut Vec<u8>) {
        loop {
            let byte = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                out.push(byte);
                break;
            } else {
                out.push(byte | 0x80);
            }
        }
    }

    fn tag(number: u32, wire_type: u8) -> u64 {
        ((number as u64) << 3) | wire_type as u64
    }

    #[test]
    fn decodes_varint_fields() {
        let mut buf = Vec::new();
        encode_varint(tag(1, 0), &mut buf);
        encode_varint(150, &mut buf);
        encode_varint(tag(2, 0), &mut buf);
        encode_varint(2, &mut buf);

        let decoded: Vec<_> = fields(&buf).collect();
        assert_eq!(decoded.len(), 2);
        assert_eq!(decoded[0].number, 1);
        assert_eq!(decoded[0].varint, 150);
        assert_eq!(decoded[1].number, 2);
        assert_eq!(decoded[1].varint, 2);
    }

    #[test]
    fn decodes_length_delimited_and_nested_messages() {
        // inner: field 1 = varint 42
        let mut inner = Vec::new();
        encode_varint(tag(1, 0), &mut inner);
        encode_varint(42, &mut inner);

        // outer: field 5 = string "hi", field 4 = nested message
        let mut outer = Vec::new();
        encode_varint(tag(5, 2), &mut outer);
        encode_varint(2, &mut outer);
        outer.extend_from_slice(b"hi");
        encode_varint(tag(4, 2), &mut outer);
        encode_varint(inner.len() as u64, &mut outer);
        outer.extend_from_slice(&inner);

        let decoded: Vec<_> = fields(&outer).collect();
        assert_eq!(decoded.len(), 2);
        assert_eq!(decoded[0].number, 5);
        assert_eq!(decoded[0].as_str(), Some("hi"));
        assert_eq!(decoded[1].number, 4);
        let nested: Vec<_> = fields(decoded[1].bytes).collect();
        assert_eq!(nested.len(), 1);
        assert_eq!(nested[0].number, 1);
        assert_eq!(nested[0].varint, 42);
    }

    #[test]
    fn truncated_buffer_stops_iteration_without_panicking() {
        let mut buf = Vec::new();
        encode_varint(tag(1, 2), &mut buf);
        encode_varint(100, &mut buf); // claims 100 bytes but provides none
        let decoded: Vec<_> = fields(&buf).collect();
        assert!(decoded.is_empty());
    }
}
