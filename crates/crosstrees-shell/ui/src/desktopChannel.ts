// Desktop delivery channel for the notification log: the first delivery
// channel (ROADMAP backlog). New pending events fire an OS notification;
// events already pending at startup are the baseline (no spam on launch).
// The in-app bell remains the source of truth — this channel is additive,
// and any failure here (no notification server, denied permission) degrades
// silently because the bell still carries the feed.
import {
  isPermissionGranted,
  requestPermission,
  sendNotification,
} from "@tauri-apps/plugin-notification";
import type { NotificationRow } from "./api";

/** Human labels for notification kinds (shared by the bell and this channel). */
export const KIND_LABEL: Record<string, string> = {
  clarification: "Clarification needed",
  resource_wait: "Waiting on resource",
  review_gate: "Review gate",
  design_review: "Design review gate",
  dangerous_command: "Dangerous command blocked",
  dependency_wait: "Waiting on dependency",
  budget_halt: "Budget halted",
  failed_check: "Check failed",
  plan_approval: "Plan awaiting approval",
  policy_firewall: "Policy firewall block",
  command_approval: "Command approval",
};

export function kindLabel(kind: string): string {
  return KIND_LABEL[kind] ?? kind;
}

const PREF_KEY = "crosstrees.desktop-notifications";

/** Operator toggle for OS notifications; on by default (first-class feed). */
export function desktopNotificationsEnabled(): boolean {
  try {
    return localStorage.getItem(PREF_KEY) !== "off";
  } catch {
    return true;
  }
}

export function setDesktopNotificationsEnabled(enabled: boolean): void {
  try {
    localStorage.setItem(PREF_KEY, enabled ? "on" : "off");
  } catch {
    /* storage unavailable: the preference just doesn't persist */
  }
}

/**
 * Watches the pending feed and delivers newly-appeared events to the OS.
 * The first `check` call only establishes the baseline, so opening the app
 * never floods the desktop with stale events.
 */
export class DesktopChannel {
  private seen: Set<number> | null = null;

  /** Feed the current pending list; returns the events newly delivered. */
  async check(items: NotificationRow[]): Promise<NotificationRow[]> {
    if (this.seen === null) {
      this.seen = new Set(items.map((i) => i.id));
      return [];
    }
    const fresh = items.filter((i) => !this.seen!.has(i.id));
    if (fresh.length === 0) return [];
    for (const i of fresh) this.seen.add(i.id);
    // The in-app surface owns the return value; the OS push is additive.
    if (desktopNotificationsEnabled()) await this.deliver(fresh);
    return fresh;
  }

  private async deliver(fresh: NotificationRow[]): Promise<void> {
    try {
      if (!(await isPermissionGranted())) {
        const granted = await requestPermission();
        if (granted !== "granted") return;
      }
      for (const i of fresh) {
        sendNotification({
          title: `Crosstrees — ${kindLabel(i.kind)}`,
          body: i.detail,
        });
      }
    } catch {
      /* no notification server or plugin unavailable: the bell still shows it */
    }
  }
}