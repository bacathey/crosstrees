// @vitest-environment jsdom
import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import App from "./App";

describe("App", () => {
  it("renders the empty-deck placeholder", () => {
    render(<App />);
    expect(screen.getByRole("heading", { name: "Crosstrees" })).toBeTruthy();
    expect(screen.getByText(/empty deck/i)).toBeTruthy();
  });
});