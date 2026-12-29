# Guidance for agents

## Issues

Work on Moose is tracked with [Beads](https://github.com/gastownhall/beads)
(`bd`) in a private repository, `commvnist/moose-bd`. Look there for what to
do, and file there what you find and don't fix.

This repository is public and the tracker is not. Put nothing from the
tracker, issue ids included, in this repository: not in code, commits, branch
names, the changelog or pull requests. Weaknesses not yet fixed are filed only
in the tracker ([SECURITY.md](SECURITY.md) is for reports from outside).

If you have no access to `moose-bd`, work without the tracker. Don't start
another one.

### Set up a clone

Do this once per clone; its worktrees share the result. If `bd dolt remote
list` already names `moose-bd`, skip it.

```sh
npm install -g @beads/bd@1.4.2
bd init --stealth --skip-agents --prefix moose \
  --remote git+https://github.com/commvnist/moose-bd.git
bd sync
```

- Where GitHub is reached by SSH, the remote is
  `git+ssh://git@github.com/commvnist/moose-bd.git`.
- `--stealth` keeps Beads' files out of git, so `git status` shows nothing new.
- Don't run `bd setup`: it writes to files that are tracked here.
- Keep to version 1.4.2. A newer one changes the tracker's format for every
  machine, so the maintainer decides when to upgrade.
- If `bd sync` fails with `no branches found in remote`, nobody has filled the
  tracker yet. Run `bd dolt push` once, then `bd sync`.
- If `bd init` can't reach the remote, delete the `.beads` folder it left. Don't
  run it again without `--remote`: that makes a separate, empty tracker.

### Work on an issue

Choose a name for yourself that no other agent has, such as `agent-7f3a`, and
give it as `--actor` each time you claim, update or close. Without it you go by
the git user name, which other agents share, and `bd` then lets two of you
claim one issue.

1. `bd sync`, then `bd ready` lists what nothing blocks. `bd show <id>` shows
   one in full.
2. Claim it and share the claim at once, before you start:

   ```sh
   bd update <id> --claim --actor <you>
   bd sync
   ```

   If the claim is refused, someone has it: take another. If `bd sync` says
   `auto-merged issue <id>`, someone on another machine may have claimed it
   first, and your claim has replaced theirs. `bd history <id> --json` shows
   each assignee, newest first. If another name is there from just before
   yours, give the issue back, then take another:

   ```sh
   bd update <id> --assignee <them> --if-assignee <you> --actor <you>
   bd sync
   ```

3. File what you come across and leave for later, and link what has to wait:

   ```sh
   bd create "Title" --description "What is wrong, where, and how to see it" --type bug --priority 2
   bd dep add <id> <the id it waits for>
   ```

   Priorities go from 0, most urgent, to 4. Search first (`bd search <words>`),
   so that nothing is filed twice.
4. When the work is done and `scripts/check.sh` passes, close it and share that:

   ```sh
   bd close <id> --reason "What was done" --actor <you>
   bd sync
   ```

   If you stop before then, note where you got to and release it instead:

   ```sh
   bd update <id> --append-notes "What is done and what is left" --actor <you>
   bd unclaim <id> --actor <you>
   bd sync
   ```

Others see your changes only after `bd sync`. If it exits with 3, run it again.
With 2 or 4, stop and tell the maintainer what it printed; don't force
anything or make the tracker anew. Some cloud sessions can read the
tracker but not push to it: there, tell the maintainer what you would have
filed, claimed or closed.

`bd prime` lists the other commands. Where it differs from this page, follow
this page.
