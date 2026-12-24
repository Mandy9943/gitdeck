# Dos grupos de pestañas y teclado — plan de implementación

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ver dos pestañas a la vez en grupos izquierdo y derecho, y moverse entre agentes, consolas y archivos con el teclado, también desde una terminal.

**Architecture:** `GitDeckApp.tabs` sigue siendo una sola lista y cada `OpenTab` lleva su `Side`. `src/app/panes.rs` guarda qué pestaña está activa en cada lado, cuál tiene el foco y si uno está agrandado; sus reglas no dependen de `egui`. `src/ui/panes.rs` reparte el espacio y dibuja cada grupo con el código que hoy dibuja la pestaña activa. `src/app/shortcuts.rs` retira los atajos globales de la entrada antes de dibujar.

**Tech Stack:** Rust 2024, eframe/egui 0.38. Sin dependencias nuevas.

**Spec:** `docs/superpowers/specs/2026-12-23-split-panes-design.md`

## Global Constraints

- Sin dependencias nuevas en `Cargo.toml`.
- Mínimo por grupo: **320** puntos. Divisor: **6** puntos. Proporción inicial: **0,5**. Diff en línea por debajo de **720** puntos.
- La terminal con foco conserva `Ctrl+W`, `Ctrl+R`, `Ctrl+S`, `Ctrl+F`, `Ctrl+H`, `Alt+↑/↓` y `Ctrl+Shift+W`.
- Nada que ocurra en segundo plano cambia la pestaña activa, el foco ni el grupo agrandado.
- Textos de la interfaz en inglés, como el resto de la app.
- Reusar lo existente (`UiCommand`, `push_toast`, `theme`, `icons::glyph_button`). Comentar solo el porqué que no es obvio.
- Commits: Conventional Commits, **sin ningún trailer o footer de atribución a IA** (ni `Co-Authored-By`, ni "Generated with"). Los commits son de Cesar.
- Cada tarea termina con `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings` y sus tests en verde.
- Antes de compilar o correr la suite completa: mirar `/proc/loadavg` y `free -m`. Si la máquina está cargada, esperar o avisar.

## Review Focus

1. **`Ctrl+Shift+M` en una terminal, o con un modal abierto** → nunca le llega al agente. Hoy sería un Enter (`ctrl_code('M')` = `0x0D`) y enviaría un prompt a medio escribir. *(Task 4: `global_shortcuts_never_reach_the_terminal`.)*
2. **`Ctrl+W` repetido y la pestaña que queda es un agente** → el agente no toma el teclado, así el `Ctrl+W` siguiente no le borra texto. *(Task 1: `closing_does_not_hand_the_keyboard_to_the_neighbor`.)*
3. **Un agente hijo abre mientras escribís en otro grupo** → no cambia nada de lo que ves ni dónde escribís. *(Task 1: `a_child_agent_opens_without_changing_what_is_in_front`.)*
4. **La ventana se angosta y queda un solo grupo a la vista** → un agente que no se ve no se marca como visto y se corta su dictado. *(Task 2: `only_tabs_on_screen_count_as_visible`.)*
5. **Pestañas de los dos lados intercaladas en la lista** → "a la derecha", `Ctrl+Tab` y los agentes hijos respetan el orden que se ve en cada barra. *(Task 1: `sides_keep_their_own_order`.)*

---

### Task 1: Reglas de los grupos

Al terminar, la app se ve igual que hoy: todas las pestañas nacen en `Side::Left`.

**Files:**
- Create: `src/app/panes.rs`
- Modify: `src/app.rs`, `src/app/{tabs,agents,commands,dictation}.rs`, `src/ui/mod.rs`, `src/ui/diff_view.rs`

**Interfaces:**
- Produces, en `src/ui/mod.rs`:
  - `pub enum Side { Left, Right }` (`Debug, Clone, Copy, PartialEq, Eq`), con `pub fn other(self) -> Side`.
  - `OpenTab.side: Side` (`Left` en `new_loading`).
  - `OpenTab.just_shown: bool`: la pestaña acaba de pasar al frente a pedido del usuario. La consume quien la dibuja (Task 3).
  - `UiCommand::CloseTabs(Side, TabScope)`.
- Produces, en `src/app/panes.rs`:
  - `pub struct Panes` (`Default`: foco izquierdo, sin activas, sin agrandar), con campo `pub cramped: bool` (no entran dos grupos en la ventana).
  - `pub fn focused(&self) -> Side`
  - `pub fn active(&self, side: Side) -> Option<u64>` (id de pestaña)
  - `pub fn focused_tab(&self) -> Option<u64>`
  - `pub fn visible(&self) -> Vec<u64>`: activas de los dos lados; solo la del foco si hay uno agrandado o `cramped`.
  - `pub fn show(&mut self, tabs: &mut [OpenTab], id: u64)`: la activa en su lado, le da el foco, marca `just_shown` y deja de agrandar si el lado cambió.
  - `pub fn focus(&mut self, side: Side)`: sin efecto si el lado está vacío. Si cambia de lado, deja de agrandar.
  - `pub fn remove(&mut self, tabs: &mut Vec<OpenTab>, id: u64)`
  - `pub fn insert_child(&mut self, tabs: &mut Vec<OpenTab>, tab: OpenTab, parent: u64, is_sibling: impl Fn(&OpenTab) -> bool)`
  - `pub fn step(&mut self, tabs: &mut [OpenTab], forward: bool)`
  - `pub fn move_to_other(&mut self, tabs: &mut Vec<OpenTab>, id: u64)`
  - `pub fn toggle_maximized(&mut self)`: solo si los dos lados tienen pestañas.
  - `pub fn in_scope(tabs: &[OpenTab], side: Side, scope: TabScope) -> Vec<u64>`
- Produces, en `GitDeckApp`: `panes: Panes` reemplaza a `active_tab`; `fn focused_idx(&self) -> Option<usize>` y `fn show_tab(&mut self, id: u64)`.

- [ ] **Step 1: Tests que fallan, en `src/app/panes.rs`**

Auxiliar `tabs(spec: &[(u64, Side)]) -> Vec<OpenTab>` con `OpenTab::new_loading` y una ruta distinta por id. `L` y `R` abrevian los lados; `ids(&tabs, side)` da los ids de un lado, en orden.

```rust
#[test]
fn closing_picks_the_next_tab_of_the_same_side_then_the_previous() {
    let mut t = tabs(&[(1, L), (9, R), (2, L), (3, L)]);
    let mut p = Panes::default();
    p.show(&mut t, 2);
    p.remove(&mut t, 2);
    assert_eq!(p.active(L), Some(3));
    p.remove(&mut t, 3);
    assert_eq!(p.active(L), Some(1));
}

#[test]
fn emptying_a_side_gives_the_focus_to_the_other_and_restores_it() {
    let mut t = tabs(&[(1, L), (9, R)]);
    let mut p = Panes::default();
    p.show(&mut t, 1);
    p.show(&mut t, 9);
    p.toggle_maximized();
    p.remove(&mut t, 9);
    assert_eq!((p.focused(), p.active(R)), (L, None));
    assert_eq!(p.visible(), vec![1]);
}

#[test]
fn closing_does_not_hand_the_keyboard_to_the_neighbor() {
    let mut t = tabs(&[(1, L), (2, L)]);
    let mut p = Panes::default();
    p.show(&mut t, 2);
    p.remove(&mut t, 2);
    assert_eq!(p.focused_tab(), Some(1));
    assert!(!t[0].just_shown);
}

#[test]
fn a_child_agent_opens_without_changing_what_is_in_front() {
    let mut t = tabs(&[(1, L), (9, R)]);
    let mut p = Panes::default();
    p.show(&mut t, 9);
    p.show(&mut t, 1);
    p.toggle_maximized();
    let child = tabs(&[(10, L)]).remove(0);
    p.insert_child(&mut t, child, 9, |_| false);
    assert_eq!(ids(&t, R), vec![9, 10], "on its parent's side");
    assert_eq!((p.focused(), p.active(R)), (L, Some(9)));
    assert_eq!(p.visible(), vec![1], "still maximized");
}

#[test]
fn sides_keep_their_own_order() {
    let mut t = tabs(&[(9, R), (1, L), (10, R), (2, L), (11, R)]);
    let mut p = Panes::default();
    p.show(&mut t, 1);
    p.show(&mut t, 11);
    p.step(&mut t, true);
    assert_eq!(p.focused_tab(), Some(9), "wraps within the side");
    p.step(&mut t, false);
    assert_eq!(p.focused_tab(), Some(11));
    let child = tabs(&[(12, L)]).remove(0);
    p.insert_child(&mut t, child, 9, |tab| tab.id == 10);
    assert_eq!(ids(&t, R), vec![9, 10, 12, 11], "after its sibling");
    let idx = t.iter().position(|tab| tab.id == 10).unwrap();
    assert_eq!(Panes::in_scope(&t, R, TabScope::ToTheRight(idx)), vec![12, 11]);
    assert_eq!(Panes::in_scope(&t, R, TabScope::Others(idx)), vec![9, 12, 11]);
    assert_eq!(Panes::in_scope(&t, L, TabScope::All), vec![1, 2]);
}

#[test]
fn moving_keeps_the_tab_and_its_edits_and_takes_the_focus() {
    let mut t = tabs(&[(1, L), (2, L), (9, R)]);
    let mut editor = EditorBuffer::from_text("a".into());
    editor.text = "b".into();
    editor.dirty = true;
    t[0].editor = Some(editor);
    let mut p = Panes::default();
    p.show(&mut t, 9);
    p.show(&mut t, 1);
    p.move_to_other(&mut t, 1);
    assert_eq!(ids(&t, R), vec![9, 1]);
    assert_eq!((p.focused(), p.active(R), p.active(L)), (R, Some(1), Some(2)));
    assert!(t.iter().find(|tab| tab.id == 1).unwrap().is_dirty());
}
```

- [ ] **Step 2: Correrlos y ver que fallan**

Run: `cargo test --locked --bin gitdeck panes::`
Expected: no compila, `Panes` no existe.

- [ ] **Step 3: Implementar `Panes`**

`move_to_other` y `toggle_maximized` recién se usan en la Task 4: poner `#![allow(dead_code)]` al inicio del módulo, y quitarlo ahí.

- [ ] **Step 4: Reemplazar `active_tab` en la app**

- Cada `self.active_tab = Some(..)` pasa a `self.show_tab(id)`; cada lectura, a `focused_idx()`. También el conflicto en `save_tab`, para que la pestaña con el problema quede a la vista.
- `force_close_tab(idx)` usa `Panes::remove`. `close_tabs(side, scope)` usa `Panes::in_scope`, cierra las limpias y pregunta por las que tienen cambios, como hoy; en `Others`, muestra la que se conserva.
- `open_child_agent_tab` usa `insert_child`; `is_sibling` conserva el criterio actual de `parent_of`.
- Al abrir un workspace, `self.panes = Panes::default()`.
- `save_all_tabs` ya se detiene en la primera que falla: esa pestaña se muestra también cuando falla la escritura.

- [ ] **Step 5: Tests en verde**

Run: `cargo test --locked --bin gitdeck`
Expected: PASS. `grep -rn "active_tab:" src/app.rs` no devuelve nada.

- [ ] **Step 6: Commit** — `refactor(tabs): track the active tab per side`

---

### Task 2: Estado por pestaña y pestañas visibles

Quita los supuestos de "una sola pestaña en pantalla". Sigue sin cambiar lo que se ve.

**Files:**
- Modify: `src/ui/mod.rs`, `src/ui/diff_view.rs`, `src/ui/agent_term.rs`, `src/app.rs`, `src/app/{tabs,agents,commands,dictation,worker_events}.rs`, `src/herdr_watch.rs`, `src/dictation_ui.rs`

**Interfaces:**
- Consumes: `Panes::visible()`, `Panes::focused_tab()`.
- Produces:
  - `OpenTab.h_scroll: f32` (0,0) y `OpenTab.split_diff: bool` (`true`). Desaparece `GitDeckApp.h_scroll`.
  - `pub fn show_split(&mut self, split: bool)` en `OpenTab`, implementada en `diff_view.rs`: si cambia, pone `current_hunk = 0` y recalcula la búsqueda abierta.
  - `OpenTab::step_hunk(&mut self, forward: bool)` y `recompute_search_matches(tab: &mut OpenTab)`: usan `tab.split_diff`.
  - `fn load_visible_tabs(&mut self)` reemplaza a `load_active_tab`.
  - `fn visible_agents(&self) -> Vec<String>` en `GitDeckApp`, el del foco primero.
  - `AgentWatch::poll(&mut self, on_view: &[String], ctx: &Context) -> bool`
  - `pub fn should_stop(target: &str, visible_agents: &[String]) -> bool`

- [ ] **Step 1: Tests que fallan**

En `src/app/panes.rs`:

```rust
#[test]
fn only_tabs_on_screen_count_as_visible() {
    let mut t = tabs(&[(1, L), (9, R)]);
    let mut p = Panes::default();
    p.show(&mut t, 9);
    p.show(&mut t, 1);
    assert_eq!(p.visible(), vec![1, 9], "the focused one first");
    p.cramped = true;
    assert_eq!(p.visible(), vec![1]);
}
```

En `src/dictation_ui.rs`, reemplaza a `switching_or_closing_the_tab_stops`:

```rust
#[test]
fn dictation_lasts_while_its_agent_is_on_screen() {
    let on = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert!(!should_stop("w1:t2", &on(&["w1:t3", "w1:t2"])));
    assert!(should_stop("w1:t2", &on(&["w1:t3"])));
    assert!(should_stop("w1:t2", &[]));
}
```

En `src/ui/diff_view.rs`: una pestaña con `search_open`, `search_query = "x"` y un `doc` cuya coincidencia está en la fila 2 de `rows` y en la 3 de `inline_rows`.

```rust
#[test]
fn switching_the_diff_layout_recomputes_hunk_and_matches() {
    let mut tab = tab_with_match_at(2, 3);
    recompute_search_matches(&mut tab);
    assert_eq!(tab.search_matches, vec![2]);
    tab.current_hunk = 1;
    tab.show_split(false);
    assert_eq!((tab.current_hunk, tab.search_matches.clone()), (0, vec![3]));
}
```

- [ ] **Step 2: Correrlos y ver que fallan**

Run: `cargo test --locked --bin gitdeck`
Expected: no compila (`show_split`, nueva firma de `should_stop`).

- [ ] **Step 3: Implementar**

- `tick_agent_tab` marca como vistos los agentes de todas las pestañas visibles, con la ventana en foco.
- `poll_agent_activity` pasa `visible_agents()`, o una lista vacía si la ventana no tiene el foco.
- `UiCommand::SetSplitDiff` solo guarda la preferencia. `show_central_area` llama a `tab.show_split(..)` antes de dibujar.
- En `show_terminal`, `FOCUS_FLAG` se escribe solo si `focused` es verdadero. `take_terminal_focus` ya la borra al leerla.

- [ ] **Step 4: Tests en verde**

Run: `cargo test --locked`
Expected: PASS.

- [ ] **Step 5: Commit** — `refactor(tabs): keep view state per tab and follow every visible one`

---

### Task 3: Dibujar los dos grupos

**Files:**
- Create: `src/ui/panes.rs`
- Modify: `src/ui/mod.rs`, `src/ui/diff_view.rs`, `src/ui/editor_view.rs`, `src/ui/agent_view.rs`, `src/ui/agent_term.rs`, `src/app.rs`, `src/app/{tabs,agents,commands}.rs`, `src/config.rs`

**Interfaces:**
- Consumes: `Panes`, `OpenTab.{side,just_shown}`, `OpenTab::show_split`.
- Produces, en `src/ui/panes.rs`:
  - `pub fn widths(total: f32, split: f32) -> Option<(f32, f32)>`: anchos de los grupos sin el divisor, o `None` si no entran.
  - `pub fn effective_split(wanted: bool, width: f32) -> bool`
  - `pub fn show_central_area(ui, tabs: &mut [OpenTab], panes: &mut Panes, pane_split: &mut f32, repos, split_diff: bool, font_size: f32, herdr_terminals, commands)`: reemplaza a la de `diff_view.rs` y actualiza `panes.cramped`.
- Produces, en `src/ui/diff_view.rs`: `pub fn show_pane(ui, side: Side, tabs: &mut [OpenTab], active: Option<u64>, focused: bool, repos, split_diff: bool, font_size: f32, herdr_terminals, commands)`: barra de pestañas del lado y contenido de la activa.
- Produces: `UiCommand::PaneClicked(Side)`, `UiCommand::MoveTab(u64)`, `AppConfig.pane_split: f32` (0,5) y `OpenTab::default_side(&self) -> Side` (`Right` si `agent` es `Some`; si no, `Left`).

- [ ] **Step 1: Tests que fallan, en `src/ui/panes.rs`**

```rust
#[test]
fn both_sides_keep_their_minimum_width() {
    assert_eq!(widths(1006.0, 0.5), Some((500.0, 500.0)));
    assert_eq!(widths(1006.0, 0.1), Some((320.0, 680.0)));
    assert_eq!(widths(1006.0, 0.95), Some((680.0, 320.0)));
    assert_eq!(widths(645.0, 0.5), None);
}

#[test]
fn a_narrow_pane_shows_the_diff_inline() {
    assert!(effective_split(true, 720.0));
    assert!(!effective_split(true, 719.0));
    assert!(!effective_split(false, 2000.0));
}
```

En `src/ui/agent_term.rs`, dibujando dos `show_terminal` en un `ctx.run_ui`, con el foco en la primera:

```rust
#[test]
fn the_other_terminal_does_not_hide_which_one_has_the_keyboard() {
    // tras dibujar "a" (con foco) y después "b"
    assert!(take_terminal_focus(&ctx));
}
```

- [ ] **Step 2: Correrlos y ver que fallan**

Run: `cargo test --locked --bin gitdeck panes::`
Expected: no compila, `widths` no existe.

- [ ] **Step 3: Reparto y divisor**

- Un solo grupo ocupa todo si el otro está vacío, si hay uno agrandado o si `widths` da `None`. `cramped` vale verdadero solo en este último caso.
- El divisor usa `Sense::drag()`, cursor `ResizeHorizontal` y cambia `pane_split`. Se guarda por el mismo camino que `sidebar_width` (`layout_dirty`).
- El contenido de cada pestaña se dibuja en un `Ui` hijo con `UiBuilder::new().id(Id::unique(("tab_body", tab.id)))`. Así el desplazamiento y el deshacer del editor no dependen del lado y sobreviven a moverla.
- Un clic manda `PaneClicked(side)` cuando `i.pointer.any_pressed()`, la posición cae en el grupo y `ctx.layer_id_at(pos)` es la capa del grupo (no un menú encima). El comando llama a `Panes::focus`.

- [ ] **Step 4: Barra de pestañas por lado**

- `id_salt` de la barra: `("tabs_bar_scroll", side)`. Dibuja solo las pestañas de ese lado.
- Línea superior de la activa: `theme::ACCENT` con foco, `theme::BORDER` sin foco.
- Si la activa tiene `just_shown`, se desplaza hasta verla (`resp.scroll_to_me(None)`).
- El menú contextual suma `Move to Other Side`, con el texto de atajo `Ctrl+Shift+M`, que manda `MoveTab(id)`. Los cierres mandan `CloseTabs(side, ..)` y se habilitan contando solo ese lado.

- [ ] **Step 5: Teclado al mostrar una pestaña**

El primer dibujo con `just_shown` la apaga y:

- terminal: pide el foco para su `Id` (`("agent_terminal", address)`);
- editor ya cargado en modo `Edit`: pide el foco para el `TextEdit`, que pasa a tener `id` propio, `Id::unique(("editor", tab.id))`;
- cualquier otro caso, incluso cargando: suelta el foco del teclado. No lo toma después, cuando termina de cargar.

- [ ] **Step 6: Lado por tipo**

Las pestañas nuevas nacen en `default_side()`. `open_agent_tab` y `open_or_focus_tab` van a la pestaña existente donde esté. Los hijos usan el lado del padre (`insert_child`).

- [ ] **Step 7: Tests en verde y prueba a mano**

Run: `cargo test --locked && cargo run --locked -- --wait .`
Expected: PASS. En la app: un archivo y una terminal quedan lado a lado; el divisor se arrastra y se recuerda al reabrir; mover un editor con cambios conserva texto, desplazamiento y deshacer; en una ventana angosta se ve solo el grupo con foco.

- [ ] **Step 8: Commit** — `feat(ui): show files and agents side by side`

---

### Task 4: Atajos globales

**Files:**
- Create: `src/app/shortcuts.rs` (recibe `handle_shortcuts` desde `app.rs`)
- Modify: `src/app.rs`, `src/app/{agents,commands,dictation,panes}.rs`, `src/ui/mod.rs`, `src/ui/sidebar.rs`, `src/ui/agent_term.rs`, `src/ui/agent_view.rs`, `src/config.rs`

**Interfaces:**
- Consumes: `Panes::{step, focus, move_to_other, toggle_maximized}`, `visible_agents()`.
- Produces:
  - `pub enum GlobalShortcut { NextTab, PreviousTab, FocusSide(Side), MoveTab, NextAgent, ToggleSidebar, ToggleMaximized, NewTerminal, Dictate }` (`Debug, Clone, Copy, PartialEq, Eq`)
  - `pub fn take_global_shortcuts(ctx: &egui::Context) -> Vec<GlobalShortcut>`: quita de `i.events` todas las pulsaciones que coinciden, también las repetidas. Devuelve las repetidas solo para `NextTab` y `PreviousTab`.
  - `pub fn next_agent<'a>(order: &[(&'a str, AgentState)], current: Option<&str>) -> Option<&'a str>` en `src/app/agents.rs`
  - `UiCommand::{StepTab(bool), FocusPane(Side), ToggleMaximized, NextAgent, ToggleSidebar}`
  - `AppConfig.sidebar_visible: bool` (`true`)
  - `agents_overview` pasa a `pub(crate)`.

- [ ] **Step 1: Tests que fallan**

En `src/app/shortcuts.rs`, con un auxiliar `press(key, modifiers, repeat) -> Event` y `ctx.run_ui`:

```rust
#[test]
fn global_shortcuts_never_reach_the_terminal() {
    let cs = Modifiers::COMMAND | Modifiers::SHIFT;
    let (taken, left) = take_from(vec![press(Key::M, cs, false), press(Key::W, Modifiers::COMMAND, false)]);
    assert_eq!(taken, vec![GlobalShortcut::MoveTab]);
    assert_eq!(left, vec![press(Key::W, Modifiers::COMMAND, false)]);
}

#[test]
fn holding_the_keys_repeats_only_the_tab_change() {
    let cs = Modifiers::COMMAND | Modifiers::SHIFT;
    let (taken, left) = take_from(vec![
        press(Key::Tab, Modifiers::COMMAND, true),
        press(Key::M, cs, true),
    ]);
    assert_eq!(taken, vec![GlobalShortcut::NextTab]);
    assert!(left.is_empty(), "a repeat does not leak either");
}
```

En `src/app/agents.rs`:

```rust
#[test]
fn next_agent_goes_round_those_that_need_you_then_the_unseen_ones() {
    use AgentState::{Done, NeedsYou, Working};
    let order = [("a", NeedsYou), ("b", NeedsYou), ("w", Working), ("d", Done)];
    assert_eq!(next_agent(&order, None), Some("a"));
    assert_eq!(next_agent(&order, Some("a")), Some("b"));
    assert_eq!(next_agent(&order, Some("b")), Some("a"));
    assert_eq!(next_agent(&order, Some("w")), Some("a"));
    assert_eq!(next_agent(&order[1..], Some("b")), Some("d"), "already on the only one");
    assert_eq!(next_agent(&order[2..3], None), None);
}
```

- [ ] **Step 2: Correrlos y ver que fallan**

Run: `cargo test --locked --bin gitdeck`
Expected: no compila, `take_global_shortcuts` no existe.

- [ ] **Step 3: Implementar los atajos**

| Teclas (`matches_exact`) | Atajo |
|---|---|
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | `NextTab` / `PreviousTab` |
| `Ctrl+1` / `Ctrl+2` | `FocusSide(Left)` / `FocusSide(Right)` |
| `Ctrl+Shift+M` | `MoveTab` |
| `Ctrl+Shift+A` | `NextAgent` |
| `Ctrl+Shift+B` | `ToggleSidebar` |
| `Ctrl+Shift+Enter` | `ToggleMaximized` |
| `Ctrl+Shift+T` | `NewTerminal` |
| `Ctrl+Shift+Space` | `Dictate` |

- `handle_shortcuts` llama a `take_global_shortcuts` siempre, antes de mirar el modal, y descarta el resultado si hay uno abierto.
- `FocusPane` llama a `Panes::focus` y marca `just_shown` en la activa de ese lado. `PaneClicked` no la marca.
- `Dictate` apunta al primero de `visible_agents()` que no haya terminado. Se eliminan `DICTATION_FLAG`, `take_dictation_toggle` y su rama en `forward_input`.
- `NextAgent` usa el orden de `agents_overview` y abre la pestaña si hace falta. Sin candidato: `push_toast("No other agent needs you", None, false)`.
- `Ctrl+Shift+W` manda `CloseTabs(panes.focused(), TabScope::All)`.
- `ToggleSidebar` guarda la preferencia; con `sidebar_visible` en falso no se llama a `show_sidebar`.
- Quitar `#![allow(dead_code)]` de `panes.rs`.

- [ ] **Step 4: Tests en verde y prueba a mano**

Run: `cargo test --locked && cargo run --locked -- --wait .`
Expected: PASS. Con el foco en una shell, cada atajo de la tabla actúa y no escribe nada en ella; `Ctrl+W` sigue borrando una palabra en la shell; `Ctrl+Shift+Enter` en la caja de commit no hace un commit.

- [ ] **Step 5: Commit** — `feat(ui): move between tabs, sides and agents from the keyboard`

---

### Task 5: Espacio angosto

**Files:**
- Modify: `src/ui/toolbar.rs`, `src/ui/icons.rs`, `src/ui/diff_view.rs`, `src/ui/agent_view.rs`, `src/app.rs`

**Interfaces:**
- Consumes: `UiCommand::ToggleSidebar`, `AppConfig.sidebar_visible`, `effective_split`.
- Produces: `Glyph::Sidebar`; `show_toolbar` recibe `sidebar_visible: bool`.

Es todo presentación: se verifica a mano, sin tests nuevos.

- [ ] **Step 1: Botón del sidebar**

`glyph_button` con `Glyph::Sidebar`, primero en la barra superior. Color `ACCENT` si está visible, `TEXT_MUTED` si no. Texto: `Show or hide the sidebar (Ctrl+Shift+B)`.

- [ ] **Step 2: Cabecera de archivos**

Los botones se dibujan primero, desde la derecha, y la ruta ocupa el resto. Si no entra, se acorta por el principio, para que siempre se lea el nombre del archivo, y muestra la ruta completa al pasar el mouse. Con menos de 720 puntos, `Split` queda deshabilitado con el texto `This side is too narrow for a split diff`.

- [ ] **Step 3: Cabecera del agente**

Con menos de 640 puntos, `Rename`, `Kill`, `Attach images` y `Open in Herdr` pasan a un menú `⋯`. `Dictate` e `Interrupt` quedan a la vista. El nombre y la línea de datos se truncan.

- [ ] **Step 4: Verificar**

Run: `cargo test --locked && cargo run --locked -- --wait .`
Expected: PASS. Con los grupos en 320 puntos, ninguna cabecera se superpone y todos los botones se alcanzan. Con el sidebar oculto, el botón lo trae de vuelta, también después de reabrir la app.

- [ ] **Step 5: Commit** — `feat(ui): fit headers in narrow sides and hide the sidebar`

---

### Task 6: Documentación y verificación final

**Files:**
- Modify: `README.md`, `docs/herdr-integration.md`, `src/ui/diff_view.rs` (`show_shortcuts_card`), `src/app.rs` (texto de la barra de estado)

- [ ] **Step 1: Textos de la app**

- La tarjeta de atajos suma los nuevos, y `Ctrl+Shift+W` pasa a `Close all tabs on this side (right-click a tab for more)`.
- Barra de estado: `ctrl+tab next tab · ctrl+1/2 side · ctrl+shift+a next agent · ctrl+f find · ctrl+w close`.

- [ ] **Step 2: Documentos**

- `README.md`: una entrada en `Features` sobre los dos grupos, la tabla de atajos completa y la frase del dictado: `Dictation stops when its agent is no longer on screen`, en lugar de `Switching tabs stops dictation`.
- `docs/herdr-integration.md`: "visto" es estar en pantalla en cualquiera de los dos lados con la ventana en foco; un agente hijo abre en el lado de su padre.

- [ ] **Step 3: Suite completa**

Run: `cargo fmt --check && cargo clippy --locked --all-targets -- -D warnings && cargo test --locked`
Expected: PASS, sin avisos.

- [ ] **Step 4: Recorrido a mano**

Con un agente de prueba lanzado para esto, nunca con los que estén trabajando:

1. El agente a la derecha y un archivo a la izquierda. Escribir en uno no afecta al otro.
2. Dictar, pasar al archivo y seguir hablando: el texto llega al agente. Mostrar otra pestaña en su lado: el dictado se detiene.
3. El agente termina mientras se ve sin foco: cuenta como visto. Con el otro grupo agrandado: no.
4. El agente lanza un hijo mientras se edita el archivo: aparece a su lado sin quitar el foco.
5. Cerrar la ventana con cambios sin guardar en los dos lados: pregunta por ambos.

- [ ] **Step 5: Commit** — `docs: describe the two tab groups and their shortcuts`
