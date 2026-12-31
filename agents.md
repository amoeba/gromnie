# Agent Instructions

This file contains instructions for AI agents working in the gromnie repository.

## Pre-commit checks

This repository uses [prek](https://github.com/j178/prek) (a fast Git hook
manager) to automatically run `cargo fmt` and `cargo clippy` — plus a few
zero-setup hygiene hooks — on every commit. The configuration lives in
[`.pre-commit-config.yaml`](.pre-commit-config.yaml).

If you haven't installed prek yet:

```bash
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/j178/prek/releases/latest/download/prek-installer.sh | sh
```

Then install the hooks (one-time setup):

```bash
prek install
```

The hooks will now run automatically on every `git commit`. To run them
manually on all files:

```bash
prek run --all-files
```

If a hook modifies files (e.g. `cargo fmt`, `end-of-file-fixer`), re-stage
the changes and commit again:

```bash
git add -u && git commit --amend --no-edit
```

### Before a pull request merges

CI doesn't run on pull requests, only on main after the merge. So
run the tests that the change touches yourself, or all of them with `scripts/test.sh`.
The hooks and tests don't build for wasm32, which this does:

```bash
cargo build -p gromnie-web --target wasm32-unknown-unknown
cargo check -p gromnie-server-worker --target wasm32-unknown-unknown
```

### Manual fallback

If prek is unavailable, run the checks manually:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
```

If either fails, fix the issues and re-run until both pass:

```bash
cargo fmt          # auto-format
cargo clippy --workspace --all-targets --all-features --fix --allow-dirty
```

### Tests

The hooks don't run any tests. Before you merge or tag, run the ones that CI
runs:

```bash
scripts/test.sh
```

It covers the whole workspace, not only the crates that you changed. On a Mac
it's the same check as the macOS workflow, which GitHub often has no runner for.

## Development approach

Follow BDD dual-loop TDD. Every feature increment starts from a failing
integration test and is driven inward through unit-level red-green-refactor
cycles.

### Outer loop (integration)

1. **Red (integration)** — Write one integration/acceptance test that describes
   the next observable behavior from the outside in. Run it. Confirm it fails
   for the reason you expect. Do not proceed until the failure message matches
   your intent.
2. **Inner loop (unit)** — repeat until the integration test can pass:
   - **Red** — Write the smallest unit test that expresses the next missing
     piece of implementation the integration test needs.
   - **Green** — Write the minimum production code to make that unit test pass.
     Run it in isolation and confirm. No speculative code.
   - **Refactor** — Clean up the code you just wrote (duplication, naming,
     structure) while all unit tests stay green. Only touch code covered by
     passing tests.
3. **Green (integration)** — When enough unit-level pieces exist, re-run the
   integration test. If it still fails, diagnose which piece is missing and
   drop back into the inner loop. Do not add code without a failing test
   driving it.
4. **Refactor (integration)** — With the integration test green, refactor
   across module boundaries if needed. All tests — unit and integration — must
   stay green.
5. **Repeat** from step 1 with the next slice of behavior until the task is
   complete.

### Discipline rules

- Never skip the red step. If you cannot articulate why a test fails, you do
  not yet understand the requirement.
- One logical change per cycle. If you are changing more than one behavior at a
  time, split it.
- While you work, also for commits along the way, run only the tests that your
  change needs. Run the full suite once, before finishing the PR.
- If a refactor breaks a test, revert the refactor — do not fix forward.
- Treat a surprise failure (wrong message, wrong location) as information:
  re-read it, adjust your understanding, then proceed.

## Protocol values

- Use asheron-rs's enums and flags for opcodes, message types, error codes and
  other protocol values, not numbers: `ChatFragmentType::Emote`, not `0x0C`.
- If asheron-rs has no name for a value, define one constant and say in a comment
  where the value comes from, such as an ACE file or a packet capture.
- Never guess a value. If you can't find a source for it, ask.
- Test the value itself, not only the text or event that comes with it.
- Never add a decoder to gromnie to work around a message that asheron-rs can't
  read. Fix the layout in
  [ACClientLib/ACProtocol](https://github.com/ACClientLib/ACProtocol), or the generator or
  readers in [amoeba/asheron-rs](https://github.com/amoeba/asheron-rs), and depend
  on that commit until it's released.

## gromnie-server scope

gromnie-server deliberately supports only part of the game. Before you plan,
propose or build server work, check:

- [`docs/server/mechanics.md`](docs/server/mechanics.md): which game mechanics
  are in, undecided or out.
- [`docs/server/protocol.md`](docs/server/protocol.md): which protocol messages
  belong to each mechanic, and which are supported. Search it by message name.

Rules:

- **In:** go ahead.
- **Later:** planned, but don't start it until the maintainer says so.
- **Undecided or not listed:** ask the maintainer before you start.
- **Out:** don't build it, stub it or suggest it as a next step.
- Only the maintainer changes a mechanic's status.
- When you add support for a message or mechanic, update both files in the same
  pull request.
- When retail captures show something that ACE does differently, add it to
  [`docs/server/ace-differences.md`](docs/server/ace-differences.md).
- When you build only part of something, such as two kinds of an item that had six, add it to
  [`docs/server/left-out.md`](docs/server/left-out.md) in the same pull request: what's missing, the
  real reason, and what adding it would take. When you fill such a gap, remove or shorten its entry.
- Build limits exactly as in retail, such as waiting times, quest flags and chances. Never shorten or
  switch one off to make testing easier, and don't add a test mode for it. Give the operator a way
  around it instead, on the server's command line like `give-item`, such as resetting a character's
  quest flag. Players and moderators can't use it. Automated tests set the clock, the chance or the
  stored state themselves, and also test the real limit. One exception is older than this
  rule: some monsters come back after a minute, see
  [`docs/server/mechanics.md`](docs/server/mechanics.md). Leave that until the maintainer changes it.

This applies only to the `gromnie-server*` crates, not to the clients.

### Trying it in the real client

You can run the real game client against the server, and see and control it from
the command line. Do this when a change affects what players see. See
[`docs/server/real-client.md`](docs/server/real-client.md).

## Crate-specific notes

- **gromnie-web** — see [`crates/gromnie-web/agents.md`](crates/gromnie-web/agents.md) for WASM build and browser testing instructions.
