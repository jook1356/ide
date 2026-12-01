//! Terminal data stream records. A terminal stream is a byte stream of records
//! `u64 offset (BE) | u8 flags | u32 len (BE) | bytes`; flag bit 0 = reset. Records may be
//! split across `Data` frames arbitrarily; [`ChunkDecoder`] reassembles them.

use bytes::{Buf, BufMut, Bytes, BytesMut};

const HEADER: usize = 13;
const FLAG_RESET: u8 = 1;
/// Largest record body accepted by the decoder (the server sends at most 64 KiB).
pub const MAX_CHUNK: usize = 1 << 20;

/// Start of a size marker: `ESC ] 7795 ; meninx-size ; <cols> ; <rows> BEL`. The server puts one
/// into a terminal's output stream (ring and output log) wherever the PTY size changes, so a
/// client applies each resize at the same stream position as the server-side Term: output made
/// for one size is never read at another (ConPTY draws with absolute rows; read on a smaller
/// grid, a TUI's redraw frames stack up). Terminals ignore this unknown OSC.
pub const SIZE_MARKER_PREFIX: &[u8] = b"\x1b]7795;meninx-size;";
/// Longest size marker (`u16` values).
pub const SIZE_MARKER_MAX: usize = SIZE_MARKER_PREFIX.len() + 5 + 1 + 5 + 1;

/// The size marker for `cols` x `rows` ([`SIZE_MARKER_PREFIX`]).
pub fn size_marker(cols: u16, rows: u16) -> Vec<u8> {
    let mut v = SIZE_MARKER_PREFIX.to_vec();
    v.extend_from_slice(format!("{cols};{rows}\x07").as_bytes());
    v
}

/// What `bytes` holds at its start, if it starts with [`SIZE_MARKER_PREFIX`]'s first byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkerAt {
    /// A whole size marker of this length: (cols, rows, len).
    Size(u16, u16, usize),
    /// The start of one that ends after `bytes` (keep it until more arrives).
    Partial,
    /// Not a size marker.
    No,
}

/// Classify the bytes at the start of `bytes` (see [`MarkerAt`]).
pub fn marker_at(bytes: &[u8]) -> MarkerAt {
    let p = SIZE_MARKER_PREFIX;
    let n = bytes.len().min(p.len());
    if bytes[..n] != p[..n] {
        return MarkerAt::No;
    }
    if bytes.len() < p.len() {
        return MarkerAt::Partial;
    }
    let rest = &bytes[p.len()..bytes.len().min(SIZE_MARKER_MAX)];
    let Some(end) = rest.iter().position(|&b| b == 0x07) else {
        return if bytes.len() < SIZE_MARKER_MAX && rest.iter().all(|b| b.is_ascii_digit() || *b == b';') {
            MarkerAt::Partial
        } else {
            MarkerAt::No
        };
    };
    let Ok(body) = std::str::from_utf8(&rest[..end]) else {
        return MarkerAt::No;
    };
    let mut it = body.split(';');
    match (
        it.next().and_then(|c| c.parse::<u16>().ok()),
        it.next().and_then(|r| r.parse::<u16>().ok()),
        it.next(),
    ) {
        (Some(c), Some(r), None) if c > 0 && r > 0 => MarkerAt::Size(c, r, p.len() + end + 1),
        _ => MarkerAt::No,
    }
}

/// Every whole size marker in `bytes`: (offset in `bytes`, cols, rows, len).
pub fn size_markers(bytes: &[u8]) -> Vec<(usize, u16, u16, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(k) = bytes[i..].iter().position(|&b| b == 0x1b) {
        let at = i + k;
        match marker_at(&bytes[at..]) {
            MarkerAt::Size(c, r, len) => {
                out.push((at, c, r, len));
                i = at + len;
            }
            _ => i = at + 1,
        }
    }
    out
}

/// A piece of terminal output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermChunk {
    /// Session id.
    pub session: String,
    /// Offset of `bytes[0]` in the session's output.
    pub offset: u64,
    /// The client must clear its terminal model before applying `bytes` (replay restarted at
    /// the ring start because the requested offset was overwritten).
    pub reset: bool,
    /// Raw PTY output.
    pub bytes: Bytes,
}

impl TermChunk {
    /// Offset just past this chunk.
    pub fn end(&self) -> u64 {
        self.offset + self.bytes.len() as u64
    }
}

/// Encode one record (without the session id, which the stream implies).
pub fn encode_chunk(offset: u64, reset: bool, bytes: &[u8], out: &mut BytesMut) {
    out.reserve(HEADER + bytes.len());
    out.put_u64(offset);
    out.put_u8(if reset { FLAG_RESET } else { 0 });
    out.put_u32(bytes.len() as u32);
    out.put_slice(bytes);
}

/// Incremental record decoder.
#[derive(Debug, Default)]
pub struct ChunkDecoder {
    buf: BytesMut,
}

/// A malformed record.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("terminal record too large ({0} bytes)")]
pub struct ChunkError(pub usize);

impl ChunkDecoder {
    /// Feed stream bytes.
    pub fn push(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
    }

    /// Next complete record: (offset, reset, bytes).
    pub fn next_record(&mut self) -> Result<Option<(u64, bool, Bytes)>, ChunkError> {
        if self.buf.len() < HEADER {
            return Ok(None);
        }
        let len = u32::from_be_bytes(self.buf[9..13].try_into().unwrap()) as usize;
        if len > MAX_CHUNK {
            return Err(ChunkError(len));
        }
        if self.buf.len() < HEADER + len {
            return Ok(None);
        }
        let offset = self.buf.get_u64();
        let flags = self.buf.get_u8();
        self.buf.advance(4);
        let bytes = self.buf.split_to(len).freeze();
        Ok(Some((offset, flags & FLAG_RESET != 0, bytes)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_markers_parse() {
        let m = size_marker(93, 68);
        assert_eq!(marker_at(&m), MarkerAt::Size(93, 68, m.len()));
        for cut in 1..m.len() {
            assert_eq!(marker_at(&m[..cut]), MarkerAt::Partial, "cut {cut}");
        }
        assert_eq!(marker_at(b"\x1b[1m"), MarkerAt::No);
        assert_eq!(marker_at(b"\x1b]7795;meninx-size;9x;1\x07"), MarkerAt::No);
        assert_eq!(marker_at(b"\x1b]7795;meninx-size;0;1\x07"), MarkerAt::No);
        let mut s = b"ab\x1b[0m".to_vec();
        s.extend(&m);
        s.extend(b"cd");
        s.extend(size_marker(80, 24));
        assert_eq!(size_markers(&s), vec![(6, 93, 68, m.len()), (6 + m.len() + 2, 80, 24, size_marker(80, 24).len())]);
    }

    #[test]
    fn records_split_anywhere() {
        let mut wire = BytesMut::new();
        encode_chunk(0, true, b"hello", &mut wire);
        encode_chunk(5, false, b"", &mut wire);
        encode_chunk(5, false, &[7u8; 3000], &mut wire);
        for step in [1usize, 2, 7, 13, 100, 10_000] {
            let mut d = ChunkDecoder::default();
            let mut out = Vec::new();
            for piece in wire.chunks(step) {
                d.push(piece);
                while let Some(r) = d.next_record().unwrap() {
                    out.push(r);
                }
            }
            assert_eq!(out.len(), 3, "step {step}");
            assert_eq!(out[0], (0, true, Bytes::from_static(b"hello")));
            assert_eq!(out[1].0, 5);
            assert_eq!(out[2].2.len(), 3000);
        }
    }
}
