// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { defaultRoute, invokeMock } from "../testHelpers";
import LocalModelPicker from "./LocalModelPicker";

const HF_RESULTS = [
  {
    id: "bartowski/Llama-3.2-1B-Instruct-GGUF",
    downloads: 123456,
    likes: 678,
    description: "Quantized Llama 3.2 1B",
  },
  {
    id: "someone/tiny-model",
    downloads: 42,
    likes: 3,
    description: null,
  },
];

const HF_FILES = [
  { path: "tiny.gguf", size: 500 * 1024 * 1024 },
  { path: "larger/Q4_K_M.gguf", size: 1_500_000_000 },
];

beforeEach(() => {
  invokeMock.mockReset();
  defaultRoute();
});
afterEach(cleanup);

describe("LocalModelPicker — Hugging Face search", () => {
  it("offers Browse and a Hugging Face search toggle when no file is picked", () => {
    render(<LocalModelPicker path="" onChange={() => {}} />);
    expect(screen.getByTestId("browse-model-file")).toBeTruthy();
    expect(screen.getByTestId("hf-search-toggle")).toBeTruthy();
  });

  it("searches the Hub through the backend and lists results", async () => {
    defaultRoute({ hf_search_models: async () => HF_RESULTS });
    render(<LocalModelPicker path="" onChange={() => {}} />);
    fireEvent.click(screen.getByTestId("hf-search-toggle"));
    fireEvent.change(screen.getByLabelText(/hugging face search/i), {
      target: { value: "llama" },
    });
    fireEvent.click(screen.getByTestId("hf-search-go"));
    const results = await screen.findByTestId("hf-results");
    expect(results.textContent).toContain("bartowski/Llama-3.2-1B-Instruct-GGUF");
    expect(results.textContent).toContain("123k downloads");
    expect(screen.getByTestId("hf-result-someone/tiny-model").textContent).toContain(
      "tiny-model",
    );
    expect(invokeMock).toHaveBeenCalledWith("hf_search_models", { query: "llama" });
  });

  it("shows a repo's hostable files smallest first, with an honest download note", async () => {
    defaultRoute({
      hf_search_models: async () => HF_RESULTS,
      hf_model_files: async () => HF_FILES,
    });
    render(<LocalModelPicker path="" onChange={() => {}} />);
    fireEvent.click(screen.getByTestId("hf-search-toggle"));
    fireEvent.change(screen.getByLabelText(/hugging face search/i), {
      target: { value: "llama" },
    });
    fireEvent.click(screen.getByTestId("hf-search-go"));
    fireEvent.click(await screen.findByTestId(`hf-result-${HF_RESULTS[0].id}`));
    const repo = await screen.findByTestId("hf-repo-files");
    expect(repo.textContent).toContain("bartowski/Llama-3.2-1B-Instruct-GGUF");
    // File basenames and human sizes (sorted smallest first by the backend).
    expect(repo.textContent).toContain("tiny.gguf");
    expect(repo.textContent).toContain("Q4_K_M.gguf");
    expect(repo.textContent).toMatch(/500 MB/);
    expect(repo.textContent).toMatch(/1\.4 GB/);
    expect(invokeMock).toHaveBeenCalledWith("hf_model_files", {
      repoId: "bartowski/Llama-3.2-1B-Instruct-GGUF",
    });
    // No download manager exists yet — the UI says so plainly.
    expect(screen.getByTestId("hf-download-note").textContent).toContain("coming soon");
  });

  it("enriches the selected repo with tag, params, and license (ADR 0035)", async () => {
    defaultRoute({
      hf_search_models: async () => HF_RESULTS,
      hf_model_files: async () => HF_FILES,
      hf_model_metadata: async () => ({
        id: HF_RESULTS[0].id,
        downloads: 123456,
        likes: 678,
        pipeline_tag: "text-generation",
        license: "mit",
        param_count: 1_234_567_890,
      }),
    });
    render(<LocalModelPicker path="" onChange={() => {}} />);
    fireEvent.click(screen.getByTestId("hf-search-toggle"));
    fireEvent.change(screen.getByLabelText(/hugging face search/i), {
      target: { value: "llama" },
    });
    fireEvent.click(screen.getByTestId("hf-search-go"));
    fireEvent.click(await screen.findByTestId(`hf-result-${HF_RESULTS[0].id}`));
    const meta = await screen.findByTestId("hf-repo-meta");
    expect(meta.textContent).toContain("text-generation");
    expect(meta.textContent).toContain("1.2B params");
    expect(meta.textContent).toContain("mit");
  });

  it("repo metadata failure does not fail the file listing", async () => {
    defaultRoute({
      hf_search_models: async () => HF_RESULTS,
      hf_model_files: async () => HF_FILES,
      hf_model_metadata: async () => {
        throw new Error("rate limited");
      },
    });
    render(<LocalModelPicker path="" onChange={() => {}} />);
    fireEvent.click(screen.getByTestId("hf-search-toggle"));
    fireEvent.change(screen.getByLabelText(/hugging face search/i), {
      target: { value: "llama" },
    });
    fireEvent.click(screen.getByTestId("hf-search-go"));
    fireEvent.click(await screen.findByTestId(`hf-result-${HF_RESULTS[0].id}`));
    const repo = await screen.findByTestId("hf-repo-files");
    expect(repo.textContent).toContain("tiny.gguf");
    expect(screen.queryByTestId("hf-repo-meta")).toBeNull();
    expect(screen.queryByTestId("hf-search-error")).toBeNull();
  });

  it("Back closes the search panel", async () => {
    render(<LocalModelPicker path="" onChange={() => {}} />);
    fireEvent.click(screen.getByTestId("hf-search-toggle"));
    expect(screen.getByTestId("hf-search")).toBeTruthy();
    fireEvent.click(screen.getByText("Back"));
    await waitFor(() =>
      expect(screen.queryByTestId("hf-search")).toBeNull(),
    );
    expect(screen.getByTestId("hf-search-toggle")).toBeTruthy();
  });

  it("search errors surface instead of failing silently", async () => {
    defaultRoute({
      hf_search_models: async () => {
        throw new Error("provider returned 429");
      },
    });
    render(<LocalModelPicker path="" onChange={() => {}} />);
    fireEvent.click(screen.getByTestId("hf-search-toggle"));
    fireEvent.change(screen.getByLabelText(/hugging face search/i), {
      target: { value: "llama" },
    });
    fireEvent.click(screen.getByTestId("hf-search-go"));
    const err = await screen.findByTestId("hf-search-error");
    expect(err.textContent).toContain("429");
  });

  it("Copy repo id copies the selected repository id", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    defaultRoute({
      hf_search_models: async () => HF_RESULTS,
      hf_model_files: async () => HF_FILES,
    });
    render(<LocalModelPicker path="" onChange={() => {}} />);
    fireEvent.click(screen.getByTestId("hf-search-toggle"));
    fireEvent.change(screen.getByLabelText(/hugging face search/i), {
      target: { value: "llama" },
    });
    fireEvent.click(screen.getByTestId("hf-search-go"));
    fireEvent.click(await screen.findByTestId(`hf-result-${HF_RESULTS[0].id}`));
    fireEvent.click(await screen.findByTestId("hf-copy-repo-id"));
    await waitFor(() =>
      expect(writeText).toHaveBeenCalledWith("bartowski/Llama-3.2-1B-Instruct-GGUF"),
    );
    expect(screen.getByTestId("hf-copy-repo-id").textContent).toBe("Copied");
  });

  it("selected file shows the file-stem name and keeps Browse available", () => {
    render(
      <LocalModelPicker
        path="/models/qwen3-coder.gguf"
        onChange={() => {}}
      />,
    );
    expect(screen.getByTestId("local-model-name").textContent).toBe("qwen3-coder");
    expect(screen.getByTestId("local-model-selected").textContent).toContain(
      "/models/qwen3-coder.gguf",
    );
  });
});

describe("LocalModelPicker — Test button", () => {
  it("offers Test only when a test base URL is supplied", () => {
    const { unmount } = render(
      <LocalModelPicker path="/models/qwen3-coder.gguf" onChange={() => {}} />,
    );
    expect(screen.queryByTestId("test-local-model")).toBeNull();
    unmount();
    render(
      <LocalModelPicker
        path="/models/qwen3-coder.gguf"
        onChange={() => {}}
        testBaseUrl="http://127.0.0.1:8931/v1"
      />,
    );
    expect(screen.getByTestId("test-local-model")).toBeTruthy();
  });

  it("a positive probe marks the model tested with name, badge and verdict", async () => {
    defaultRoute({
      detect_engine_for_model: async () => "llama_cpp",
    });
    render(
      <LocalModelPicker
        path="/models/qwen3-coder.gguf"
        onChange={() => {}}
        testBaseUrl="http://127.0.0.1:8931/v1"
      />,
    );
    fireEvent.click(screen.getByTestId("test-local-model"));
    // The probe runs against the engine URL with the file-stem model name.
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("probe_model_endpoint", {
        baseUrl: "http://127.0.0.1:8931/v1",
        apiKey: null,
        model: "qwen3-coder",
      }),
    );
    // Tested display: checkmark, engine chip, hosting note, verdict line.
    const tested = await screen.findByTestId("local-model-tested");
    expect(tested.textContent).toContain("✓");
    expect(screen.getByTestId("local-model-badge").textContent).toBe(
      "llama.cpp",
    );
    expect(screen.getByTestId("local-model-selected").textContent).toContain(
      "hosted by crosstrees",
    );
    const probe = screen.getByTestId("local-model-probe");
    expect(probe.className).toBe("success-message");
    expect(probe.textContent).toContain("llama.cpp");
    // The button becomes a re-test.
    expect(screen.getByTestId("test-local-model").textContent).toBe(
      "Test again",
    );
  });

  it("the engine chip falls back to \"local\" when no engine is detected", async () => {
    defaultRoute({
      detect_engine_for_model: async () => null,
    });
    render(
      <LocalModelPicker
        path="/models/qwen3-coder.gguf"
        onChange={() => {}}
        testBaseUrl="http://127.0.0.1:8931/v1"
      />,
    );
    fireEvent.click(screen.getByTestId("test-local-model"));
    await screen.findByTestId("local-model-tested");
    expect(screen.getByTestId("local-model-badge").textContent).toBe("local");
  });

  it("a failed probe reports the verdict as an error without marking tested", async () => {
    defaultRoute({
      probe_model_endpoint: async () => ({
        interface: "openai-compat",
        healthy: false,
        detail: "connection refused",
        model_found: null,
        models: [],
      }),
    });
    render(
      <LocalModelPicker
        path="/models/qwen3-coder.gguf"
        onChange={() => {}}
        testBaseUrl="http://127.0.0.1:8931/v1"
      />,
    );
    fireEvent.click(screen.getByTestId("test-local-model"));
    const probe = await screen.findByTestId("local-model-probe");
    await waitFor(() => expect(probe.textContent).toContain("connection refused"));
    expect(probe.textContent).toContain("✗");
    expect(probe.className).toBe("error");
    expect(screen.queryByTestId("local-model-tested")).toBeNull();
    expect(screen.queryByTestId("local-model-badge")).toBeNull();
  });

  it("a healthy endpoint that does not offer the model stays untested", async () => {
    defaultRoute({
      probe_model_endpoint: async () => ({
        interface: "openai-compat",
        healthy: true,
        detail: "1 model",
        model_found: false,
        models: [{ id: "other-model", display_name: null }],
      }),
    });
    render(
      <LocalModelPicker
        path="/models/qwen3-coder.gguf"
        onChange={() => {}}
        testBaseUrl="http://127.0.0.1:8931/v1"
      />,
    );
    fireEvent.click(screen.getByTestId("test-local-model"));
    const probe = await screen.findByTestId("local-model-probe");
    await waitFor(() => expect(probe.textContent).toContain("not offered"));
    expect(screen.queryByTestId("local-model-tested")).toBeNull();
  });

  it("picking a different file clears the tested state", async () => {
    const { rerender } = render(
      <LocalModelPicker
        path="/models/qwen3-coder.gguf"
        onChange={() => {}}
        testBaseUrl="http://127.0.0.1:8931/v1"
      />,
    );
    fireEvent.click(screen.getByTestId("test-local-model"));
    await screen.findByTestId("local-model-tested");
    rerender(
      <LocalModelPicker
        path="/models/llama-3.2-1b.gguf"
        onChange={() => {}}
        testBaseUrl="http://127.0.0.1:8931/v1"
      />,
    );
    await waitFor(() =>
      expect(screen.queryByTestId("local-model-tested")).toBeNull(),
    );
    expect(screen.getByTestId("local-model-name").textContent).toContain(
      "llama-3.2-1b",
    );
    expect(screen.queryByTestId("local-model-probe")).toBeNull();
  });
});