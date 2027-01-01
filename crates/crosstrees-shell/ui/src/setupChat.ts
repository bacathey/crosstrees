// The setup conversation, shared across the wizard's chat steps (grilling,
// work-plan build-out). One conversation, one window: the grilling answers
// and the planning steering live in the same transcript, so moving between
// steps never loses the thread. The wizard resets it when a project setup
// begins (and on unmount) — conversations never bleed across projects.
import { useSyncExternalStore } from "react";

export interface SetupChatLine {
  role: "you" | "coordinator";
  text: string;
}

let lines: SetupChatLine[] = [];
const listeners = new Set<() => void>();

function emit() {
  for (const listener of listeners) listener();
}

/** Append a line to the shared transcript (immutable update). */
export function appendSetupChatLine(line: SetupChatLine) {
  lines = [...lines, line];
  emit();
}

/** Clear the transcript — called when a project setup starts and ends. */
export function resetSetupChat() {
  if (lines.length === 0) return;
  lines = [];
  emit();
}

/** Subscribe to the shared transcript. */
export function useSetupChat(): SetupChatLine[] {
  return useSyncExternalStore(
    (onStoreChange) => {
      listeners.add(onStoreChange);
      return () => listeners.delete(onStoreChange);
    },
    () => lines,
  );
}