//! Bounded, lossless storage for new raster aperture observations.
//! Deserialization never inflates a stream. The page and document budgets
//! charge its entire declared area before the verifier requests the pixels.
use crate::input::raster::RasterCoursePatch;
use flate2::{Compression, Decompress, FlushDecompress, Status, write::ZlibEncoder};
use serde::{Deserialize, Serialize};
use std::io::Write;

const MAX_SAMPLES: usize = 1_500_000;
const DIGITS: &[u8; 16] = b"0123456789abcdef";

/// Row-major luma followed by the corresponding 0/1 neutral-ink bytes.
/// One zlib stream, encoded as lowercase hexadecimal for JSON transport.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Patch {
    pub bounds: [u32; 4],
    zlib_hex: String,
}

impl Patch {
    pub(crate) fn samples(&self) -> Option<usize> {
        let [x, y, u, v] = self.bounds.map(|k| k as usize);
        let n = u.checked_sub(x)?.checked_mul(v.checked_sub(y)?)?;
        ((1..=MAX_SAMPLES).contains(&n) && u <= 32768 && v <= 32768).then_some(n)
    }

    pub(crate) fn pack(src: &RasterCoursePatch) -> Option<Self> {
        let mut proof = Self {
            bounds: src.bounds,
            zlib_hex: String::new(),
        };
        let n = proof.samples()?;
        if n != src.luma.len() || n != src.neutral_ink.len() {
            return None;
        }
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(&src.luma).ok()?;
        let mut chunk = [0; 4096];
        for part in src.neutral_ink.chunks(chunk.len()) {
            for (v, &ink) in chunk.iter_mut().zip(part) {
                *v = u8::from(ink);
            }
            encoder.write_all(&chunk[..part.len()]).ok()?;
        }
        let stream = encoder.finish().ok()?;
        if stream.len() > 2 * n + n / 8 + 128 {
            return None;
        }
        proof.zlib_hex.reserve(2 * stream.len());
        for v in stream {
            proof.zlib_hex.push(DIGITS[usize::from(v >> 4)] as char);
            proof.zlib_hex.push(DIGITS[usize::from(v & 15)] as char);
        }
        Some(proof)
    }

    pub(crate) fn unpack(&self) -> Option<RasterCoursePatch> {
        let n = self.samples()?;
        let hex = self.zlib_hex.as_bytes();
        if !hex.len().is_multiple_of(2) || hex.len() / 2 > 2 * n + n / 8 + 128 {
            return None;
        }
        let digit = |b| match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            _ => None,
        };
        let mut payload = Vec::with_capacity(hex.len() / 2);
        for pair in hex.chunks_exact(2) {
            payload.push((digit(pair[0])? << 4) | digit(pair[1])?);
        }
        // One guard byte lets the backend finish the checksum even when
        // the exact output fits. Never collect a dynamically growing stream.
        let mut bytes = vec![0; 2 * n + 1];
        let mut decoder = Decompress::new(true);
        if decoder
            .decompress(&payload, &mut bytes, FlushDecompress::Finish)
            .ok()?
            != Status::StreamEnd
            || decoder.total_in() != payload.len() as u64
            || decoder.total_out() != (2 * n) as u64
            || bytes[n..2 * n].iter().any(|&v| v > 1)
        {
            return None;
        }
        let neutral_ink = bytes[n..2 * n].iter().map(|&v| v == 1).collect();
        bytes.truncate(n);
        Some(RasterCoursePatch {
            bounds: self.bounds,
            luma: bytes,
            neutral_ink,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_every_sample_and_rejects_damaged_or_oversized_data() {
        let p = RasterCoursePatch {
            bounds: [11, 9, 268, 266],
            luma: (0..257 * 257).map(|i| (i % 256) as u8).collect(),
            neutral_ink: (0..257 * 257).map(|i| i % 3 == 2).collect(),
        };
        let packed = Patch::pack(&p).unwrap();
        assert_eq!(packed.unpack().unwrap(), p);
        assert!(packed.zlib_hex.len() < p.luma.len());
        for bounds in [
            [12, 9, 268, 266],
            [11, 9, 269, 266],
            [0, 0, 32768, 32768],
            [0, 0, 1, 1],
            [9, 9, 8, 7],
        ] {
            let mut bad = packed.clone();
            bad.bounds = bounds;
            assert!(bad.unpack().is_none());
        }
        for suffix in ["00", "g0", "a"] {
            let mut bad = packed.clone();
            bad.zlib_hex.push_str(suffix);
            assert!(bad.unpack().is_none());
        }
        let mut bad = packed;
        bad.zlib_hex.truncate(bad.zlib_hex.len() - 2);
        assert!(bad.unpack().is_none());
    }
}
