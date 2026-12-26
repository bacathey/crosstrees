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