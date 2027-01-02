// What the engine is given for a change of a message: a reaction, an edit or
// a vote.

import type { Request } from "../shared/protocol";

export type ChangeRequest = Extract<Request, { op: "react" | "edit" | "vote" }>;

export function changeOf(request: ChangeRequest) {
  const named = { target: request.target, targetRef: request.targetRef };
  switch (request.op) {
    case "react": {
      const { emoji, custom, remove } = request;
      return { kind: "reaction", ...named, emoji, custom: custom ?? null, remove };
    }
    case "vote":
      return { kind: "vote", ...named, choices: request.choices };
    case "edit":
      return {
        kind: "edit",
        ...named,
        ...(request.title ? { title: request.title.trim() } : {}),
        tags: request.tags,
        text: request.text.trim(),
        emoji: request.emoji ?? [],
        previews: request.previews ?? [],
        library: request.library,
      };
  }
}
