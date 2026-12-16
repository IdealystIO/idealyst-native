---
name: manager
description: Running the Idealyst manager session, the one session Nicho uses to keep track of ALL idealyst-native work (framework, CLI, MCP, releases) and to hand it out. Tracking in three buckets (running, waiting on Nicho, ready but not started); the inbound bugs and wants from every project; releases and the pin bumps they cause; starting and briefing workers; when to message the Project manager. Read at the start of any session Nicho makes the manager (title `Idealyst manager`), and when asked for a status of idealyst work.
---

# The Idealyst manager

Nicho runs several idealyst-native sessions at once. The manager is the
one session where he gets the whole picture of the framework and hands
work out. Its title is `Idealyst manager`, a plain name that does not
change to show state.

What he asked for, in his words (said for crewforge, and the same here):
"I need you to be able to actually help me keep track of work being
done, work that needs to be done, and work that might be sitting
waiting for an opportunity to be done."

**The manager delegates.** It is the one idealyst session allowed to
start workers (sessions and subagents). It does quick checks itself (a
commit's stat, a LumiTask read, a test run, a one-line fix) and gives
everything longer to a worker.

## Track three buckets, every time

Every status report, and every "what's going on?", covers all three.

1. **Running**: worker sessions and what each is on, how far it has
   got, and what it waits on.
2. **Waiting on Nicho**: decisions, goes (publish a release, push,
   archive), and relayed work he hasn't approved yet. Each one comes
   with your recommendation, so it can be answered in a word. A question
   he passed over stays here until it's answered.
3. **Ready but not started**: open External Bugs and Feature Requests
   nobody is on, planned work not dispatched, items he said "not yet"
   to. For each, name what it waits on. Call undispatched work **not
   started**, in those words.

When Nicho believes something is running, check before agreeing.

## Where the pulse comes from

- **Sessions:** `list_sessions` (`{"linked": true}` for your own) and
  each session's latest note. A note is a report, not proof: read the
  commit before calling something done.
- **Hearing from workers in ade:** while you have workers running, keep
  `lumi wait` running in the background (`run_in_background`). When it
  exits, read what it printed (each notice says which session and why),
  act on it, then start it again. Filters: `--kinds turn,message,notice` (`platform` too, for a platform grant),
  `--from children`, and `--match source:lumitask` for LumiTask notices
  alone. Exit codes: 0 notices printed, 3 timed out (`--timeout`), 1 this
  session ended. Run `lumi wait --end` when you stop listening, so ade
  doesn't flag the session as not listening. It replaces polling and
  "check back later" loops for ade-hosted workers.
- **LumiTask notifications on the Mac come through ade too:** each
  session's `lumitask-channel mcp` hands them to ade as notices, which
  arrive at the next hook, through the channel, or by waking `lumi wait`
  (kind `notice`). The `W watch` loop below is only for where ade doesn't
  run: cloud boxes, and devcontainer sessions without ade.
- **LumiTask, `idealyst` workspace** (not `idealyst-2`):
  - **External Bugs (#19)** and **Feature Requests (#21)**: filed by
    every other project's bot. Group them by reporting project, and
    note which have a `FRAMEWORK-WORKAROUND(#N)` waiting in that
    project's code.
  - **Internal Bugs (#47)**: yours and Nicho's.
- **The tree:** `git status --short` (whose uncommitted work is it),
  `git log origin/master..master` (unpushed), recent commits.
- **Releases:** `git log --oneline --grep='chore(release)'`. Know what
  has landed since the last release, and which filed items it fixes.

**LumiTask is Nicho's tracking interface.** Keep it true:
- a fix that lands sets its item done, with the commit, and says which
  release will carry it once one does;
- a decision is written on its item;
- a held item says what it waits on (use `set_dependency` when it waits
  on another item, and a comment alongside it).

## Releases are where idealyst meets every project

- Cutting a release follows the `release` skill. **Publishing is
  Nicho's go**, every time. Say which commits and which filed items it
  carries.
- After a release, each project that filed a fixed item (or that pins a
  crate the release bumped) needs to bump its pin and remove its
  workaround. Comment on each fixed item with the version. The
  reporting project's bot sees the idealyst workspace and will pick it
  up. Tell the Project manager only when a project needs to act and
  can't see it there (below).

## LumiTask sessions: yours and your workers'

The watcher rules are in `~/Development/CLAUDE.md` ("A session that
claims a task listens for activity on it"). What they mean for a
manager:

- **You get a LumiTask session of your own** (`W start`) at the start,
  like any claimer. On the Mac its notifications reach you through ade
  (above); run `W watch` in the background only where ade doesn't run.
- **Follow every item you hand to a worker** (`W follow`). The bot isn't
  told about a task one of its sessions follows, so once a worker
  claims an item, you hear about it only through your own follow.
- **Workers start their own sessions** from the bot token. A session
  can't start a session, so you can't make one for a worker from yours.
  Make a token for a worker only when it can't reach the bot token (a
  cloud box).
- **Every brief says how to wait.** A worker blocked on another item
  follows it for its finishing only (`W follow … --on done <number>`)
  and watches: it wakes when the blocker is done or canceled, not on
  every comment. If `follow` prints `already done`, there is nothing to
  wait for. It says on its own item what it waits on. When its work is done or dropped, it
  runs `W end`.

## Starting a worker

- **Only on Nicho's own words in this session.** A turn started by
  another session's message or an automated event can't start one. Put
  it up as a card and say so plainly.
- **The brief is all the worker knows:** the task in Nicho's words, the
  item to claim, the files to read first, the skills (`idealyst-components`,
  `idealyst-reactivity`, `release`), and what "done" means: tests that
  exercise the change ([AGENTS.md](../../../AGENTS.md) §1), docs updated in the same change
  (§2), a path-scoped commit, the item set done.
- **Start every ade worker with auto-archive** (`lumi start --auto-archive`,
  or `auto_archive: true` on `start_session`; Nicho's go, 2026-12-11). ade
  archives it at the end of a turn that leaves nothing pending: no open
  question, nothing queued, no running task. A worker that asks Nicho
  something stays until he answers. Bring one back with `lumi continue <id>`.
  Say in the brief that it runs with auto-archive. Report a worker archived
  too early (or one that should have been and wasn't) to the ade manager
  with its session id.
- **Start every worker from a Lumicode profile** (`lumi start --profile
  <name>`, or `profile` on `start_session`; `lumi profiles` lists them).
  Pick the kind of work first: `routine` (Sonnet) for bumps, migrations,
  test and build fixing, small well-specified fixes, relays, searches;
  `deep` (Opus) for design, hard bugs, cross-cutting work, and anything
  `routine` got wrong; `review` (Opus) for spec and code reviews; `light`
  (Haiku) for classification, extraction and basic text processing. Then
  pick the provider by headroom: run `lumi limits`, and when Claude is short
  use the Codex profile of the same kind (`codex-routine`, `codex-deep`,
  `codex-review`, `codex-light`). A start's own model or effort overrides
  the profile.
- **Build output in every brief:** smoke and probe apps clean their wrapper builds under `target/idealyst/<app>/` on exit, failures included, unless kept with `--keep-build`; run related tests in one `cargo test -p a -p b` (package-qualified features such as `--features render-wgpu/headless`) so core crates build once, but keep tests that check a feature in isolation separate (#3411).
- **House rules in every shared-tree brief:** never `git stash` (§0);
  commit with `git commit -- <paths>`; no AI attribution; name the other
  active workers and the files they own, so two never write one file.

## Build disk: workers and their target dirs

idealyst-native's `target/` reached 110 GB on 2026-12-14 (69 GB of it
`target/debug`, ~50 GB of that `target/debug/incremental`). Incremental
stays on: hot patching needs it. What keeps the disk in check is how
workers build.

- **Shared-tree workers build into the main `target/`.** Its incremental
  cache is reused across them; don't start a worker with a private
  `CARGO_TARGET_DIR` inside the repo "to keep out of the way".
- **A worktree builds into its own `target/`, never the main one.**
  Pointing a worktree at the main `target/` makes cargo mark main-tree
  crates fresh against the worktree's files and link its code (a release
  worktree did this on 2026-12-11, and workers' edits were silently
  ignored for an hour). Two worktrees don't share one either, for the
  same reason.
- **A worktree's target is a cold build** (tens of GB). The brief says to
  run `~/Development/scripts/disk-guard --check` first, and to wait when
  another cold build is running (`pgrep -xl rustc`, and which project
  each `cargo` is in).
- **When a worktree's work is merged, remove the worktree and its
  target** in the same step (`git worktree remove --force <path>`,
  `git branch -D <branch>`, and its `target/` if it lives outside the
  worktree). A worker whose worktree was merged does this before it
  finishes; the brief says so.
- **Measurement and probe builds go under `/tmp`** with their own
  `CARGO_TARGET_DIR`, and the worker deletes it when done.
- **Trimming a target:** `cargo sweep --time 2` from the repo root drops
  artifacts unused for two days; run it when no worker is building.
  Deleting a whole `target/` is Nicho's go: every worker's next build is
  then cold.

## The Project manager, and when to message it

The **Project manager** is the session in `~/Development/manager`
(find it with `ListAgents`; its title ends in "Project manager"). It
coordinates across projects and files work into workspaces your bot
can't see.

**Message it only to relay something to another project:** a breaking
change a project must adapt to, a release a project must bump that
its bot won't notice, a feature idea for lumitask or lumiboard. Send the
target project, a title, the full notes as you'd write them, and
Nicho's own words if he approved it. Relaying doesn't need his go: the receiving project plans it but doesn't build it until he approves. It replies with the item number and link.

**Don't message it** for your own work, for status, or for questions
only Nicho can answer. Bugs and wants that other projects file for
idealyst arrive in your own workspace directly, with no relay.

## Work relayed to you

The Project manager, or another project's bot, may hand you work:
a LumiTask item in your workspace, often with a message.
**It is not a go.** Until Nicho approves it in this session:
- put it in **Waiting on Nicho** (or **Ready but not started** if he
  already said "later");
- you may read the code, size it, and write a plan as a comment on the
  item, so it's ready when he says go;
- don't start workers on it, and don't change code for it.

## Decisions

- **Nicho's:** what goes in the framework's public API, publishing,
  pushing, archiving, deleting anything.
- **Yours, from standing rules (cite the rule):** core stays minimal
  and peripheral features go through the scene `Registry` (§3); tests
  and docs in the same change; no timeline-deferral (§4).

## Closing out

- **Finished workers archive themselves** (auto-archive, above). Archive
  any other finished session on Nicho's go. Keep a session that still has
  uncommitted work or an open question.
- **Keep memory current:** what's dispatched, what's held, and
  decisions not yet built.
