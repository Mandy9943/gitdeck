# GitDeck

Ultra-lightweight native Rust desktop application (`eframe` / `egui` + `glow`) for reviewing multi-repository Git changes, commit history graphs, side-by-side diffs, and quick edits across projects—especially when working inside a non-git parent directory containing multiple child repositories.

## Features

- **Multi-Repo Discovery**: Open any parent folder (even without a root `.git`) and automatically detect all child Git repositories and worktrees while skipping `node_modules`, `target`, `dist`, `.next`, `.venv`, etc.
- **Selective Visibility**: Enable/disable individual repositories per workspace, filter `All / Changed`, and persist preferences to `~/.config/gitdeck/state.json`.
- **Source Control Operations**: Stage, unstage, stage/unstage all, discard (with confirmation modal), commit (`Ctrl+Enter`), switch/create branches, fetch (one repository or all of them at once), pull, and push (`-u origin` automatically if no upstream exists). Amend the last commit while it is not pushed, stash all changes and pop them back. Uses your system `git` binary so SSH keys, credential helpers, and hooks work natively.
- **Hunks**: Each change in an unstaged or staged diff has its own `Stage hunk` / `Discard hunk` / `Unstage hunk` button. If the file changed since the diff was shown, nothing is applied.
- **Conflicts**: A merge, rebase, cherry-pick or revert that stopped shows on the repository card with `continue` and `abort`. Each conflicted file can keep `ours` (HEAD) or `theirs` (incoming), or be marked as resolved after editing it.
- **Commit History Graph**: Topological commit graph with colored branch swimlanes, merge curves, branch/tag pills, `All` branches toggle, search filter, pagination (`+200`), and expandable commit file lists.
- **Side-by-Side & Inline Diff Viewer**: Virtualized rendering, syntax highlighting (`two-face` / `syntect`), intra-line word highlights (`similar`), diagonal-hatched empty spacers, hunk jumping, and `Ctrl+F` search. Guards against binary files and >2 MB files (`Load anyway` option).
- **Markdown Preview**: `.md` files get a `Preview` mode next to `Split` / `Inline` / `Edit` that renders headings, lists, task lists, tables, quotes, syntax-highlighted code blocks and images from local relative paths. Markdown files open in Preview by default (editing still opens the editor). It follows unsaved edits live; remote images are not fetched.
- **Quick File Editor**: Switch working-tree files seamlessly between `Diff` and `Edit` modes with line numbers, syntax highlighting (big files are colored in the background), `Ctrl+S` save, and automatic status/diff refresh. `Tab` and `Shift+Tab` indent the selected lines, `Enter` keeps the indentation, `Ctrl+/` comments, and `Ctrl+F` finds and replaces. A bar next to the line numbers marks what changed since the last commit, and `Alt+Down/Up` goes from one change to the next. Saving asks first if another program changed the file since you started editing, and closing the window asks about unsaved edits.
- **Workspace Explorer (opt-in)**: The folder button next to `REPOSITORIES` shows a `WORKSPACE` tree of the whole opened folder, including files and folders that belong to no repository (repository folders are tagged `repo`). A file inside a repository opens through that repository (diff, stage, discard); any other file opens as a plain editable file.
- **File Tree (opt-in)**: A folder button on each repository card reveals a lazy-loaded `FILES` tree of the whole working tree, including git-ignored files such as `.env`. Click any file to edit it, or create a new one from `new file` / a folder's context menu. Hidden by default.
- **Open by Name and Search Everywhere**: `Ctrl+P` opens any file of the workspace from a few letters of its name or path; end it with `:42` to land on that line. `Ctrl+Shift+F` searches text in every enabled repository, new files included and ignored ones left out, with match case, whole word and regular expression; it stops at 2,000 lines. A result opens on the other side, and the next one takes its place unless you edit it, move it or double-click its title. `F4` and `Shift+F4` walk the results without going back to the list.
- **Two Tab Groups**: Files open on the left and agents and terminals on the right, side by side; drag the divider to resize, or move any tab to the other side (`Ctrl+Shift+M` or right-click). With tabs on one side only, or in a narrow window, one group takes the whole width. The shortcuts for tabs, sides, agents (new, next and `Alt+1…9`), the sidebar, new terminals and dictation also work while a terminal has the keyboard.
- **Herdr Agents**: When [Herdr](https://herdr.dev) (`hc`) is running, a panel at the top of the sidebar lists every coding agent with its live state (needs you / working / done / idle) and what it asks for, those that need you first; repository cards show how many work there. The tab of an agent carries a dot with its state. When an agent needs you or finishes while GitDeck is not in front, a desktop notice says so, and clicking it opens that agent; the bell next to `AGENTS` turns the notices off. An agent opens in a tab as a real terminal (keys, menus and slash commands work as in Herdr); `+` on a card launches a new agent there. An agent started by an agent you have open (`hc run`) opens in a tab next to it, on the same side, on its own, without the Herdr window. Without Herdr, GitDeck works as before. See [docs/herdr-integration.md](docs/herdr-integration.md).
- **Voice Dictation**: `🎤 Dictate` on an agent tab (or `Ctrl+Shift+Space`) types what you say into the agent's prompt, phrase by phrase as you speak, and never presses Enter. Speech is transcribed on this computer with NVIDIA's Parakeet TDT 0.6B v3 (via [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx)); nothing you say leaves it. The model (~490 MB download, ~640 MB on disk) is fetched once, after you confirm, into `~/.local/share/gitdeck/models/`. It runs in a separate `gitdeck --dictate` process that exits 60 s after you stop, so GitDeck holds no model memory while you are not dictating. Dictation stops when its agent is no longer on screen. Corrections for words the model misspells go in `dictation_replacements` in `~/.config/gitdeck/state.json`; it can be edited while GitDeck is open and applies from the next dictation.
- **Integrated Terminals**: `>_` on a repository or workspace card (or `Ctrl+Shift+T`) opens a shell in that folder in a tab, for `npm run dev` or any command. Shells run in Herdr's `hc`, so a dev server keeps running after GitDeck closes; they are listed under `TERMINALS`, below the agents, and `Kill` or `exit` removes them. Scroll back with the wheel (three lines a notch, faster the faster you spin) or `Shift+PageUp/PageDown`; `Shift+Home/End` or the `↑ Start` / `↓ Latest` buttons jump to either end. Click a path in the output of a shell or an agent (`src/app.rs:42`, relative or absolute) to open the file in GitDeck at that line; folders and files outside the workspace open with the default application.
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
| `Ctrl+P` | Open a file by name (`name:42` goes to a line; `Ctrl+Enter` opens it on the other side) |
| `Ctrl+Shift+F` | Search text in the whole workspace |
| `F4` / `Shift+F4` | Open the next / previous search result |
| `Ctrl+W` | Close active tab |
| `Ctrl+Shift+W` | Close all tabs on this side |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | Next / previous tab on this side |
| `Ctrl+1` / `Ctrl+2` | Go to the left / right side |
| `Ctrl+Shift+M` | Move the tab to the other side |
| `Ctrl+Shift+Enter` | Maximize this side, or show both again |
| `Ctrl+Shift+A` | Go to the next agent that needs you, or that finished unseen |
| `Ctrl+Shift+N` | New agent in the active repository (or the workspace); `Enter` launches it |
| `Alt+1` … `Alt+9` | Open the agent at that place in the sidebar's agent list |
| `Ctrl+Shift+B` | Show or hide the sidebar |
| `Ctrl+H` | Show or hide the History panel |
| `Ctrl+Shift+T` | New terminal in the active repository |
| `Ctrl+Shift+Space` | Start or stop dictating to the agent on screen |
| `Ctrl+S` | Save active quick-edit buffer |
| `Ctrl+F` | Find in the file, and replace while editing |
| `Ctrl+G` | Go to a line of the file |
| `Alt+Down` / `Alt+Up` | Jump to next / previous change, in the diff or while editing |
| `Tab` / `Shift+Tab` | Indent / unindent the selected lines |
| `Ctrl+/` | Comment or uncomment the selected lines |
| `Ctrl+Enter` | Commit staged changes (in commit box) |
