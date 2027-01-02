// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { defaultRoute, invokeMock } from "../testHelpers";
import ModelTuningCard from "./ModelTuningCard";

function autoAdvice(overrides: Record<string, unknown> = {}) {
  return {
    fingerprint: {
      path: "/models/q4.gguf",
      file_bytes: 8 * 1024 * 1024 * 1024,
      tensor_count: 291,
      architecture: "llama",
      context_length: 8192,
      block_count: 32,
      embedding_length: 4096,
      attention_head_count: 32,
      attention_key_length: 128,
      attention_value_length: 128,
      feed_forward_length: 11008,
      rope_freq_base: 10000,
    },
    hardware: {
      cpu_model: "AMD Ryzen 9 5950X 16-Core Processor",
      cpu_cores: 16,
      ram_bytes: 64 * 1024 * 1024 * 1024,
      gpu: { name: "NVIDIA GeForce RTX 4090", vram_bytes: 24 * 1024 * 1024 * 1024 },
      collected_at: "2026-01-01 00:00:00",
    },
    tuning: {
      ctx_size: 8192,
      gpu_layers: "All",
      threads: 16,
      flash_attn: true,
      memory_lock: true,
      mmap: true,
      rationale: ["8 GiB weights + 8k KV fit in 24 GiB VRAM."],
      ...overrides,
    },
  };
}

const MANUAL_PROFILE = {
  id: 7,
  model_path: "/models/q4.gguf",
  engine_kind: "llama_cpp",
  ctx_size: 4096,
  gpu_layers: "24",
  threads: 8,
  flash_attn: false,
  memory_lock: true,
  mmap: false,
  extra_flags: [],
  source: "manual" as const,
  rationale: ["Tuned manually by the operator."],
  created_at: "2026-01-01 00:00:00",
  updated_at: "2026-01-01 00:00:00",
};

beforeEach(() => {
  invokeMock.mockReset();
  defaultRoute();
});
afterEach(cleanup);

describe("ModelTuningCard", () => {
  it("shows the recommendation with an auto badge when no profile exists", async () => {
    defaultRoute({
      recommend_runtime_config: async () => autoAdvice(),
    });
    render(<ModelTuningCard modelPath="/models/q4.gguf" />);
    const summary = await screen.findByTestId("tuning-summary");
    expect(summary.textContent).toBe("ctx 8192 · all layers · 16 threads");
    expect(screen.getByTestId("tuning-source").textContent).toBe("auto-tuned");

    // The rationale is available behind the toggle.
    fireEvent.click(screen.getByTestId("tuning-rationale-toggle"));
    expect(screen.getByTestId("tuning-rationale").textContent).toContain(
      "fit in 24 GiB VRAM",
    );
  });

  it("prefers the stored profile over the recommendation", async () => {
    defaultRoute({
      recommend_runtime_config: async () => autoAdvice(),
      model_runtime_profile: async () => MANUAL_PROFILE,
    });
    render(<ModelTuningCard modelPath="/models/q4.gguf" />);
    const summary = await screen.findByTestId("tuning-summary");
    expect(summary.textContent).toBe("ctx 4096 · 24 layers · 8 threads");
    expect(screen.getByTestId("tuning-source").textContent).toBe(
      "tuned by operator",
    );
  });

  it("tunes: the form opens on the effective config and saves a manual profile", async () => {
    defaultRoute({
      recommend_runtime_config: async () => autoAdvice(),
    });
    render(<ModelTuningCard modelPath="/models/q4.gguf" />);
    await screen.findByTestId("tuning-summary");

    fireEvent.click(screen.getByTestId("tuning-edit"));
    const form = screen.getByTestId("tuning-form");
    expect(form).toBeTruthy();
    // The form opens on the effective (recommended) numbers.
    expect((screen.getByTestId("tuning-ctx") as HTMLInputElement).value).toBe("8192");
    expect((screen.getByTestId("tuning-gpu") as HTMLInputElement).value).toBe("all");
    expect((screen.getByTestId("tuning-threads") as HTMLInputElement).value).toBe("16");

    // Override, then save.
    fireEvent.change(screen.getByTestId("tuning-ctx"), {
      target: { value: "4096" },
    });
    fireEvent.change(screen.getByTestId("tuning-gpu"), { target: { value: "24" } });
    fireEvent.click(screen.getByTestId("tuning-flash"));
    fireEvent.click(screen.getByTestId("tuning-save"));

    await waitFor(() => {
      const saveCall = invokeMock.mock.calls.find((c) => c[0] === "save_model_runtime_profile");
      expect(saveCall).toBeTruthy();
      expect(saveCall![1]).toMatchObject({
        modelPath: "/models/q4.gguf",
        ctxSize: 4096,
        gpuLayers: "24",
        flashAttn: false, // was checked true, toggled off
      });
    });
    // Back to summary, now manual.
    const summary = await screen.findByTestId("tuning-summary");
    expect(summary.textContent).toBe("ctx 4096 · 24 layers · 16 threads");
    expect(screen.getByTestId("tuning-source").textContent).toBe("tuned by operator");
  });

  it("rejects invalid numbers with an error", async () => {
    defaultRoute({
      recommend_runtime_config: async () => autoAdvice(),
    });
    render(<ModelTuningCard modelPath="/models/q4.gguf" />);
    await screen.findByTestId("tuning-summary");
    fireEvent.click(screen.getByTestId("tuning-edit"));
    fireEvent.change(screen.getByTestId("tuning-ctx"), { target: { value: "abc" } });
    fireEvent.click(screen.getByTestId("tuning-save"));
    expect((await screen.findByTestId("tuning-error")).textContent).toContain("ctx ≥ 256");
  });

  it("stays hidden when the model cannot be fingerprinted and has no profile", async () => {
    defaultRoute({
      recommend_runtime_config: async () => {
        throw new Error("not a GGUF file");
      },
      model_runtime_profile: async () => null,
    });
    render(<ModelTuningCard modelPath="/models/model.safetensors" />);
    await waitFor(() => {
      expect(screen.queryByTestId("model-tuning-card")).toBeNull();
    });
  });

  it("reloads when the model path changes", async () => {
    defaultRoute({
      recommend_runtime_config: async (args: any) => ({
        ...autoAdvice(),
        fingerprint: { ...autoAdvice().fingerprint, path: args.modelPath },
        tuning: { ...autoAdvice().tuning, ctx_size: 16384 },
      }),
    });
    const { rerender } = render(<ModelTuningCard modelPath="/models/a.gguf" />);
    expect((await screen.findByTestId("tuning-summary")).textContent).toContain("ctx 16384");

    defaultRoute({
      recommend_runtime_config: async () => ({
        ...autoAdvice(),
        fingerprint: { ...autoAdvice().fingerprint, path: "/models/b.gguf" },
        tuning: { ...autoAdvice().tuning, ctx_size: 4096, gpu_layers: "Cpu" },
      }),
    });
    rerender(<ModelTuningCard modelPath="/models/b.gguf" />);
    await waitFor(() => {
      expect(screen.getByTestId("tuning-summary").textContent).toBe(
        "ctx 4096 · none (CPU) layers · 16 threads",
      );
    });
  });
});