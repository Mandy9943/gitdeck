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
- **Herdr Agents**: When [Herdr](https://herdr.dev) (`hc`) is running, an `AGENTS` panel lists every coding agent with its live state (needs you / working / done / idle), and each repository card lists the agents working in it. An agent opens in a tab as a real terminal (keys, menus and slash commands work as in Herdr); `+` on a card launches a new agent there. An agent started by an agent you have open (`hc run`) opens in a tab next to it on its own, without the Herdr window. Without Herdr, GitDeck works as before. See [docs/herdr-integration.md](docs/herdr-integration.md).
- **Voice Dictation**: `🎤 Dictate` on an agent tab (or `Ctrl+Shift+Space`) types what you say into the agent's prompt, phrase by phrase as you speak, and never presses Enter. Speech is transcribed on this computer with NVIDIA's Parakeet TDT 0.6B v3 (via [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx)); nothing you say leaves it. The model (~490 MB download, ~640 MB on disk) is fetched once, after you confirm, into `~/.local/share/gitdeck/models/`. It runs in a separate `gitdeck --dictate` process that exits 60 s after you stop, so GitDeck holds no model memory while you are not dictating. Switching tabs stops dictation. Corrections for words the model misspells go in `dictation_replacements` in `~/.config/gitdeck/state.json`.
- **Integrated Terminals**: `>_` on a repository or workspace card (or `Ctrl+Shift+T`) opens a shell in that folder in a tab, for `npm run dev` or any command. Shells run in Herdr's `hc`, so a dev server keeps running after GitDeck closes; they are listed under `TERMINALS` on the card, and `Kill` or `exit` removes them.
- **Docker**: The sidebar's `Containers` view (or the `Docker ●` status bar entry) lists containers grouped by compose project and the local images. Right-click for the common actions: logs, shell, open a published port in the browser, start/stop/restart, remove, compose start/stop/restart/down, remove image and remove unused images. Removing and `compose down` ask first; logs and shells open in a terminal tab.
- **Smart Live Refresh**: Debounced `notify` filesystem watcher (capped and skipping heavy artifact folders) + automatic refresh when regaining window focus.

## Build & Run

Voice dictation records with the system's `pw-record` (PipeWire, default on Ubuntu 22.10+), or `arecord` (`alsa-utils`) when PipeWire is missing; building needs no audio headers. The `sherpa-onnx` crate downloads its prebuilt static speech libraries from the [k2-fsa/sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx/releases) GitHub releases during the first build.

```bash
cd gitdeck
cargo build --release
./target/release/gitdeck ~/projects/my-workspace
```

From a terminal, `gitdeck` works like `code .`: it opens the folder and gives the prompt back at once.

```bash
gitdeck .          # open the current folder
gitdeck --wait .   # stay attached until the window closes
gitdeck            # reopen the last workspace
gitdeck notes.md   # open a file in a tab, inside the repository that holds it
gitdeck --help     # all options
```

### Open files from the file manager

`packaging/gitdeck.desktop` registers GitDeck for text, Markdown and source files, so
it shows up in "Open with" and can be the default app:

```bash
cp target/release/gitdeck ~/.local/bin/
sed "s|^Exec=gitdeck|Exec=$HOME/.local/bin/gitdeck|" packaging/gitdeck.desktop \
  > ~/.local/share/applications/gitdeck.desktop
update-desktop-database ~/.local/share/applications
xdg-mime default gitdeck.desktop text/markdown   # optional: make it the default for .md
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
