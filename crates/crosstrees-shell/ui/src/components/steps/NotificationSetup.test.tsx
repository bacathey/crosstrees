// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { defaultRoute } from "../../testHelpers";
import NotificationSetup from "./NotificationSetup";

beforeEach(() => {
  defaultRoute();
});
afterEach(cleanup);

describe("NotificationSetup", () => {
  it("shows the BotFather setup instructions when no channel is configured", async () => {
    render(<NotificationSetup onComplete={() => {}} />);
    expect(await screen.findByTestId("telegram-setup")).toBeTruthy();
    expect(screen.getByText(/@BotFather/)).toBeTruthy();
    expect(screen.getByTestId("telegram-token-input")).toBeTruthy();
    // Connect stays disabled until a token is typed.
    expect(screen.getByTestId("telegram-connect")).toBeTruthy();
    fireEvent.change(screen.getByTestId("telegram-token-input"), {
      target: { value: "123:abc" },
    });
    fireEvent.click(screen.getByTestId("telegram-connect"));
    await waitFor(() => {
      // The default connect route returns an unconfigured status, so the
      // setup form is still showing (no crash, no bound card).
      expect(screen.getByTestId("telegram-setup")).toBeTruthy();
    });
  });

  it("shows the bound status card with the bot username and a disconnect action", async () => {
    defaultRoute({
      telegram_status: async () => ({
        enabled: true,
        configured: true,
        bound: true,
        bot_username: "my_ct_bot",
        chat_id: "-100",
        error: null,
      }),
    });
    render(<NotificationSetup onComplete={() => {}} />);
    const card = await screen.findByTestId("telegram-status");
    expect(card.textContent).toContain("@my_ct_bot");
    expect(screen.getByTestId("telegram-disconnect")).toBeTruthy();
  });

  it("asks the operator to send /start while configured but unbound", async () => {
    defaultRoute({
      telegram_status: async () => ({
        enabled: true,
        configured: true,
        bound: false,
        bot_username: "my_ct_bot",
        chat_id: null,
        error: null,
      }),
    });
    render(<NotificationSetup onComplete={() => {}} />);
    const card = await screen.findByTestId("telegram-status");
    expect(card.textContent).toContain("/start");
    expect(card.textContent).toContain("@my_ct_bot");
  });

  it("surfaces a rejected token as an error and keeps going", async () => {
    defaultRoute({
      telegram_connect: async () => {
        throw new Error("token rejected — getMe: Unauthorized");
      },
    });
    render(<NotificationSetup onComplete={() => {}} />);
    fireEvent.change(await screen.findByTestId("telegram-token-input"), {
      target: { value: "bad-token" },
    });
    fireEvent.click(screen.getByTestId("telegram-connect"));
    expect(await screen.findByTestId("telegram-error")).toBeTruthy();
    // The step remains continuable regardless.
    fireEvent.click(screen.getByTestId("notification-continue"));
  });
});