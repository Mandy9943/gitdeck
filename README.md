# GitDeck

Ultra-lightweight native Rust desktop application (`eframe` / `egui` + `glow`) for reviewing multi-repository Git changes, commit history graphs, side-by-side diffs, and quick edits across projects—especially when working inside a non-git parent directory containing multiple child repositories.

## Features

- **Multi-Repo Discovery**: Open any parent folder (even without a root `.git`) and automatically detect all child Git repositories and worktrees while skipping `node_modules`, `target`, `dist`, `.next`, `.venv`, etc.
- **Selective Visibility**: Enable/disable individual repositories per workspace, filter `All / Changed`, and persist preferences to `~/.config/gitdeck/state.json`.
- **Source Control Operations**: Stage, unstage, stage/unstage all, discard (with confirmation modal), commit (`Ctrl+Enter`), switch/create branches, fetch, pull, and push (`-u origin` automatically if no upstream exists). Uses your system `git` binary so SSH keys, credential helpers, and hooks work natively.
- **Commit History Graph**: Topological commit graph with colored branch swimlanes, merge curves, branch/tag pills, `All` branches toggle, search filter, pagination (`+200`), and expandable commit file lists.
- **Side-by-Side & Inline Diff Viewer**: Virtualized rendering, syntax highlighting (`two-face` / `syntect`), intra-line word highlights (`similar`), diagonal-hatched empty spacers, hunk jumping, and `Ctrl+F` search. Guards against binary files and >2 MB files (`Load anyway` option).
- **Markdown Preview**: `.md` files get a `Preview` mode next to `Split` / `Inline` / `Edit` that renders headings, lists, task lists, tables, quotes, syntax-highlighted code blocks and images from local relative paths. Markdown files open in Preview by default (editing still opens the editor). It follows unsaved edits live; remote images are not fetched.
- **Quick File Editor**: Switch working-tree files seamlessly between `Diff` and `Edit` modes with line numbers, cached syntax highlighting, `Ctrl+S` save, and automatic status/diff refresh.
- **Workspace Explorer (opt-in)**: The folder button next to `REPOSITORIES` shows a `WORKSPACE` tree of the whole opened folder, including files and folders that belong to no repository (repository folders are tagged `repo`). A file inside a repository opens through that repository (diff, stage, discard); any other file opens as a plain editable file.
- **File Tree (opt-in)**: A folder button on each repository card reveals a lazy-loaded `FILES` tree of the whole working tree, including git-ignored files such as `.env`. Click any file to edit it, or create a new one from `new file` / a folder's context menu. Hidden by default.
- **Herdr Agents**: When [Herdr](https://herdr.dev) (`hc`) is running, each repository card lists the coding agents working in it with their live status (needs you / working / done / idle). Open an agent in a tab to read its screen, send it a message, interrupt it or jump to its pane in Herdr; `+` on a card launches a new agent there. Without Herdr, GitDeck works as before. See [docs/herdr-integration.md](docs/herdr-integration.md).
- **Smart Live Refresh**: Debounced `notify` filesystem watcher (capped and skipping heavy artifact folders) + automatic refresh when regaining window focus.

## Build & Run

```bash
cd gitdeck
cargo build --release
./target/release/gitdeck ~/projects/my-workspace
```

## Run Tests

```bash
cargo test
```

## Keyboard Shortcuts

| Shortcut | Action |
|---|---|
| `Ctrl+R` | Refresh all enabled repositories |
| `Ctrl+W` | Close active tab |
| `Ctrl+S` | Save active quick-edit buffer |
| `Ctrl+F` | Toggle find bar in active diff |
| `Alt+Down` / `Alt+Up` | Jump to next / previous diff hunk |
| `Ctrl+Enter` | Commit staged changes (in commit box) |
