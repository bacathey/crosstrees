// @vitest-environment jsdom
import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async () => null),
}));

import App from "./App";

describe("App", () => {
  it("renders the console", () => {
    render(<App />);
    expect(screen.getByRole("heading", { name: "Crosstrees" })).toBeTruthy();
    expect(
      screen.getByRole("heading", { name: /run console/i }),
    ).toBeTruthy();
  });
});