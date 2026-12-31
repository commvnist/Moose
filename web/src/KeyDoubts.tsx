// Two sources that name different keys for one person (keyChecks.ts): what is
// said of it, what can be done, and the friend link, which settles it from the
// start.

import { type ReactNode, useCallback, useEffect, useState } from "react";
import { Setting } from "./ui/Setting";
import { APP } from "./shared/name";
import { useNotice } from "./notices";
import type { HomeScreen, ShownDoubt } from "./shared/protocol";
import { client } from "./session";
import { useStrict } from "./Stricter";
import { CopyButton, useCopy } from "./ui/Copy";
import { Dialog } from "./ui/Dialog";
import { FormEnd } from "./ui/FormEnd";
import { Notice, orSay, wordsOf } from "./ui/Notice";

const homeOf = (address: string) => address.slice(address.lastIndexOf("@") + 1);
const DAY_MS = 24 * 3600 * 1000;

/// Whose word each of the two numbers of `doubt` is, by whom they name.
function sources({ address, name, from, friend }: ShownDoubt): { held: string; seen: string } {
  const own = friend ? `your friend ${name}` : name;
  switch (from.kind) {
    case "home":
      return { held: `The key you know ${own} by`, seen: `What ${homeOf(address)} gives now` };
    case "place":
      return { held: `The key you know ${own} by`, seen: `What someone called ${from.name} in ${from.placeName} shows` };
  }
}

/// That nothing was changed comes first, then what was seen and what to do.
function wordsFor({ address, name, from, friend }: ShownDoubt): string {
  const same = friend ? `Your friend ${name} is still the one you added` : `The ${name} you know is still the same`;
  const other =
    from.kind === "home"
      ? `${homeOf(address)} now gives another key for ${address}`
      : `someone called ${from.name} in ${from.placeName} says they are ${address}, with another key`;
  return `${same}, and nothing was changed. But ${other}: someone may be posing as ${name}. To find out, press Verify and compare numbers with ${name} on a call.`;
}

/// Puts a notice for each such person into the queue.
export function KeyDoubtNotices({ home }: { home: HomeScreen | null }) {
  return home?.keyDoubts?.map((doubt) => <KeyDoubtNotice key={doubt.address} doubt={doubt} />) ?? null;
}

function KeyDoubtNotice({ doubt }: { doubt: ShownDoubt }) {
  useNotice({
    id: `key-doubt:${doubt.address}`,
    level: "ask",
    name: `Two keys for ${doubt.name}`,
    text: wordsFor(doubt),
    actions: [{ label: "Verify…", dialog: (close) => <KeyDoubtDialog doubt={doubt} onClose={close} /> }],
    later: () => DAY_MS,
  });
  return null;
}

type Answer = "held" | "seen" | "unknown";

/// Both safety numbers and whose word each is, then what to do by which of
/// them the person themselves reads out.
function KeyDoubtDialog({ doubt, onClose }: { doubt: ShownDoubt; onClose: () => void }) {
  const { address, name, friend, from } = doubt;
  const { held, seen } = doubt;
  const [numbers, setNumbers] = useState<{ held: string; seen: string } | null>(null);
  const [answer, setAnswer] = useState<Answer | null>(null);
  const [home, setHome] = useState<"held" | "seen" | "other" | "away" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    client.request<typeof numbers>({ op: "keyDoubtNumbers", address, held, seen }).then(setNumbers, (e: unknown) => setError(wordsOf(e)));
  }, [address, held, seen]);
  useEffect(() => {
    if (answer !== "seen" || !friend) return;
    client.request<typeof home>({ op: "keyDoubtHome", address, held, seen }).then(setHome, (e: unknown) => setError(wordsOf(e)));
  }, [answer, friend, address, held, seen]);
  const done = () => {
    orSay(client.request({ op: "keyDoubtDone", address, held, seen }));
    onClose();
  };
  async function anew(friend: string) {
    setBusy(true);
    setError(null);
    try {
      await client.request({ op: "addFriend", address, identity: seen, anyway: true });
      await client.request({ op: "removeFriend", identity: friend });
      done();
    } catch (e) {
      setError(wordsOf(e));
      setBusy(false);
    }
  }
  const whose = sources(doubt);
  const next = answer && (
    <div role="status" className="stack">
      {answer === "held" && (
        <p>
          You have the right key, and what you write to {name} is safe.{" "}
          {from.kind === "home"
            ? `${homeOf(address)} isn't telling the truth about them. Tell ${name}.`
            : `The one called ${from.name} in ${from.placeName} isn't ${name}. Tell whoever runs it, and don't trust what they write.`}
        </p>
      )}
      {answer === "seen" && !friend && (
        <p>
          {from.kind === "home" ? `${homeOf(address)} gives the right key` : `The one in ${from.placeName} is ${name}`}. The one you knew isn't
          them: write nothing there.
        </p>
      )}
      {answer === "seen" && friend && (
        <>
          <p>
            Your friend entry isn't {name}: someone else may read what you write there.{" "}
            {home === "seen"
              ? "Add them again with the right key, and the wrong one goes."
              : home === null
                ? "Looking whether you can add them again…"
                : home === "away"
                  ? `${homeOf(address)} doesn't answer now, so they can't be added again yet. Until then, write nothing there.`
                  : `${homeOf(address)} still gives the wrong key, so they can't be added again there. Write nothing there, and tell ${name}: they may need another server.`}
          </p>
          {home === "seen" && (
            <button type="button" className="primary" disabled={busy} onClick={() => void anew(friend)}>
              Add {name} again
            </button>
          )}
        </>
      )}
      {answer === "unknown" && (
        <p>
          Then neither is sure yet. Write {name} nothing that only they should read, until you could ask them.
          If neither number is theirs, both are someone else's. "Later" keeps this for tomorrow.
        </p>
      )}
    </div>
  );
  return (
    <Dialog title={`Which one is ${name}?`} onClose={onClose}>
      <div className="stack verify">
        <p>
          Ask {name} in person or on a call, not in a message: they open your card in {APP}, choose Verify, and read you the number they see.
          One of these is theirs.
        </p>
        {numbers ? (
          (["held", "seen"] as const).map((which) => (
            <div key={which} className="setting">
              <span>
                <strong>{whose[which]}</strong>
                <span className="safety-number">{numbers[which]}</span>
              </span>
              <button type="button" className={answer === which ? "chosen" : undefined} aria-pressed={answer === which} onClick={() => setAnswer(which)}>
                It's this one
              </button>
            </div>
          ))
        ) : (
          !error && <p className="muted">Loading…</p>
        )}
        <button type="button" className="link" onClick={() => setAnswer("unknown")}>
          I can't ask them, or it's neither
        </button>
        {next}
        {error && <Notice kind="error">{error}</Notice>}
        <FormEnd action="Done" onAction={done} onCancel={onClose} cancel="Later" disabled={!answer || answer === "unknown"} quiet={answer === "seen" && !!friend} />
      </div>
    </Dialog>
  );
}

type Asked = Extract<Parameters<typeof client.request>[0], { op: "addFriend" | "answerRequest" }>;

/// Sends a friend request or accepts one, and asks first where the answer for
/// their address goes against what is known here. Resolves false where the
/// person thought better of it.
export function useBefriend(): { befriend: (request: Asked) => Promise<boolean>; asking: ReactNode } {
  const [asking, setAsking] = useState<{ words: string; answer: (anyway: boolean) => void } | null>(null);
  const befriend = useCallback(async (request: Asked) => {
    try {
      await client.request(request);
      return true;
    } catch (e) {
      const { code, identity } = e as { code?: string; identity?: string };
      if (code !== "KEYS_DIFFER") throw e;
      const anyway = await new Promise<boolean>((answer) => setAsking({ words: wordsOf(e), answer }));
      setAsking(null);
      // For the key it was said of, and no other.
      if (anyway) await client.request({ ...request, ...(request.op === "addFriend" && { identity }), anyway: true });
      return anyway;
    }
  }, []);
  return {
    befriend,
    asking: asking && (
      <Dialog title="This may be someone else" onClose={() => asking.answer(false)}>
        <div className="stack">
          <p>{asking.words}</p>
          <FormEnd action="Add anyway" danger onAction={() => asking.answer(true)} onCancel={() => asking.answer(false)} />
        </div>
      </Dialog>
    ),
  };
}

/// The link others add this account by, under Friends.
export function YourFriendLink() {
  const [link, setLink] = useState("");
  useEffect(() => {
    client.request<string>({ op: "friendLink" }).then(setLink, () => undefined);
  }, []);
  const copying = useCopy(link, "link");
  const noStrangers = useStrict("noStrangers");
  if (!link) return null;
  return (
    <section aria-label="Your friend link">
      <Setting name="Your friend link" about="Whoever adds you by it gets you and nobody posing as you, as long as nobody changed the link on its way. Send it another way, such as by text or email.">
        <CopyButton copying={copying} label="Copy" />
      </Setting>
      {noStrangers && (
        <p className="fine">
          You take no friend requests from strangers, so you aren't told when someone adds you by it. Ask for their address and add
          them too: then you're friends.
        </p>
      )}
      {copying.failure && <input readOnly value={link} aria-label="Your friend link" onFocus={(e) => e.target.select()} />}
      {copying.failure}
    </section>
  );
}

/// The friend link the app was opened with, until it is sent: the field that
/// adds friends starts with it, and nothing goes out before the person says so.
export const openedLink: { text: string | null } = { text: null };

/// For someone who opened a friend link where they aren't signed in: whose it
/// is, and the way to use it in their own Moose, wherever that is.
export function FriendLinkHere({ link, address }: { link: string; address: string }) {
  const copying = useCopy(link, "link");
  return (
    <>
      <h1>Add {address} as a friend</h1>
      <p className="muted">
        Copy this link, then paste it in your own {APP} under Friends. It works there whichever server you are on.
      </p>
      <input readOnly value={link} aria-label="Friend link" onFocus={(e) => e.target.select()} />
      <CopyButton copying={copying} label="Copy the link" className="primary" />
      {copying.failure}
    </>
  );
}
