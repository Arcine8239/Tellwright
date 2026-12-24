# Contributing

Thanks for helping. Build steps are in [README.md](README.md).

## Where things are

| Folder | What |
|---|---|
| `app/core` | The Windows app (Rust, Tauri): windows, hotkeys, storage, meetings, the agent's host |
| `app/ai` | Speech, the writing and summary models, prompts, model download scripts |
| `app/ai/agent` | The agent sidecar (TypeScript) |
| `app/ui` | The interface (React) |

## Rules

- **Tests first.** Add a failing test, then the change. Never skip, weaken or delete a failing test to get a pass.
- **Nothing reaches another app, or leaves the PC, without the user's yes.** A change to approvals, keys, redirects or
  what is sent to a model needs a test that fails without it.
- **No real keys and no paid services in tests.** Use a local stand-in server.
- **No personal data** in code, tests, fixtures or docs: invented names, synthetic audio.
- **Design:** follow [DESIGN.md](DESIGN.md). No raw colours outside `tokens.css`. Sentence case. Keyboard paths,
  contrast, forced colours and reduced motion stay working.
- **Plain English** in anything a user reads.
- **Team notes in comments:** comments with d-numbers or review ids point to the project's internal decision log,
  which isn't part of this copy; the comment itself says what matters.

## Checks before a pull request

```powershell
cargo fmt --all --check
```

```powershell
cargo clippy --workspace --all-targets -- -D warnings
```

```powershell
cargo test --workspace
```

```powershell
npm --prefix app/ui test
```

```powershell
npm --prefix app/ai/agent test
```

Some tests open real windows and need a free desktop; they print "skipped" and why when they cannot run. Say in your pull
request what you ran and what you did not.
