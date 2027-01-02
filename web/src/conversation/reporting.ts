// Opening the report dialog for a message: the community screen says how, and
// the conversation asks for it.

import type { ChatMessage } from "../shared/protocol";

/// `what`: of a library's message, the words for it ("version 1.0", "item").
type Opens = (m: ChatMessage, name: string, what?: string) => void;

/// Opens the report dialog for a message; set by the community screen.
let openReport: Opens | null = null;

export function setOpenReport(opens: Opens) {
  openReport = opens;
}

/// Does nothing while none is set.
export function reportMessage(m: ChatMessage, name: string, what?: string) {
  openReport?.(m, name, what);
}
