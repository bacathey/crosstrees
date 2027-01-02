//! Runtime tuning — the recommendation engine (intelligent model loading,
//! ADR 0035). Pure math: a [`ModelFingerprint`] (what the model needs) meets
//! a [`HardwareSnapshot`] (what the rig has) and yields the flags a local
//! engine should boot with — context size, GPU layer split, threads, flash
//! attention, memory policy — plus the rationale in plain language. No I/O,
//! no store, no process spawning: the caller (engine manager / settings)
//! decides where the result goes.

use serde::{Deserialize, Serialize};

use crate::gguf::ModelFingerprint;
use crate::hardware::HardwareSnapshot;

/// How many transformer layers the GPU should hold. Serialized as the
/// store's TEXT dialect: `"all"`, `"none"`, or a bare number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GpuLayerSetting {
    /// Offload every layer.
    All,
    /// Offload the first N layers.
    Count(u32),
    /// CPU-only.
    Cpu,
}

impl GpuLayerSetting {
    /// Parse the store's TEXT dialect: `"all"`, `"none"`, or a bare
    /// layer count. `None` for anything else.
    pub fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            "all" => Some(GpuLayerSetting::All),
            "none" => Some(GpuLayerSetting::Cpu),
            n => n.parse::<u32>().ok().map(GpuLayerSetting::Count),
        }
    }

    /// The `--n-gl`-style flag value.
    pub fn as_flag(&self) -> String {
        match self {
            GpuLayerSetting::All => "all".to_string(),
            GpuLayerSetting::Count(n) => n.to_string(),
            GpuLayerSetting::Cpu => "0".to_string(),
        }
    }
}

impl std::fmt::Display for GpuLayerSetting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GpuLayerSetting::All => write!(f, "all"),
            GpuLayerSetting::Count(n) => write!(f, "{n}"),
            GpuLayerSetting::Cpu => write!(f, "none (CPU)"),
        }
    }
}

/// The recommended runtime configuration for one model on one rig.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tuning {
    /// Context size to boot with.
    pub ctx_size: u32,
    /// GPU layer split.
    pub gpu_layers: GpuLayerSetting,
    /// CPU threads for the prompt/decode loop.
    pub threads: u32,
    /// Request flash attention (`-fa on`).
    pub flash_attn: bool,
    /// Ask the OS to lock weights in RAM (mlock policy).
    pub memory_lock: bool,
    /// Use mmap for weight files (false = load fully into memory).
    pub mmap: bool,
    /// Human-readable reasons, in decision order — the operator-facing
    /// "why these numbers" and the audit trail for tuning changes.
    pub rationale: Vec<String>,
}

// Budget constants — conservative on purpose; the operator can override.
const MB: u64 = 1024 * 1024;
const GB: u64 = 1024 * MB;
/// Fraction of reported VRAM considered usable (driver + display overhead).
const VRAM_FACTOR: f64 = 0.92;
/// Fixed VRAM reserve for the server itself (compute buffers, CUDA ctx).
const VRAM_OVERHEAD: u64 = GB;
/// Fraction of system RAM considered usable for weights.
const RAM_FACTOR: f64 = 0.80;
/// VRAM held back when partially offloading (KV cache growth room).
const PARTIAL_RESERVE: u64 = GB / 2;
/// The context ladder: try the requested ceiling, then step down.
const CTX_LADDER: [u32; 3] = [16_384, 8_192, 4_096];
/// Fallback KV-cache estimate when the header lacks head dims: 64 KiB per
/// token per 4B-ish model is a safe over-estimate for common architectures.
const KV_FALLBACK_PER_TOKEN: u64 = 64 * 1024;

/// Recommend a runtime configuration for `fp` on `hw`.
pub fn recommend(fp: &ModelFingerprint, hw: &HardwareSnapshot) -> Tuning {
    let mut rationale: Vec<String> = Vec::new();

    let weights = fp.weights_bytes();
    let kv_per_token = fp.kv_bytes_per_token().unwrap_or(KV_FALLBACK_PER_TOKEN);
    if fp.kv_bytes_per_token().is_none() {
        rationale.push(
            "Header lacks attention head dims; KV cache estimated at 64 KiB/token.".to_string(),
        );
    }

    // The context the operator would like, capped by the ladder's top rung.
    let desired_ctx = fp.context_length.unwrap_or(8_192).min(CTX_LADDER[0]);
    if desired_ctx < CTX_LADDER[0] {
        rationale.push(format!(
            "Model trains to {desired_ctx} context; the ladder tops out there."
        ));
    }

    // GPU budget, if any.
    let vram_budget = match &hw.gpu {
        Some(gpu) => {
            let usable = (gpu.vram_bytes as f64 * VRAM_FACTOR) as u64;
            usable.saturating_sub(VRAM_OVERHEAD)
        }
        None => 0,
    };
    if let Some(gpu) = &hw.gpu {
        rationale.push(format!(
            "{} reports {} GiB VRAM; usable budget {} GiB after overhead.",
            gpu.name,
            gpu.vram_bytes / GB,
            vram_budget / GB
        ));
    } else {
        rationale.push("No GPU with reported VRAM; CPU path.".to_string());
    }

    let threads = hw.cpu_cores.max(1);
    let flash_attn = hw.gpu.is_some();

    // Per-layer weight cost, for the partial-offload math.
    let per_layer = fp
        .block_count
        .filter(|&b| b > 0)
        .map(|b| weights / u64::from(b));

    // 1) Can everything fit in VRAM at some rung of the context ladder?
    if vram_budget > 0 {
        for &ctx in CTX_LADDER.iter().filter(|c| **c <= desired_ctx) {
            let kv = kv_per_token.saturating_mul(u64::from(ctx));
            if weights.saturating_add(kv) <= vram_budget {
                rationale.push(format!(
                    "Weights + {ctx}-token KV cache fit in VRAM; all layers offloaded."
                ));
                return Tuning {
                    ctx_size: ctx,
                    gpu_layers: GpuLayerSetting::All,
                    threads,
                    flash_attn,
                    memory_lock: true,
                    mmap: true,
                    rationale,
                };
            }
        }
    }

    // 2) Partial offload: KV at the smallest rung + a reserve must fit, and
    //    there must be room for at least one layer beyond that.
    if vram_budget > 0 {
        if let Some(per_layer) = per_layer {
            let kv_floor = kv_per_token.saturating_mul(u64::from(CTX_LADDER[2]));
            let spare = vram_budget
                .saturating_sub(kv_floor)
                .saturating_sub(PARTIAL_RESERVE);
            let layers = spare / per_layer;
            if let Some(total) = fp.block_count.filter(|&b| b > 0) {
                if layers > 0 {
                    let n = (layers as u32).min(total);
                    rationale.push(format!(
                        "Model exceeds VRAM; offloading {n} of {total} layers, KV floor {} GiB at {}-token context, reserve {} MiB.",
                        kv_floor / GB,
                        CTX_LADDER[2],
                        PARTIAL_RESERVE / MB
                    ));
                    return Tuning {
                        ctx_size: CTX_LADDER[2],
                        gpu_layers: GpuLayerSetting::Count(n),
                        threads,
                        flash_attn,
                        memory_lock: true,
                        mmap: true,
                        rationale,
                    };
                }
            }
        }
    }

    // 3) CPU path.
    let mut cpu_rationale = format!("No VRAM fit found; running CPU-only with {threads} threads.");
    if weights > 0 && hw.ram_bytes > 0 && weights > (hw.ram_bytes as f64 * RAM_FACTOR) as u64 {
        cpu_rationale.push_str(&format!(
            " Warning: weights ({} GiB) exceed the usable RAM budget — expect paging or failure.",
            weights / GB
        ));
    }
    rationale.push(cpu_rationale);
    Tuning {
        ctx_size: CTX_LADDER[2].min(desired_ctx),
        gpu_layers: GpuLayerSetting::Cpu,
        threads,
        flash_attn: false,
        // mmap keeps the OS page cache warm across reloads; without VRAM to
        // justify pinning, lock only when everything fits comfortably.
        memory_lock: hw.ram_bytes > 0 && weights.saturating_mul(2) <= hw.ram_bytes,
        mmap: true,
        rationale,
    }
}

/// Render a tuning as llama-server CLI arguments. llama.cpp's flag surface
/// drifted (see ADR 0035): `-fa` takes a value since build 6325 and the
/// `--mlock`/`--no-mmap` pair became `-lm mlock|mmap+mlock|none` in build
/// 10875. `build` is the detected installed build number; `None` assumes a
/// current engine.
pub fn llama_cpp_flags(t: &Tuning, build: Option<u32>) -> Vec<String> {
    let mut args: Vec<String> = vec!["--ctx-size".into()];

    args.push(t.ctx_size.to_string());
    args.push("--n-gpu-layers".into());
    args.push(t.gpu_layers.as_flag());
    args.push("--threads".into());
    args.push(t.threads.to_string());

    if t.flash_attn {
        if build.is_none_or(|b| b >= 6_325) {
            args.push("--flash-attn".into());
            args.push("on".into());
        } else {
            args.push("--flash-attn".into());
        }
    }

    if t.memory_lock {
        if build.is_none_or(|b| b >= 10_875) {
            args.push("--mlock".into());
            args.push("on".into());
        } else {
            args.push("--mlock".into());
        }
    }
    if !t.mmap && build.is_none_or(|b| b >= 10_875) {
        args.push("--no-mmap".into());
    }

    args
}

/// llama.cpp builds from which `-lm` (the mlock/mmap policy flag) replaced
/// `--mlock`/`--no-mmap`.
pub const LLAMA_CPP_LM_BUILD: u32 = 10_875;
/// llama.cpp build from which `--flash-attn` requires an explicit value.
pub const LLAMA_CPP_FA_VALUE_BUILD: u32 = 6_325;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gguf::GgufError;

    /// A 4B-ish model: 2.5 GiB of weights, 32 layers, GQA head dims that
    /// yield 32 KiB of KV per token.
    fn small_model() -> ModelFingerprint {
        ModelFingerprint {
            path: "small.gguf".into(),
            file_bytes: 5 * GB / 2,
            tensor_count: 200,
            architecture: "llama".into(),
            context_length: Some(32_768),
            block_count: Some(32),
            embedding_length: Some(3072),
            attention_head_count: Some(32),
            attention_key_length: Some(128),
            attention_value_length: Some(128),
            feed_forward_length: Some(8192),
            rope_freq_base: Some(10_000.0),
        }
    }

    /// A 70B-ish model: 40 GiB of weights, 80 layers, 64 KiB KV/token.
    fn big_model() -> ModelFingerprint {
        small_model().with_size(40 * GB, 80)
    }

    trait WithSize {
        fn with_size(self, bytes: u64, layers: u32) -> ModelFingerprint;
    }
    impl WithSize for ModelFingerprint {
        fn with_size(mut self, bytes: u64, layers: u32) -> ModelFingerprint {
            self.file_bytes = bytes;
            self.block_count = Some(layers);
            self
        }
    }

    fn rig(gpu_vram: Option<u64>, ram: u64) -> HardwareSnapshot {
        HardwareSnapshot {
            cpu_model: "AMD Ryzen 9 7950X".into(),
            cpu_cores: 16,
            ram_bytes: ram,
            gpu: gpu_vram.map(|v| crate::hardware::GpuInfo {
                name: "Test GPU".into(),
                vram_bytes: v,
            }),
            collected_at: "2027-01-02 00:00:00".into(),
        }
    }

    #[test]
    fn a_small_model_fits_an_24gb_card_entirely() {
        // 24 GiB VRAM → 0.92×24 − 1 ≈ 21.1 GiB budget; weights 2.5 GiB,
        // KV at 16k tokens = 0.5 GiB. Fits at the top rung.
        let t = recommend(&small_model(), &rig(Some(24 * GB), 64 * GB));
        assert_eq!(t.gpu_layers, GpuLayerSetting::All);
        assert_eq!(t.ctx_size, 16_384);
        assert_eq!(t.threads, 16);
        assert!(t.flash_attn);
        assert!(t.rationale.iter().any(|r| r.contains("fit in VRAM")));
    }

    #[test]
    fn the_context_ladder_steps_down_to_fit() {
        // 8 GiB card: budget ≈ 6.36 GiB. A heavy-KV model (512-dim head
        // dims → 32 layers × (512+512) × 4 = 128 KiB/token) with 4.5 GiB
        // of weights forces stepping: 16k → 2 GiB KV, 8k → 1 GiB, 4k → 0.5 GiB.
        let heavy = ModelFingerprint {
            attention_key_length: Some(512),
            attention_value_length: Some(512),
            file_bytes: 9 * GB / 2,
            ..small_model()
        };
        let t = recommend(&heavy, &rig(Some(8 * GB), 64 * GB));
        // 4.5 GiB + 16k KV (2 GiB) = 6.5 GiB > 6.36 GiB budget → step.
        // 4.5 GiB + 8k KV (1 GiB) = 5.5 GiB ≤ 6.36 GiB → all layers at 8k.
        assert_eq!(t.gpu_layers, GpuLayerSetting::All);
        assert_eq!(t.ctx_size, 8_192);
    }

    #[test]
    fn a_70b_on_a_24gb_card_partial_offloads() {
        let hw = rig(Some(24 * GB), 128 * GB);
        let t = recommend(&big_model(), &hw);
        // Budget ≈ 21.1 GiB; KV floor at 4k = 0.25 GiB; reserve 0.5 GiB;
        // spare ≈ 20.35 GiB; per layer = 0.5 GiB → n = 40 layers.
        match t.gpu_layers {
            GpuLayerSetting::Count(n) => {
                assert!(n > 0 && n < 80, "partial split, got {n}");
            }
            other => panic!("expected a partial split, got {other}"),
        }
        assert_eq!(t.ctx_size, 4_096);
        assert!(!t.flash_attn || t.gpu_layers != GpuLayerSetting::Cpu);
        assert!(t.rationale.iter().any(|r| r.contains("offloading")));
    }

    #[test]
    fn a_70b_without_a_gpu_runs_on_cpu() {
        let t = recommend(&big_model(), &rig(None, 128 * GB));
        assert_eq!(t.gpu_layers, GpuLayerSetting::Cpu);
        assert_eq!(t.threads, 16);
        assert!(!t.flash_attn);
        // 40 GiB weights vs 102 GiB usable RAM: lock is justified.
        assert!(t.memory_lock);
        assert!(t.rationale.iter().any(|r| r.contains("CPU-only")));
    }

    #[test]
    fn a_huge_model_on_a_small_rig_warns() {
        // 40 GiB weights vs 48 GiB RAM (38.4 GiB usable) → paging warning.
        let t = recommend(&big_model(), &rig(None, 48 * GB));
        assert_eq!(t.gpu_layers, GpuLayerSetting::Cpu);
        assert!(!t.memory_lock);
        assert!(
            t.rationale.iter().any(|r| r.contains("expect paging")),
            "{:?}",
            t.rationale
        );
    }

    #[test]
    fn a_bare_rig_degrades_gracefully() {
        let hw = HardwareSnapshot {
            cpu_model: String::new(),
            cpu_cores: 1,
            ram_bytes: 0,
            gpu: None,
            collected_at: "2027-01-02 00:00:00".into(),
        };
        let t = recommend(&small_model(), &hw);
        assert_eq!(t.gpu_layers, GpuLayerSetting::Cpu);
        assert_eq!(t.threads, 1);
        // No RAM reported: mlock is not justified.
        assert!(!t.memory_lock);
    }

    #[test]
    fn missing_head_dims_fall_back_to_the_estimate() {
        let mut fp = small_model();
        fp.attention_key_length = None;
        let t = recommend(&fp, &rig(Some(24 * GB), 64 * GB));
        assert!(t.rationale.iter().any(|r| r.contains("64 KiB/token")));
        // Still fits (64 KiB × 16k = 1 GiB + 2.5 GiB weights < 21 GiB).
        assert_eq!(t.gpu_layers, GpuLayerSetting::All);
    }

    #[test]
    fn flags_render_for_a_current_engine() {
        let t = Tuning {
            ctx_size: 8_192,
            gpu_layers: GpuLayerSetting::Count(28),
            threads: 8,
            flash_attn: true,
            memory_lock: true,
            mmap: true,
            rationale: vec![],
        };
        // Unknown build → assume current.
        assert_eq!(
            llama_cpp_flags(&t, None),
            vec![
                "--ctx-size",
                "8192",
                "--n-gpu-layers",
                "28",
                "--threads",
                "8",
                "--flash-attn",
                "on",
                "--mlock",
                "on",
            ]
        );
        // An explicitly current build agrees.
        assert_eq!(llama_cpp_flags(&t, Some(11_000)), llama_cpp_flags(&t, None));
    }

    #[test]
    fn flags_render_for_a_drifted_engine() {
        let t = Tuning {
            ctx_size: 4_096,
            gpu_layers: GpuLayerSetting::Cpu,
            threads: 4,
            flash_attn: true,
            memory_lock: true,
            mmap: true,
            rationale: vec![],
        };
        // Pre-10875: bare --mlock; pre-6325 build gets bare --flash-attn.
        let old = llama_cpp_flags(&t, Some(6_000));
        assert_eq!(
            old,
            vec![
                "--ctx-size",
                "4096",
                "--n-gpu-layers",
                "0",
                "--threads",
                "4",
                "--flash-attn",
                "--mlock",
            ]
        );
        // Between the drifts: -fa on but bare --mlock.
        let mid = llama_cpp_flags(&t, Some(7_000));
        assert_eq!(
            mid,
            vec![
                "--ctx-size",
                "4096",
                "--n-gpu-layers",
                "0",
                "--threads",
                "4",
                "--flash-attn",
                "on",
                "--mlock",
            ]
        );
    }

    #[test]
    fn layer_settings_render_as_the_store_dialect() {
        assert_eq!(GpuLayerSetting::All.as_flag(), "all");
        assert_eq!(GpuLayerSetting::Count(17).as_flag(), "17");
        assert_eq!(GpuLayerSetting::Cpu.as_flag(), "0");
    }

    #[test]
    fn layer_settings_parse_back_from_the_store_dialect() {
        assert_eq!(GpuLayerSetting::parse("all"), Some(GpuLayerSetting::All));
        assert_eq!(GpuLayerSetting::parse("none"), Some(GpuLayerSetting::Cpu));
        assert_eq!(
            GpuLayerSetting::parse("17"),
            Some(GpuLayerSetting::Count(17))
        );
        // '0' is the numeric form of the CPU path.
        assert_eq!(GpuLayerSetting::parse("0"), Some(GpuLayerSetting::Count(0)));
        assert_eq!(GpuLayerSetting::parse("all layers"), None);
        assert_eq!(GpuLayerSetting::parse(""), None);
    }

    #[test]
    fn drift_build_numbers_are_the_documented_ones() {
        // Pinned so the constants can't silently drift from the ADR.
        assert_eq!(LLAMA_CPP_LM_BUILD, 10_875);
        assert_eq!(LLAMA_CPP_FA_VALUE_BUILD, 6_325);
        // And the error type they sit beside still exists (sanity).
        let _: GgufError = GgufError::BadMagic;
    }
}
