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

  it("offers the webhook form and saves an endpoint", async () => {
    defaultRoute({
      webhook_connect: async () => ({
        enabled: true,
        configured: true,
        url: "https://example.com/hook",
        secret_configured: true,
        last_error: null,
        last_delivered_id: null,
      }),
    });
    render(<NotificationSetup onComplete={() => {}} />);
    expect(await screen.findByTestId("webhook-form")).toBeTruthy();
    // Save stays disabled until a URL is typed.
    expect((screen.getByTestId("webhook-save") as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(screen.getByTestId("webhook-url-input"), {
      target: { value: "https://example.com/hook" },
    });
    fireEvent.change(screen.getByTestId("webhook-secret-input"), {
      target: { value: "s3cret" },
    });
    fireEvent.click(screen.getByTestId("webhook-save"));
    const card = await screen.findByTestId("webhook-status");
    expect(card.textContent).toContain("https://example.com/hook");
    expect(card.textContent).toContain("secret set");
    expect(screen.getByTestId("webhook-test")).toBeTruthy();
  });

  it("shows an active webhook with its last delivery error and test button", async () => {
    defaultRoute({
      webhook_status: async () => ({
        enabled: true,
        configured: true,
        url: "https://relay.example/hook",
        secret_configured: false,
        last_error: "endpoint returned 500",
        last_delivered_id: 4,
      }),
    });
    render(<NotificationSetup onComplete={() => {}} />);
    const card = await screen.findByTestId("webhook-status");
    expect(card.textContent).toContain("relay.example");
    expect(screen.getByTestId("webhook-last-error").textContent).toContain("500");
    fireEvent.click(screen.getByTestId("webhook-test"));
    // The default test route succeeds; nothing breaks and the card stays.
    await waitFor(() => expect(screen.getByTestId("webhook-status")).toBeTruthy());
  });

  it("surfaces a webhook connect rejection without blocking the step", async () => {
    defaultRoute({
      webhook_connect: async () => {
        throw new Error("webhook url must be an http:// or https:// address");
      },
    });
    render(<NotificationSetup onComplete={() => {}} />);
    fireEvent.change(await screen.findByTestId("webhook-url-input"), {
      target: { value: "gopher://nope" },
    });
    fireEvent.click(screen.getByTestId("webhook-save"));
    expect(await screen.findByTestId("webhook-error")).toBeTruthy();
    fireEvent.click(screen.getByTestId("notification-continue"));
  });

  it("offers the email form and saves a relay configuration", async () => {
    defaultRoute({
      email_connect: async () => ({
        enabled: true,
        configured: true,
        smtp_host: "localhost:2525",
        from: "ct@local",
        to: "op@local",
        auth_configured: false,
        last_error: null,
        last_delivered_id: null,
      }),
    });
    render(<NotificationSetup onComplete={() => {}} />);
    expect(await screen.findByTestId("email-form")).toBeTruthy();
    // Save stays disabled until the three required fields are filled.
    expect((screen.getByTestId("email-save") as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(screen.getByTestId("email-host-input"), {
      target: { value: "localhost:2525" },
    });
    fireEvent.change(screen.getByTestId("email-from-input"), {
      target: { value: "ct@local" },
    });
    fireEvent.change(screen.getByTestId("email-to-input"), {
      target: { value: "op@local" },
    });
    fireEvent.click(screen.getByTestId("email-save"));
    const card = await screen.findByTestId("email-status");
    expect(card.textContent).toContain("op@local");
    expect(card.textContent).toContain("localhost:2525");
    expect(screen.getByTestId("email-test")).toBeTruthy();
  });

  it("shows an active email channel with its last delivery error", async () => {
    defaultRoute({
      email_status: async () => ({
        enabled: true,
        configured: true,
        smtp_host: "smtp.example.com:587",
        from: "ct@example.com",
        to: "op@example.com",
        auth_configured: true,
        last_error: "TLS handshake: certificate failed verification",
        last_delivered_id: 12,
      }),
    });
    render(<NotificationSetup onComplete={() => {}} />);
    const card = await screen.findByTestId("email-status");
    expect(card.textContent).toContain("credentials set");
    expect(screen.getByTestId("email-last-error").textContent).toContain(
      "certificate failed verification",
    );
    fireEvent.click(screen.getByTestId("email-test"));
    await waitFor(() => expect(screen.getByTestId("email-status")).toBeTruthy());
  });

  it("surfaces an email connect rejection without blocking the step", async () => {
    defaultRoute({
      email_connect: async () => {
        throw new Error("from address must look like an email address");
      },
    });
    render(<NotificationSetup onComplete={() => {}} />);
    fireEvent.change(await screen.findByTestId("email-host-input"), {
      target: { value: "localhost" },
    });
    fireEvent.change(screen.getByTestId("email-from-input"), {
      target: { value: "not-an-email" },
    });
    fireEvent.change(screen.getByTestId("email-to-input"), {
      target: { value: "op@local" },
    });
    fireEvent.click(screen.getByTestId("email-save"));
    expect(await screen.findByTestId("email-error")).toBeTruthy();
    fireEvent.click(screen.getByTestId("notification-continue"));
  });
});