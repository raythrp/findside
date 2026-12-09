//! Compressed storage for extracted segment text.
//!
//! Text for one file is concatenated into a single blob so repeated values
//! (spreadsheet rows especially) share a compression window. Each segment row
//! keeps its byte range into the decompressed blob.

use std::io::{Read, Write};

use anyhow::{Context, Result, bail};
use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;

pub const CODEC_DEFLATE: &str = "deflate";
pub const CODEC_NONE: &str = "none";

pub struct Encoded {
    pub codec: &'static str,
    /// Length of the uncompressed concatenated text.
    pub raw_bytes: i64,
    pub data: Vec<u8>,
    /// `(start, len)` pairs in the same order as the supplied texts.
    pub ranges: Vec<(i64, i64)>,
}

/// Concatenate and compress segment texts. Compression is only used when it
/// actually makes the blob smaller, so tiny or incompressible files stay raw.
pub fn encode(texts: &[String]) -> Result<Encoded> {
    let mut raw = String::new();
    let mut ranges = Vec::with_capacity(texts.len());
    for text in texts {
        let start = raw.len() as i64;
        raw.push_str(text);
        ranges.push((start, text.len() as i64));
    }

    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::new(6));
    encoder
        .write_all(raw.as_bytes())
        .context("could not compress stored text")?;
    let compressed = encoder
        .finish()
        .context("could not finish stored text compression")?;

    let (codec, data) = if compressed.len() < raw.len() {
        (CODEC_DEFLATE, compressed)
    } else {
        (CODEC_NONE, raw.as_bytes().to_vec())
    };

    Ok(Encoded {
        codec,
        raw_bytes: raw.len() as i64,
        data,
        ranges,
    })
}

/// Decompress a whole blob.
#[allow(dead_code)]
pub fn decode_blob(codec: &str, raw_bytes: i64, data: &[u8]) -> Result<Vec<u8>> {
    let raw = match codec {
        CODEC_NONE => data.to_vec(),
        CODEC_DEFLATE => {
            let mut out = Vec::with_capacity(raw_bytes.max(0) as usize);
            DeflateDecoder::new(data)
                .read_to_end(&mut out)
                .context("could not decompress stored text")?;
            out
        }
        other => bail!("unknown stored text codec: {other}"),
    };

    if raw.len() as i64 != raw_bytes {
        bail!(
            "stored text length mismatch: expected {raw_bytes}, got {}",
            raw.len()
        );
    }
    Ok(raw)
}

/// Slice one segment out of an already decompressed blob.
pub fn text_range(raw: &[u8], start: i64, len: i64) -> Result<String> {
    if start < 0 || len < 0 {
        bail!("stored text has an invalid segment range");
    }

    let start = start as usize;
    let end = start
        .checked_add(len as usize)
        .context("stored text segment range overflowed")?;
    if end > raw.len() {
        bail!("stored text segment range is outside the blob");
    }
    let text = std::str::from_utf8(&raw[start..end]).context("stored text is not valid UTF-8")?;
    Ok(text.to_string())
}

/// Read one segment range back out of a stored blob.
#[allow(dead_code)]
pub fn decode_segment(
    codec: &str,
    raw_bytes: i64,
    data: &[u8],
    start: i64,
    len: i64,
) -> Result<String> {
    let raw = decode_blob(codec, raw_bytes, data)?;
    text_range(&raw, start, len)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts() -> Vec<String> {
        vec![
            "Sheet1, row 1: invoice total 2024".to_string(),
            "Sheet1, row 2: invoice total 2025".to_string(),
            "Sheet1, row 3: invoice total 2026".to_string(),
        ]
    }

    #[test]
    fn round_trips_each_segment_range() {
        let texts = texts();
        let encoded = encode(&texts).unwrap();
        assert_eq!(encoded.codec, CODEC_DEFLATE);
        for (text, (start, len)) in texts.iter().zip(&encoded.ranges) {
            assert_eq!(
                decode_segment(
                    encoded.codec,
                    encoded.raw_bytes,
                    &encoded.data,
                    *start,
                    *len
                )
                .unwrap(),
                *text
            );
        }
    }

    #[test]
    fn unicode_boundaries_are_preserved() {
        let texts = vec!["Café résumé".to_string(), "naïve 日本語".to_string()];
        let encoded = encode(&texts).unwrap();
        for (text, (start, len)) in texts.iter().zip(&encoded.ranges) {
            assert_eq!(
                decode_segment(
                    encoded.codec,
                    encoded.raw_bytes,
                    &encoded.data,
                    *start,
                    *len
                )
                .unwrap(),
                *text
            );
        }
    }

    #[test]
    fn incompressible_small_blobs_stay_raw() {
        let texts = vec!["x".to_string()];
        let encoded = encode(&texts).unwrap();
        assert_eq!(encoded.codec, CODEC_NONE);
        assert_eq!(encoded.data, b"x");
    }

    #[test]
    fn rejects_bad_ranges_and_codecs() {
        let encoded = encode(&["hello".to_string()]).unwrap();
        assert!(decode_segment(encoded.codec, encoded.raw_bytes, &encoded.data, -1, 1).is_err());
        assert!(decode_segment(encoded.codec, encoded.raw_bytes, &encoded.data, 0, 99).is_err());
        assert!(decode_segment("brotli", 5, b"hello", 0, 5).is_err());
        assert!(decode_segment(encoded.codec, 99, &encoded.data, 0, 1).is_err());
    }
}
