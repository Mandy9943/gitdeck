# Agentes y consolas — plan de implementación

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ver todos los agentes en una sola lista y su estado en la pestaña, enterarse por un aviso de escritorio cuando uno te necesita o termina, y abrir en su línea los archivos que nombra una terminal.

**Architecture:** Los eventos de agentes pasan de `ui` a `logic`, que corre también con la ventana oculta. `src/app/notices.rs` decide, sin `egui` ni procesos, cuándo mostrar o retirar el aviso y cuándo hubo un clic; `src/notice_service.rs` lo ejecuta con `notify-send`. La detección de rutas sigue en `src/ui/term_text.rs` y suma relativas y posición; cada pestaña de agente lleva las carpetas donde buscarlas.

**Tech Stack:** Rust 2024, eframe/egui 0.38, `notify-send` 0.8, `gdbus`. Sin dependencias nuevas.

> **Cambio durante la ejecución:** los avisos no usan `notify-send` ni `gdbus`. GitDeck
> habla directo con el bus de sesión (`src/session_bus.rs`); el diseño explica por qué.
> Donde las tareas 1 y 6 dicen otra cosa, vale el diseño.

**Spec:** `docs/superpowers/specs/2026-12-24-agents-consoles-design.md`

## Global Constraints

- Sin dependencias nuevas en `Cargo.toml`.
- Nada que ocurra en segundo plano cambia la pestaña activa ni el teclado. Solo un clic en el aviso lo hace.
- GitDeck tiene **un** aviso a la vez. Ventana para reconocer el clic: **1 segundo**.
- El panel ocupa hasta la **mitad** del alto de la barra lateral.
- La salida de un agente no es confiable: un clic nunca ejecuta un programa (`open_clicked_path` sigue decidiendo lo que abre afuera), y sus textos van escapados en el aviso.
- Textos de la interfaz en inglés, como el resto de la app.
- Reusar lo existente (`UiCommand`, `push_toast`, `theme`, `icons::glyph_button`, `open_workspace_file`). Comentar solo el porqué que no es obvio.
- Commits: Conventional Commits, **sin ningún trailer o footer de atribución a IA** (ni `Co-Authored-By`, ni "Generated with"). Los commits son de Cesar.
- Cada tarea termina con `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings` y `cargo test --locked` en verde.
- Las pruebas a mano usan una instancia aislada (otro `HOME`, otro socket de Herdr, pantalla virtual) y agentes falsos, nunca los de Cesar.
- Antes de compilar o correr la suite completa: mirar `/proc/loadavg` y `free -m`.

## Review Focus

1. **GitDeck arranca, o el observador de un agente se reconecta, y ya hay uno esperando** → no avisa. Al arrancar todos pasan por `NoStatus` antes de conocerse su estado. *(Task 5: `what_was_already_waiting_does_not_notify`.)*
2. **Se vuelve con `Alt+Tab` con el aviso a la vista** → no cambia de pestaña. *(Task 5: `coming_back_without_a_click_changes_nothing`.)*
3. **El mensaje del agente trae `<b>`, `&`, un `-` al comienzo o miles de caracteres** → el aviso sale entero, sin formato ni opciones coladas. *(Task 6: `agent_text_is_only_text`.)*
4. **La ventana se minimizó con el agente a la vista** → no cuenta como visto y avisa. En `logic`, `input.focused` conserva el valor del último cuadro. *(Task 2: `a_hidden_window_is_not_in_front`.)*
5. **La ruta apunta a un archivo abierto con cambios sin guardar** → se va a la línea en ese mismo buffer, sin recargarlo. *(Task 8: `a_link_to_an_open_file_keeps_its_unsaved_edits`.)*

---

### Task 1: Validar el clic del aviso

Prueba suelta, sin código en el repo. Necesita un clic de Cesar.

- [ ] **Step 1:** Con GitDeck abierto y otra ventana delante, Cesar corre
  `notify-send --app-name GitDeck --hint string:desktop-entry:gitdeck --print-id --wait "GitDeck" "Click here"` y hace clic en el aviso.
  Expected: GitDeck viene al frente y el comando termina.
- [ ] **Step 2:** Lo corre otra vez y vuelve a GitDeck con `Alt+Tab`.
  Expected: el comando **no** termina; el aviso sigue en la bandeja.
- [ ] **Step 3:** Anotar el resultado en el ledger. Si falla alguno, `Open` no se construye en las Tasks 5 y 6: el aviso solo informa, y el README dice que se llega con `Ctrl+Shift+A`.

### Task 2: Seguir a los agentes con la ventana oculta

**Files:**
- Modify: `src/app.rs` (`logic`, `ui`), `src/app/agents.rs`

**Interfaces:**
- Produces: `fn window_in_front(viewport: &egui::ViewportInfo) -> bool` en `src/app/agents.rs`; `GitDeckApp::track_agents(&mut self, ctx: &egui::Context)`, llamado desde `logic`.

- [ ] **Step 1: Test que falla** — `a_hidden_window_is_not_in_front`: con `focused: Some(true)`, da `true` si no está oculta y `false` con `minimized: Some(true)` o con `occluded: Some(true)`; con `focused: Some(false)`, `false`.
- [ ] **Step 2:** `cargo test --locked --bin gitdeck a_hidden_window` → FAIL, no existe la función.
- [ ] **Step 3: Implementar.** `track_agents` agrupa `drain_herdr_events`, `poll_agent_activity` y `mark_visible_agents_seen`, que salen de `ui`. Las dos últimas reciben el resultado de `window_in_front(&ctx.input(|i| i.viewport().clone()))` en lugar de leer `i.focused`. `logic` corre antes de cada `ui`, así que con la ventana visible nada cambia.
- [ ] **Step 4:** Suite completa → PASS.
- [ ] **Step 5: A mano:** ventana aislada minimizada, un agente falso trabaja y termina; al restaurarla figura `done`, no `idle`.
- [ ] **Step 6: Commit** — `fix(agents): follow agents while the window is hidden`

### Task 3: Panel único

**Files:**
- Modify: `src/ui/sidebar.rs`, `src/herdr/model.rs`, `src/app/agents.rs`

**Interfaces:**
- Produces: `Terminal::waiting_detail(&self) -> Option<String>` en `model.rs`, con el texto que hoy arma `show_terminal_rows`; `pub(crate) struct TerminalList<'a> { pub agents: Vec<(&'a Terminal, String)>, pub terminals: Vec<(&'a Terminal, String)> }` y `pub(crate) fn terminal_list(repos, workspace, agents) -> TerminalList<'_>`, que reemplaza a `agents_overview` con sus mismos parámetros. El `String` es el lugar (repo o carpeta).

- [ ] **Step 1: Test que falla** — `agents_that_need_you_go_first_and_the_rest_stay_put`, en `sidebar.rs`: con `front` (working), `api` (done, más viejo), `api` (idle) y `web` (needs you), el orden es `web`, `api` viejo, `api` nuevo, `front`; si `front` pasa a done, el orden no cambia; una shell queda en `terminals`.
- [ ] **Step 2:** Correrlo → FAIL.
- [ ] **Step 3: Implementar.** Clave de orden: no te necesita, lugar, `created_ms`, dirección. `show_agents_panel` dibuja `AGENTS · n` y `TERMINALS · n` en un solo `ScrollArea` con alto máximo de la mitad del disponible; la fila suma `waiting_detail` debajo, en `STATUS_ERROR` y truncado. Se borran `show_repo_card_agents` y `show_terminal_rows`, con sus llamadas en las tarjetas; el contador queda. `agents_by_repo` deja de ordenar, porque ya nadie usa ese orden, y su test pasa a mirar solo la agrupación.
- [ ] **Step 4:** Suite completa → PASS (incluye `next_agent_goes_round_those_that_need_you_then_the_unseen_ones`).
- [ ] **Step 5: Commit** — `feat(ui): list every agent and terminal in one panel`

### Task 4: Estado en la pestaña

**Files:**
- Modify: `src/ui/mod.rs` (`AgentTabState.place: String`), `src/app/agents.rs`, `src/ui/diff_view.rs` (`show_tab_bar`)

**Interfaces:**
- Consumes: `terminal_list` (Task 3).
- Produces: `GitDeckApp::refresh_agent_places(&mut self)`, llamado al final de `regroup_agents` y al crear una pestaña; completa `place`.

- [ ] **Step 1: Implementar.** `show_tab_bar` recibe `herdr_terminals`. Las pestañas de agente llevan un círculo de radio 3,5 antes del título, con `agent_state_color`; `TEXT_MUTED` si `finished`. Las shells no. Al pasar el mouse: `place · programa · estado`, o `finished`.
- [ ] **Step 2:** Suite y clippy → PASS. No lleva test: es dibujo.
- [ ] **Step 3: A mano:** dos agentes falsos, uno `needs you` y otro trabajando, y una shell. El punto cambia con el estado, también en la pestaña que no está al frente.
- [ ] **Step 4: Commit** — `feat(ui): show the agent state on its tab`

### Task 5: Decidir los avisos

**Files:**
- Create: `src/app/notices.rs`

**Interfaces:**
- Consumes: `TerminalList.agents`, `Terminal::waiting_detail`.
- Produces:
  - `pub struct Notice { pub title: String, pub body: String }`
  - `pub enum NoticeAction { Show(Notice), Withdraw, Open(String) }`
  - `NoticeBoard::step(&mut self, agents: &[(&Terminal, String)], in_front: bool, closed: bool, now: Instant) -> Option<NoticeAction>`. `closed` es "el aviso se cerró sin que lo retiremos", una sola vez.

- [ ] **Step 1: Tests que fallan.**
  - `what_was_already_waiting_does_not_notify`: primera lista con uno en `NeedsYou` → nada; `NoStatus` → `NeedsYou` → nada; `Working` → `NeedsYou` → `Show`; lista vacía y después el mismo agente en `NeedsYou` → nada.
  - `only_an_unattended_window_notifies`: con `in_front`, `Working` → `Done` → nada, y tampoco avisa al perder el foco después.
  - `a_child_agent_notifies_only_when_it_needs_you`: con `parent`, `Done` → nada; `NeedsYou` → `Show`.
  - `one_notice_names_everyone_still_waiting`: `api` termina → `api · revisar login` / `Finished`; después `front` pasa a `NeedsYou` → `1 agent needs you · 1 finished`, con los dos nombres en el cuerpo. Si los dos siguen trabajando → `Withdraw`.
  - `a_click_opens_the_agent_in_either_order`: cierre y foco 0,3 s después → `Open`; foco y cierre 0,3 s después → `Open`; con varios, el primero en `NeedsYou`.
  - `coming_back_without_a_click_changes_nothing`: foco sin cierre → nada durante 1 s y después `Withdraw`; cierre y foco 5 s después → nada.
- [ ] **Step 2:** Correrlos → FAIL.
- [ ] **Step 3: Implementar.** Guarda el último estado por dirección, los que esperan desde que se perdió el foco, y los instantes de cierre y de foco. Al tomar el foco, la lista de los que esperan queda congelada hasta resolver el clic: ver al agente lo saca de `Done` enseguida. Una novedad repite el `Show`; que uno deje de esperar mientras quedan otros, no.
- [ ] **Step 4:** PASS.
- [ ] **Step 5: Commit** — `feat(agents): decide when an agent deserves a notice`

### Task 6: Mostrar los avisos

**Files:**
- Create: `src/notice_service.rs`
- Modify: `src/main.rs`, `src/app.rs`, `src/app/agents.rs`, `src/app/commands.rs`, `src/config.rs`, `src/ui/mod.rs`, `src/ui/sidebar.rs`, `src/ui/icons.rs`

**Interfaces:**
- Consumes: `NoticeBoard`, `NoticeAction` (Task 5); `track_agents` (Task 2).
- Produces: `NoticeHandle::start(ctx)`, `show(Notice)`, `withdraw()`, `try_recv() -> Option<NoticeEvent>`; `NoticeEvent { Closed, Failed(String) }`; `fn notice_args(notice: &Notice) -> Vec<String>`; `AppConfig.agent_notifications: bool` (`true`); `UiCommand::ToggleAgentNotifications`; `Glyph::Bell`.

- [ ] **Step 1: Test que falla** — `agent_text_is_only_text`: un cuerpo `<b>a</b> & b` sale como `&lt;b&gt;a&lt;/b&gt; &amp; b`; título y cuerpo van después de `--`; un detalle de 5000 caracteres se corta en 200 con `…`; los saltos de línea pasan a espacios.
- [ ] **Step 2:** Correrlo → FAIL.
- [ ] **Step 3: Implementar el servicio** con el molde de `docker_service.rs`. Un hilo atiende los pedidos y otro espera al proceso. `Show` con un aviso abierto lo cierra, espera a que su proceso termine (2 s como máximo; después lo mata) y lanza el nuevo. Un cierre pedido por GitDeck no emite `Closed`. Si `notify-send` no arranca o devuelve error, `Failed` una sola vez y los `show` siguientes no hacen nada. Al cerrar GitDeck se retira el aviso.
- [ ] **Step 4: Conectar.** `track_agents` llama a `step` después de actualizar los estados. Con avisos apagados no se llama a `show`, y apagarlos retira el abierto. `Open` llama a `open_agent_tab`. `Failed` va a `push_toast`. La campana va en el encabezado `AGENTS`: `ACCENT` si están encendidos, `TEXT_MUTED` si no, tooltip `Desktop notices when an agent needs you or finishes`.
- [ ] **Step 5:** Suite completa → PASS.
- [ ] **Step 6: A mano,** en la instancia aislada, con un `notify-send` falso en el `PATH` que registra sus argumentos y termina cuando se le pide: aviso con la ventana sin foco y minimizada, reemplazo, retiro al volver, campana apagada y `notify-send` ausente. El clic real queda para el recorrido final.
- [ ] **Step 7: Commit** — `feat(agents): notify on the desktop when an agent needs you or finishes`

### Task 7: Reconocer rutas relativas y su línea

**Files:**
- Modify: `src/ui/term_text.rs`, `src/ui/agent_term.rs`, `src/ui/agent_view.rs`, `src/ui/mod.rs`, `src/app/agents.rs`, `src/app/commands.rs`

**Interfaces:**
- Consumes: `refresh_agent_places` (Task 4), que ahora completa también `link_roots`.
- Produces: `pub struct PathLink { pub text: String, pub line: Option<usize> }`; `path_candidates_at(line: &[char], col: usize) -> Vec<PathLink>`; `fn resolve_link(text: &str, roots: &[PathBuf]) -> Option<PathBuf>`; `AgentTabState.link_roots: Vec<PathBuf>` (carpeta de trabajo, raíz del repo, workspace, sin repetidas); `show_terminal(ui, term, address, roots, font_size)`; `take_clicked_path() -> Option<(PathBuf, Option<usize>)>`; `UiCommand::OpenPath { path: PathBuf, line: Option<usize> }`.

- [ ] **Step 1: Tests que fallan.**
  - `relative_paths_and_their_line_are_found`: `src/a.rs`, `./a.rs`, `../b/c.rs:12`, `src/a.rs:12:5`, `src/a.rs:12-20`, `src/a.rs#L12`, `(src/a.rs:12)`, `Update(src/a.rs)` y `see src/a.rs:12.` dan texto y línea; `main.rs` se propone; `src`, `test` y `and` no.
  - `a_relative_path_wrapped_in_two_rows_is_one_link`: mismo caso que `wrapped_link_is_found_from_either_row_and_reversed_drag_copies_in_order`, con `src/app/agents.rs:12`.
  - `relative_paths_are_looked_up_in_order`: con un directorio temporal, gana la carpeta de trabajo sobre el repo y el repo sobre el workspace; una absoluta ignora las carpetas.
  - Los tests actuales de rutas siguen iguales, adaptados a `PathLink`.
- [ ] **Step 2:** Correrlos → FAIL.
- [ ] **Step 3: Implementar.** Una relativa no admite espacios sin escapar y necesita `/` o una extensión. `trim_line_suffix` pasa a `split_position(text: &str) -> (&str, Option<usize>)`. Sigue siendo enlace solo lo que existe en disco. `OpenPath` conserva por ahora el comportamiento externo e ignora `line`.
- [ ] **Step 4:** Suite completa → PASS.
- [ ] **Step 5: Commit** — `feat(terminal): recognize relative paths and line numbers`

### Task 8: Abrir en GitDeck, en la línea

**Files:**
- Modify: `src/app.rs` (`open_workspace_file`), `src/app/tabs.rs`, `src/app/commands.rs`, `src/app/worker_events.rs`, `src/ui/mod.rs`, `src/ui/editor_view.rs`

**Interfaces:**
- Consumes: `UiCommand::OpenPath { path, line }` (Task 7).
- Produces: `OpenTab.goto_line: Option<usize>` (desde 1); `fn line_start(text: &str, line: usize) -> (usize, usize)` en `editor_view.rs`: índice de **carácter** donde empieza la línea y su fila desde 0, con tope en la última; `OpenTab::go_to_line(&mut self, line: usize)`; `fn workspace_relative(workspace: &Path, path: &Path) -> Option<String>`, que compara rutas canónicas.

- [ ] **Step 1: Tests que fallan.**
  - `line_start_counts_characters_and_stops_at_the_last_line`: con `"añb\ncd\nef"`, línea 2 → `(4, 1)`; línea 99 → `(7, 2)`; línea 0 → `(0, 0)`.
  - `a_line_is_reached_once_the_file_loads`: con `ctx.run_ui`, una pestaña sin editor conserva `goto_line`; cuando lo tiene, el cursor queda en el índice de la línea y `goto_line` en `None`.
  - `a_link_to_an_open_file_keeps_its_unsaved_edits`: `go_to_line` en una pestaña en `Diff` con editor modificado → modo `Edit`, mismo texto, `is_dirty()` y sin recarga pendiente.
  - `only_paths_inside_the_workspace_open_here`: `ws/../otro/a.rs` → `None`; `ws/repo/../repo/a.rs` → `repo/a.rs`.
- [ ] **Step 2:** Correrlos → FAIL.
- [ ] **Step 3: Implementar.** `OpenPath` con un archivo dentro del workspace llama a `open_workspace_file` con la línea; sin línea respeta la regla de Markdown del árbol. Carpetas, archivos de afuera y binarios que no son imagen siguen por `WorkerRequest::OpenPath`. Si el archivo ya no existe, sale el error de `open_clicked_path`. En el editor no hay ajuste de línea: el desplazamiento es fila por alto de fila, dejando la línea a un 35 % del alto. Al llegar, el editor toma el teclado. Si el archivo carga sin editor, `goto_line` se descarta.
- [ ] **Step 4:** Suite completa → PASS.
- [ ] **Step 5: A mano:** desde una terminal aislada, `echo src/a.rs:150` y clic, con el archivo cerrado, abierto en `Diff` y abierto con cambios.
- [ ] **Step 6: Commit** — `feat(terminal): open clicked files in GitDeck at their line`

### Task 9: Documentos y recorrido final

**Files:**
- Modify: `README.md`, `docs/herdr-integration.md`

- [ ] **Step 1:** `README.md`: en `Herdr Agents`, la lista única, el punto en la pestaña y los avisos con su campana; en `Integrated Terminals`, los clics en rutas. `docs/herdr-integration.md`: los eventos se atienden en `logic`, qué transiciones avisan y por qué `NoStatus` no.
- [ ] **Step 2:** Suite completa → PASS.
- [ ] **Step 3: Con Cesar:** un aviso real con GitDeck minimizado, clic, y vuelta con `Alt+Tab`.
- [ ] **Step 4: Commit** — `docs: describe the agent panel, notices and file links`
