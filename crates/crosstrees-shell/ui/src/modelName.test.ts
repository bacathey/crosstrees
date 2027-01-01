import { describe, expect, it } from "vitest";
import { modelNameFromPath, truncatePath } from "./modelName";

describe("modelNameFromPath", () => {
  it("drops the final extension from the filename", () => {
    expect(modelNameFromPath("/home/brad/models/qwen2.5-coder-7b.gguf")).toBe(
      "qwen2.5-coder-7b",
    );
  });

  it("keeps quantization suffixes (only the final extension is dropped)", () => {
    expect(
      modelNameFromPath("/home/brad/models/llama-3.2-1b-instruct.Q4_K_M.gguf"),
    ).toBe("llama-3.2-1b-instruct.Q4_K_M");
  });

  it("handles other model file types", () => {
    expect(modelNameFromPath("/models/mistral.bin")).toBe("mistral");
    expect(modelNameFromPath("/models/embedding.safetensors")).toBe("embedding");
  });

  it("handles a bare filename with no directory", () => {
    expect(modelNameFromPath("phi-3-mini.gguf")).toBe("phi-3-mini");
  });

  it("keeps a file with no extension", () => {
    expect(modelNameFromPath("/models/model")).toBe("model");
  });

  it("treats a leading-dot filename as a hidden file, not an extension", () => {
    expect(modelNameFromPath("/models/.secret-model")).toBe(".secret-model");
  });

  it("trims whitespace and trailing separators", () => {
    expect(modelNameFromPath("  /models/gemma.gguf  ")).toBe("gemma");
    expect(modelNameFromPath("/models/dir/")).toBe("dir");
  });

  it("returns empty for empty input", () => {
    expect(modelNameFromPath("")).toBe("");
    expect(modelNameFromPath("   ")).toBe("");
  });
});

describe("truncatePath", () => {
  it("passes short paths through untouched", () => {
    expect(truncatePath("/models/qwen3-coder.gguf")).toBe(
      "/models/qwen3-coder.gguf",
    );
  });

  it("elides the middle of long paths, keeping head and tail", () => {
    const long =
      "/home/operator/.cache/huggingface/hub/models--muse-glimmer/"
      + "snapshots/abc/Muse-Glimmer-1.5-30B-UD-Q4_K_XL.gguf";
    const t = truncatePath(long);
    expect(t.length).toBeLessThanOrEqual(56);
    expect(t).toContain("…");
    expect(t.startsWith("/home/operator")).toBe(true);
    expect(t.endsWith("Q4_K_XL.gguf")).toBe(true);
  });

  it("honours a custom maximum", () => {
    // head of floor((12-1)/2)=5 chars, the ellipsis, tail of 5 chars.
    const t = truncatePath("/very/long/path/to/model.gguf", 12);
    expect(t).toBe("/very….gguf");
    expect(t.length).toBeLessThanOrEqual(12);
  });
});