// What the app says when a server didn't do what was asked: the server's
// own sentence where it sent one, else what happened and what to do next.

/// The sentence in `body`, a server's answer, or null: something before the
/// server (its proxy, say) may have answered instead.
function sentence(body: string): string | null {
  try {
    const { message } = JSON.parse(body) as { message?: unknown };
    return typeof message === "string" && message ? message : null;
  } catch {
    return null;
  }
}

/// For an answer without a sentence from `who` ("Your server", a domain).
/// Its status says nothing to people, so it goes to the console.
export function noAnswer(who: string, status: number, next = "Try again in a moment."): string {
  console.warn(`comvoip: ${who} answered ${status}`);
  return `${who} can't be reached right now. ${next}`;
}

export function refusalIn(body: string, who: string, status: number, next?: string): string {
  return sentence(body) ?? noAnswer(who, status, next);
}

export async function refusalOf(response: Response, who: string, next?: string): Promise<string> {
  return refusalIn(await response.text().catch(() => ""), who, response.status, next);
}
