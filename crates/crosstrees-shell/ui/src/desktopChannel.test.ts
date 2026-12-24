// @vitest-environment jsdom
// The plugin module is mocked so the delivery path can be asserted without
// a Tauri runtime; the invoke mock from testHelpers is not involved.
import { vi } from "vitest";

const { sendNotification, isPermissionGranted, requestPermission } = vi.hoisted(
  () => ({
    sendNotification: vi.fn<(opts: { title: string; body: string }) => void>(),
    isPermissionGranted: vi.fn<() => Promise<boolean>>(async () => true),
    requestPermission: vi.fn<() => Promise<"granted" | "denied">>(
      async () => "granted",
    ),
  }),
);

vi.mock("@tauri-apps/plugin-notification", () => ({
  isPermissionGranted,
  requestPermission,
  sendNotification,
}));

import { beforeEach, describe, expect, it } from "vitest";
import type { NotificationRow } from "./api";
import {
  DesktopChannel,
  desktopNotificationsEnabled,
  kindLabel,
  setDesktopNotificationsEnabled,
} from "./desktopChannel";

function row(id: number, kind = "clarification"): NotificationRow {
  return {
    id,
    kind,
    detail: `event ${id}`,
    work_order_id: 6,
    run_id: null,
    source_kind: "blocker",
    source_id: id,
    delivered: false,
  };
}

beforeEach(() => {
  localStorage.clear();
  sendNotification.mockClear();
  isPermissionGranted.mockClear();
  requestPermission.mockClear();
  isPermissionGranted.mockImplementation(async () => true);
  requestPermission.mockImplementation(async () => "granted");
});

describe("DesktopChannel", () => {
  it("baselines on the first check — no notification flood on startup", async () => {
    const channel = new DesktopChannel();
    const fresh = await channel.check([row(1), row(2)]);
    expect(fresh).toEqual([]);
    expect(sendNotification).not.toHaveBeenCalled();
  });

  it("delivers only events that appeared after the baseline", async () => {
    const channel = new DesktopChannel();
    await channel.check([row(1)]);
    const fresh = await channel.check([row(1), row(3, "review_gate")]);
    expect(fresh.map((i) => i.id)).toEqual([3]);
    expect(sendNotification).toHaveBeenCalledTimes(1);
    expect(sendNotification).toHaveBeenCalledWith({
      title: "Crosstrees — Review gate",
      body: "event 3",
    });
  });

  it("stays quiet when the feed shrinks (acknowledgements)", async () => {
    const channel = new DesktopChannel();
    await channel.check([row(1), row(2)]);
    const fresh = await channel.check([row(1)]);
    expect(fresh).toEqual([]);
    expect(sendNotification).not.toHaveBeenCalled();
  });

  it("respects the operator's desktop-notifications toggle", async () => {
    setDesktopNotificationsEnabled(false);
    expect(desktopNotificationsEnabled()).toBe(false);
    const channel = new DesktopChannel();
    await channel.check([row(1)]);
    const fresh = await channel.check([row(2)]);
    // The event is still surfaced in the app (returned fresh), just not pushed.
    expect(fresh.map((i) => i.id)).toEqual([2]);
    expect(sendNotification).not.toHaveBeenCalled();
    expect(isPermissionGranted).not.toHaveBeenCalled();
  });

  it("does not deliver when the operator denies permission", async () => {
    requestPermission.mockImplementation(async () => "denied");
    isPermissionGranted.mockImplementation(async () => false);
    const channel = new DesktopChannel();
    await channel.check([]);
    await channel.check([row(1)]);
    expect(requestPermission).toHaveBeenCalled();
    expect(sendNotification).not.toHaveBeenCalled();
  });

  it("degrades silently when the platform has no notification server", async () => {
    isPermissionGranted.mockImplementation(async () => {
      throw new Error("no dbus");
    });
    const channel = new DesktopChannel();
    await channel.check([]);
    const fresh = await channel.check([row(1)]);
    // check still reports the fresh event so the in-app surface is unaffected.
    expect(fresh.map((i) => i.id)).toEqual([1]);
  });
});

describe("kindLabel", () => {
  it("maps known kinds and passes unknown ones through", () => {
    expect(kindLabel("plan_approval")).toBe("Plan awaiting approval");
    expect(kindLabel("brand_new_kind")).toBe("brand_new_kind");
  });
});