import { describe, expect, it } from "vitest";
import { modelNameFromPath } from "./modelName";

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