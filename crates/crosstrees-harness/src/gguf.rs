//! GGUF header reading — the model's fingerprint, straight from the file on
//! disk (intelligent model loading, ADR 0035). The GGUF header is a small
//! key/value block that names the architecture, context length, layer count
//! and attention head dimensions. Those facts are what the tuning math needs
//! (weights ≈ file size; KV-cache bytes per token from the head dims), and
//! they are deterministic — no network required. This is the primary
//! metadata source; Hugging Face enrichment is secondary.

use std::path::Path;

use serde::{Deserialize, Serialize};

/// Why a GGUF file could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GgufError {
    /// No `GGUF` magic at the start of the file.
    BadMagic,
    /// A newer major version than this parser understands (currently 3).
    UnsupportedVersion(u32),
    /// The file ended in the middle of a structure.
    UnexpectedEof,
    /// The file could not be read from disk.
    Io(String),
}

impl std::fmt::Display for GgufError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GgufError::BadMagic => write!(f, "not a GGUF file (bad magic)"),
            GgufError::UnsupportedVersion(v) => write!(f, "unsupported GGUF version {v}"),
            GgufError::UnexpectedEof => write!(f, "GGUF file ended unexpectedly"),
            GgufError::Io(msg) => write!(f, "GGUF file unreadable: {msg}"),
        }
    }
}

impl std::error::Error for GgufError {}

/// The GGUF ggml type enum (the subset we parse or skip).
const TYPE_UINT8: u32 = 0;
const TYPE_INT8: u32 = 1;
const TYPE_UINT16: u32 = 2;
const TYPE_INT16: u32 = 3;
const TYPE_UINT32: u32 = 4;
const TYPE_INT32: u32 = 5;
const TYPE_FLOAT32: u32 = 6;
const TYPE_BOOL: u32 = 7;
const TYPE_STRING: u32 = 8;
const TYPE_ARRAY: u32 = 9;
const TYPE_UINT64: u32 = 10;
const TYPE_INT64: u32 = 11;
const TYPE_FLOAT64: u32 = 12;

/// A model's identity as described by its GGUF header.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelFingerprint {
    /// File the fingerprint was read from.
    pub path: String,
    /// Total file size in bytes — weights ≈ file size (header is negligible).
    pub file_bytes: u64,
    /// Tensor count from the header.
    pub tensor_count: u64,
    /// `general.architecture`, e.g. `llama`, `qwen2`.
    pub architecture: String,
    /// `<arch>.context_length` — the model's trained context ceiling.
    pub context_length: Option<u32>,
    /// `<arch>.block_count` — transformer layer count.
    pub block_count: Option<u32>,
    /// `<arch>.embedding_length`.
    pub embedding_length: Option<u32>,
    /// `<arch>.attention.head_count`.
    pub attention_head_count: Option<u32>,
    /// `<arch>.attention.key_length` — projected key head dim.
    pub attention_key_length: Option<u32>,
    /// `<arch>.attention.value_length` — projected value head dim.
    pub attention_value_length: Option<u32>,
    /// `<arch>.feed_forward_length`.
    pub feed_forward_length: Option<u32>,
    /// `<arch>.rope.freq_base`, when present.
    pub rope_freq_base: Option<f64>,
}

impl ModelFingerprint {
    /// Approximate KV-cache bytes per decoded token at f16 precision, for
    /// the full model (all layers). Needs layer count and both head dims:
    /// `layers × (key_dim + value_dim) × 2 (k+v) × 2 bytes`. GQA is already
    /// reflected because key/value lengths are the *projected* dims.
    pub fn kv_bytes_per_token(&self) -> Option<u64> {
        let layers = self.block_count?;
        let key = self.attention_key_length? as u64;
        let value = self.attention_value_length? as u64;
        if key == 0 || value == 0 {
            return None;
        }
        Some(
            (layers as u64)
                .saturating_mul(key + value)
                .saturating_mul(4),
        )
    }

    /// Weights ≈ file size in bytes (GGUF stores quantized weights inline;
    /// the header and metadata are a rounding error at these scales).
    pub fn weights_bytes(&self) -> u64 {
        self.file_bytes
    }
}

/// Read a GGUF file from disk and fingerprint it.
pub fn inspect(path: &Path) -> Result<ModelFingerprint, GgufError> {
    let bytes = std::fs::read(path).map_err(|e| GgufError::Io(e.to_string()))?;
    parse_header(&bytes, &path.to_string_lossy())
}

/// Parse the GGUF header from an in-memory buffer. Exposed so tests (and any
/// future streaming reader) can parse without a file on disk.
pub fn parse_header(bytes: &[u8], path: &str) -> Result<ModelFingerprint, GgufError> {
    let mut r = Reader::new(bytes);
    if r.magic()? != *b"GGUF" {
        return Err(GgufError::BadMagic);
    }
    let version = r.u32()?;
    if !(2..=3).contains(&version) {
        return Err(GgufError::UnsupportedVersion(version));
    }
    let tensor_count = r.u64()?;
    let kv_count = r.u64()?;

    let mut fp = ModelFingerprint {
        path: path.to_string(),
        file_bytes: bytes.len() as u64,
        tensor_count,
        architecture: String::new(),
        context_length: None,
        block_count: None,
        embedding_length: None,
        attention_head_count: None,
        attention_key_length: None,
        attention_value_length: None,
        feed_forward_length: None,
        rope_freq_base: None,
    };
    // v3 pads each key/value pair to `general.alignment` (default 32).
    let mut alignment: u64 = 32;
    for _ in 0..kv_count {
        if r.pos >= r.buf.len() {
            break;
        }
        let key = r.string()?;
        let value = r.value(&key, &mut fp)?;
        // Track the alignment the file declares for subsequent padding.
        if key == "general.alignment" {
            if let Some(v) = value.as_u64() {
                if v > 0 {
                    alignment = v;
                }
            }
        }
        r.pad_to(alignment);
    }
    if fp.architecture.is_empty() {
        return Err(GgufError::UnexpectedEof);
    }
    Ok(fp)
}

/// A parsed KV value — only the integer shape matters to us (the
/// `general.alignment` key); everything else is skipped past.
#[derive(Debug)]
enum Value {
    U64(u64),
    Other,
}

impl Value {
    fn as_u64(&self) -> Option<u64> {
        match self {
            Value::U64(v) => Some(*v),
            _ => None,
        }
    }
}

/// Little-endian cursor over the header bytes.
struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Reader { buf, pos: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], GgufError> {
        if self.pos + n > self.buf.len() {
            return Err(GgufError::UnexpectedEof);
        }
        let slice = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(slice)
    }

    fn magic(&mut self) -> Result<[u8; 4], GgufError> {
        let b = self.take(4)?;
        Ok([b[0], b[1], b[2], b[3]])
    }

    fn u32(&mut self) -> Result<u32, GgufError> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u64(&mut self) -> Result<u64, GgufError> {
        let b = self.take(8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(b);
        Ok(u64::from_le_bytes(a))
    }

    fn string(&mut self) -> Result<String, GgufError> {
        let len = self.u64()? as usize;
        // A length beyond the remaining file is a corrupt header, not a
        // 18-exabyte string; guard the allocation.
        if len > self.buf.len() - self.pos {
            return Err(GgufError::UnexpectedEof);
        }
        let b = self.take(len)?;
        Ok(String::from_utf8_lossy(b).into_owned())
    }

    fn pad_to(&mut self, align: u64) {
        let align = align as usize;
        if align <= 1 {
            return;
        }
        let rem = self.pos % align;
        if rem != 0 {
            self.pos += align - rem;
        }
    }

    /// Read one KV value; record the fingerprint fields we care about.
    fn value(&mut self, key: &str, fp: &mut ModelFingerprint) -> Result<Value, GgufError> {
        let ty = self.u32()?;
        match ty {
            TYPE_STRING => {
                let s = self.string()?;
                if key == "general.architecture" {
                    fp.architecture = s;
                }
                Ok(Value::Other)
            }
            TYPE_UINT32 | TYPE_INT32 => {
                let v = self.u32()?;
                record_u32(fp, key, v);
                Ok(Value::U64(v as u64))
            }
            TYPE_UINT64 | TYPE_INT64 => {
                let v = self.u64()?;
                Ok(Value::U64(v))
            }
            TYPE_UINT8 | TYPE_INT8 => {
                let b = self.take(1)?;
                Ok(Value::U64(b[0] as u64))
            }
            TYPE_UINT16 | TYPE_INT16 => {
                let b = self.take(2)?;
                let v = u16::from_le_bytes([b[0], b[1]]) as u64;
                Ok(Value::U64(v))
            }
            TYPE_BOOL => {
                let b = self.take(1)?;
                Ok(Value::U64(b[0] as u64))
            }
            TYPE_FLOAT32 => {
                let b = self.take(4)?;
                let v = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                if key.ends_with(".rope.freq_base") {
                    fp.rope_freq_base = Some(v as f64);
                }
                Ok(Value::Other)
            }
            TYPE_FLOAT64 => {
                self.take(8)?;
                Ok(Value::Other)
            }
            TYPE_ARRAY => {
                // Elements are tightly packed: elem_type u32, count u64,
                // then each element (v3 pads after the whole pair, not
                // per element).
                let elem = self.u32()?;
                let count = self.u64()?;
                for _ in 0..count {
                    self.skip_value(elem)?;
                }
                Ok(Value::Other)
            }
            other => Err(GgufError::Io(format!("unknown gguf type {other}"))),
        }
    }

    /// Skip one value of type `ty` (array elements only).
    fn skip_value(&mut self, ty: u32) -> Result<(), GgufError> {
        match ty {
            TYPE_UINT8 | TYPE_INT8 | TYPE_BOOL => {
                self.take(1)?;
            }
            TYPE_UINT16 | TYPE_INT16 => {
                self.take(2)?;
            }
            TYPE_UINT32 | TYPE_INT32 | TYPE_FLOAT32 => {
                self.take(4)?;
            }
            TYPE_UINT64 | TYPE_INT64 | TYPE_FLOAT64 => {
                self.take(8)?;
            }
            TYPE_STRING => {
                self.string()?;
            }
            TYPE_ARRAY => {
                let elem = self.u32()?;
                let count = self.u64()?;
                for _ in 0..count {
                    self.skip_value(elem)?;
                }
            }
            other => return Err(GgufError::Io(format!("unknown gguf type {other}"))),
        }
        Ok(())
    }
}

/// Distribute an integer value into the arch-suffixed fingerprint fields.
/// Keys look like `llama.context_length`; the prefix varies by architecture,
/// so we match on the suffix.
fn record_u32(fp: &mut ModelFingerprint, key: &str, v: u32) {
    if key.ends_with(".context_length") {
        fp.context_length = Some(v);
    } else if key.ends_with(".block_count") {
        fp.block_count = Some(v);
    } else if key.ends_with(".embedding_length") {
        fp.embedding_length = Some(v);
    } else if key.ends_with(".attention.head_count") {
        fp.attention_head_count = Some(v);
    } else if key.ends_with(".attention.key_length") {
        fp.attention_key_length = Some(v);
    } else if key.ends_with(".attention.value_length") {
        fp.attention_value_length = Some(v);
    } else if key.ends_with(".feed_forward_length") {
        fp.feed_forward_length = Some(v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tiny GGUF builder for synthetic files.
    struct Builder {
        buf: Vec<u8>,
        kvs: Vec<Vec<u8>>,
        tensors: u64,
    }

    fn b() -> Builder {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"GGUF");
        buf.extend_from_slice(&3u32.to_le_bytes());
        buf.extend_from_slice(&0u64.to_le_bytes()); // tensor count (patched later)
        buf.extend_from_slice(&0u64.to_le_bytes()); // kv count (patched later)
        Builder {
            buf,
            kvs: Vec::new(),
            tensors: 0,
        }
    }

    fn s(out: &mut Vec<u8>, v: &str) {
        out.extend_from_slice(&(v.len() as u64).to_le_bytes());
        out.extend_from_slice(v.as_bytes());
    }

    impl Builder {
        fn kv_str(mut self, key: &str, val: &str) -> Self {
            let mut pair = Vec::new();
            s(&mut pair, key);
            pair.extend_from_slice(&TYPE_STRING.to_le_bytes());
            s(&mut pair, val);
            self.kvs.push(pair);
            self
        }
        fn kv_u32(mut self, key: &str, val: u32) -> Self {
            let mut pair = Vec::new();
            s(&mut pair, key);
            pair.extend_from_slice(&TYPE_UINT32.to_le_bytes());
            pair.extend_from_slice(&val.to_le_bytes());
            self.kvs.push(pair);
            self
        }
        fn kv_f32(mut self, key: &str, val: f32) -> Self {
            let mut pair = Vec::new();
            s(&mut pair, key);
            pair.extend_from_slice(&TYPE_FLOAT32.to_le_bytes());
            pair.extend_from_slice(&val.to_le_bytes());
            self.kvs.push(pair);
            self
        }
        /// A string array — exercises the skip path (rope freq phases,
        /// chat templates, token lists all look like this).
        fn kv_str_array(mut self, key: &str, vals: &[&str]) -> Self {
            let mut pair = Vec::new();
            s(&mut pair, key);
            pair.extend_from_slice(&TYPE_ARRAY.to_le_bytes());
            pair.extend_from_slice(&TYPE_STRING.to_le_bytes());
            pair.extend_from_slice(&(vals.len() as u64).to_le_bytes());
            for v in vals {
                s(&mut pair, v);
            }
            self.kvs.push(pair);
            self
        }
        /// A scalar array — the other skip shape.
        fn kv_f32_array(mut self, key: &str, vals: &[f32]) -> Self {
            let mut pair = Vec::new();
            s(&mut pair, key);
            pair.extend_from_slice(&TYPE_ARRAY.to_le_bytes());
            pair.extend_from_slice(&TYPE_FLOAT32.to_le_bytes());
            pair.extend_from_slice(&(vals.len() as u64).to_le_bytes());
            for v in vals {
                pair.extend_from_slice(&v.to_le_bytes());
            }
            self.kvs.push(pair);
            self
        }
        /// A deliberately unaligned value: pad the last pair mid-stream so
        /// the v3 padding rule is exercised.
        fn pad(mut self, bytes: usize) -> Self {
            // The last pair gets trailing padding appended directly.
            let last = self.kvs.last_mut().expect("pad needs a prior kv");
            for _ in 0..bytes {
                last.push(0);
            }
            self
        }
        fn finish(mut self) -> Vec<u8> {
            for pair in &self.kvs {
                self.buf.extend_from_slice(pair);
                // Pad each pair to 32 like real writers do.
                let rem = self.buf.len() % 32;
                if rem != 0 {
                    for _ in 0..32 - rem {
                        self.buf.push(0);
                    }
                }
            }
            // Patch the tensor and kv counts in place (offsets 8 and 16).
            self.buf[8..16].copy_from_slice(&self.tensors.to_le_bytes());
            self.buf[16..24].copy_from_slice(&(self.kvs.len() as u64).to_le_bytes());
            self.buf
        }
    }

    fn full_model() -> Builder {
        b().kv_str("general.name", "test-model")
            .kv_str("general.architecture", "llama")
            .kv_str_array("tokenizer.ggml.tokens", &["<s>", "</s>", "hello", "world"])
            .kv_f32_array("rope.freq_base", &[10000.0])
            .kv_u32("llama.context_length", 4096)
            .kv_u32("llama.embedding_length", 4096)
            .kv_u32("llama.block_count", 32)
            .kv_u32("llama.attention.head_count", 32)
            .kv_u32("llama.attention.key_length", 128)
            .kv_u32("llama.attention.value_length", 128)
            .kv_u32("llama.feed_forward_length", 11008)
            .kv_f32("llama.rope.freq_base", 10000.0)
    }

    #[test]
    fn a_full_header_fingerprints_the_model() {
        let bytes = full_model().finish();
        let fp = parse_header(&bytes, "/models/test.gguf").unwrap();
        assert_eq!(fp.architecture, "llama");
        assert_eq!(fp.context_length, Some(4096));
        assert_eq!(fp.block_count, Some(32));
        assert_eq!(fp.embedding_length, Some(4096));
        assert_eq!(fp.attention_head_count, Some(32));
        assert_eq!(fp.attention_key_length, Some(128));
        assert_eq!(fp.attention_value_length, Some(128));
        assert_eq!(fp.feed_forward_length, Some(11008));
        assert_eq!(fp.rope_freq_base, Some(10000.0));
        // KV math: 32 layers × (128+128) × 4 bytes = 32768 B/token.
        assert_eq!(fp.kv_bytes_per_token(), Some(32_768));
        assert_eq!(fp.weights_bytes(), fp.file_bytes);
    }

    #[test]
    fn weights_track_file_size() {
        let bytes = full_model().finish();
        let fp = parse_header(&bytes, "x.gguf").unwrap();
        assert_eq!(fp.file_bytes, bytes.len() as u64);
    }

    #[test]
    fn misaligned_pairs_are_padded_past() {
        // pad(3) shifts the last pair off the 32-byte boundary; the reader's
        // per-pair padding must still land on the next pair.
        let bytes = full_model().pad(3).finish();
        let fp = parse_header(&bytes, "x").unwrap();
        assert_eq!(fp.architecture, "llama");
        assert_eq!(fp.block_count, Some(32));
    }

    #[test]
    fn kv_math_needs_layers_and_head_dims() {
        let mut fp = parse_header(&full_model().finish(), "x").unwrap();
        assert!(fp.kv_bytes_per_token().is_some());
        fp.block_count = None;
        assert_eq!(fp.kv_bytes_per_token(), None);
        fp.block_count = Some(1);
        fp.attention_value_length = Some(0);
        assert_eq!(fp.kv_bytes_per_token(), None);
    }

    #[test]
    fn bad_magic_is_rejected() {
        let mut bytes = full_model().finish();
        bytes[..4].copy_from_slice(b"GUFf");
        assert_eq!(parse_header(&bytes, "x"), Err(GgufError::BadMagic));
    }

    #[test]
    fn unknown_versions_are_rejected() {
        let mut bytes = full_model().finish();
        bytes[4..8].copy_from_slice(&4u32.to_le_bytes());
        assert_eq!(
            parse_header(&bytes, "x"),
            Err(GgufError::UnsupportedVersion(4))
        );
    }

    #[test]
    fn a_truncated_file_fails_loudly() {
        let bytes = full_model().finish();
        let truncated = &bytes[..bytes.len() - 40];
        assert!(parse_header(truncated, "x").is_err());
    }

    #[test]
    fn a_header_without_architecture_is_rejected() {
        let bytes = b()
            .kv_str("general.name", "no arch")
            .kv_u32("llama.context_length", 2048)
            .finish();
        assert_eq!(parse_header(&bytes, "x"), Err(GgufError::UnexpectedEof));
    }

    #[test]
    fn inspect_reads_a_real_file_from_disk() {
        let dir = std::env::temp_dir().join("crosstrees-gguf-test");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("synthetic.gguf");
        let bytes = full_model().finish();
        std::fs::write(&path, &bytes).unwrap();
        let fp = inspect(&path).unwrap();
        assert_eq!(fp.path, path.to_string_lossy());
        assert_eq!(fp.file_bytes, bytes.len() as u64);
        assert_eq!(fp.architecture, "llama");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn inspect_reports_unreadable_files() {
        let err = inspect(Path::new("/nonexistent/crosstrees.gguf")).unwrap_err();
        assert!(matches!(err, GgufError::Io(_)), "{err}");
    }
}
