# Integración Herdr en GitDeck — plan de implementación

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** GitDeck muestra en vivo los agentes de Herdr de cada repo/worktree y permite leerlos, escribirles, interrumpirlos, abrirlos en Herdr y lanzar nuevos.

**Architecture:** Módulo de librería `src/herdr/` (modelo puro, endpoint, cliente JSON-RPC por socket Unix, armado de comandos `herdr-app`) + un servicio en hilo dentro del binario (`src/herdr_service.rs`) que habla con la UI por `mpsc` como `src/worker.rs`. La UI suma indicador en la barra de estado, sección de agentes en la tarjeta de repo, un modal y una pestaña Agente.

**Tech Stack:** Rust 2024, eframe/egui 0.38, `serde`/`serde_json` (ya en `Cargo.toml`), std `UnixStream`.

**Spec:** `docs/superpowers/specs/2026-12-11-herdr-integration-design.md` · Contrato: `docs/herdr-integration.md` · API de referencia: `github.com/herdrdev/herdr-core` `schema/hc.openrpc.json` y `schema/README.md` (commit `fd5e917`).

## Global Constraints

- **Sin dependencias nuevas** en `Cargo.toml`. Sin runtime async.
- Protocolo: JSON-RPC 2.0, un mensaje por línea, modo plano; `hello {generation: 1}`.
- El único label que GitDeck escribe es `herdr.seen`.
- Nunca arrancar/detener el core de hc. Nunca escribir/interrumpir sin acción explícita del usuario.
- Sin Herdr (sin socket, sin `herdr-app` en PATH) GitDeck funciona igual y no gasta CPU (backoff 2 s → 30 s).
- Solo terminales locales `live` (dirección sin `/`).
- Duda sobre Herdr → leer los repos de Herdr (clon de solo lectura), no adivinar; si algo difiere del contrato, actualizar `docs/herdr-integration.md`.
- Commits: Conventional Commits (`feat(herdr): …`), **sin ningún trailer o footer de atribución a IA** (ni `Co-Authored-By`, ni "Generated with").
- Antes de builds/tests pesados: chequear carga/memoria (`/proc/loadavg`, `free -m`); si la máquina está cargada, esperar o avisar.
- Código: reusar lo existente (toasts, modales, `theme`, `icons`), sin comentarios que repitan el código.

## Review Focus

1. **Herdr ausente al arrancar o que se cae** → GitDeck arranca normal, indicador "desconectado", reintenta con backoff sin bucle caliente. *(Task 3: test de `backoff_delay`.)*
2. **El core se reinicia** (`seq` vuelve a empezar) → snapshot nuevo reemplaza todo, sin terminales fantasma. *(Task 1: test `snapshot_replaces_previous_state`.)*
3. **Prefijos engañosos de ruta** (`/w/app` vs `/w/app-api`, barra final) → nunca asociar al repo equivocado. *(Task 1: test `repo_for_respects_path_components`.)*
4. **Core más nuevo** con tipos de evento o campos desconocidos → se ignoran sin romper. *(Task 1: test `unknown_event_and_fields_are_ignored`.)*
5. **Muchos agentes trabajando** → la pantalla solo se relee con la pestaña visible y en `working`, cada 2 s. *(Task 5: test `needs_screen_refresh`.)*

---

### Task 1: Modelo de Herdr (tipos, estados, eventos, mapeo a repos)

**Files:**
- Create: `src/herdr/mod.rs`, `src/herdr/model.rs`
- Modify: `src/lib.rs` (agregar `pub mod herdr;`)
- Test: `#[cfg(test)] mod tests` dentro de `src/herdr/model.rs`

**Interfaces:**
- Produces (todo `pub` en `gitdeck::herdr::model`):
  - `struct Terminal { address: String, name: Option<String>, title: Option<String>, cwd: String, state: String, status: Option<Status>, reported: bool, turn: u64, labels: BTreeMap<String, String>, foreground: Option<Foreground> }` — `Deserialize`, `Clone`, `Debug`; todos los campos opcionales con `#[serde(default)]`, campos extra ignorados.
  - `struct Status { state: String, kind: Option<String>, msg: Option<String>, progress: Option<u8> }`
  - `struct Foreground { pid: i32, name: String, cwd: String }`
  - `enum AgentState { NeedsYou, Working, Done, Idle, NoStatus }` con `fn severity(self) -> u8` (NeedsYou 4 … NoStatus 0).
  - `impl Terminal { fn agent_state(&self) -> AgentState; fn work_dir(&self) -> &str; fn display_name(&self) -> &str; fn seen_turn(&self) -> Option<u64>; fn is_local_live(&self) -> bool }`
  - `enum Notification { Event { seq: u64, kind: String, terminal: Option<String>, data: serde_json::Value }, Heartbeat { seq: u64 }, Missed { seq: u64, terminals: Vec<Terminal> } }`
  - `fn parse_notification(msg: &serde_json::Value) -> Option<Notification>`
  - `struct HerdrModel` con `fn from_snapshot(seq: u64, terminals: Vec<Terminal>) -> Self`, `fn apply(&mut self, n: Notification) -> bool` (true si cambió algo), `fn live(&self) -> Vec<Terminal>` (solo `is_local_live`, orden por `address`).
  - `fn repo_for<'a>(dir: &Path, roots: &'a [PathBuf]) -> Option<&'a Path>`

- [ ] **Step 1: Tests que fallan** en `src/herdr/model.rs`:
  - `agent_state_rules`: `status.state` `blocked`/`error` → `NeedsYou`; `working` → `Working`; `idle` con `turn 3` y label `herdr.seen=2` → `Done`; con `herdr.seen=3` → `Idle`; sin label → `Idle`; `status: None` → `NoStatus`.
  - `work_dir_prefers_foreground`: `foreground.cwd` gana sobre `cwd`; sin foreground usa `cwd`.
  - `display_name_fallbacks`: `title` → `name` → `address` (strings vacíos cuentan como ausentes).
  - `snapshot_replaces_previous_state`: modelo con `t1,t2`; `apply(Missed{seq:5, terminals:[t3]})` → `live()` = `[t3]`; luego `Event{seq:4,…}` se descarta (devuelve false).
  - `events_update_terminals`: `created` agrega; `status` reemplaza `status` (y `null` lo limpia); `turn` → `turn`; `labels` reemplaza el mapa; `foreground` (objeto o null); `title`; `finished` → `state="finished"`, sale de `live()`; `removed` borra; `restarted` reemplaza el record.
  - `unknown_event_and_fields_are_ignored`: tipo `"doc"`/`"nuevo"` → `apply` false sin panic; JSON de terminal con campos extra deserializa.
  - `remote_terminals_are_not_live`: `address "rohan/t7"` no aparece en `live()`.
  - `repo_for_respects_path_components`: roots `[/w/app, /w/app-api, /w/app/wt]`; `/w/app-api/src` → `/w/app-api`; `/w/app/wt/x` → `/w/app/wt`; `/w/app/` → `/w/app`; `/w/other` → None.
  - `parse_notification_shapes`: `{"method":"event","params":{"seq":42,"type":"status","terminal":"t7","data":{}}}`, `heartbeat`, `missed` con `terminals`; un mensaje con `id` → None.
- [ ] **Step 2:** `cargo test --lib herdr::model` → FAIL (no compila: módulo inexistente).
- [ ] **Step 3: Implementar** los tipos y funciones de arriba. `repo_for` compara con `Path::starts_with` (por componentes) y elige la raíz más larga; no canoniza (eso lo hace quien llama). `apply` sigue la tabla "Events" de `herdr-core/schema/README.md`; descarta `Event` con `seq` ≤ el último aplicado.
- [ ] **Step 4:** `cargo test --lib herdr::model` → PASS.
- [ ] **Step 5: Commit** `feat(herdr): add Herdr terminal model and repo mapping`.

### Task 2: Endpoint y cliente JSON-RPC

**Files:**
- Create: `src/herdr/endpoint.rs`, `src/herdr/client.rs`
- Test: unit en `endpoint.rs`; integración `tests/herdr_client.rs` (un solo archivo, `UnixListener` falso en un hilo)

**Interfaces:**
- Consumes: `Terminal`, `Notification`, `parse_notification` (Task 1).
- Produces:
  - `endpoint::resolve_socket(env: &dyn Fn(&str) -> Option<String>, uid: u32, home: &Path, exists: &dyn Fn(&Path) -> bool) -> Option<PathBuf>` — orden: `HC_SOCKET` (sin chequear existencia); `$XDG_RUNTIME_DIR/herdr-core/default.sock`; `/run/user/<uid>/herdr-core/default.sock`; `<home>/.local/state/herdr-core/default/default.sock`; el primero que `exists`.
  - `endpoint::current_uid() -> u32` (via `std::os::unix::fs::MetadataExt` sobre `/proc/self`, sin libc).
  - `client::RpcError { code: i64, message: String, kind: Option<String>, hint: Option<String> }`
  - `client::ClientError { Io(std::io::Error), Rpc(RpcError), Protocol(String) }` (+ `Display`)
  - `client::Connection::connect(path: &Path) -> Result<Connection, ClientError>` (hace `hello {generation:1}`; guarda `core_version: Option<String>` del resultado si viene)
  - `Connection::call(&mut self, method: &str, params: serde_json::Value) -> Result<serde_json::Value, ClientError>` (ids incrementales; ignora líneas sin `id`)
  - `Connection::subscribe(self) -> Result<(u64, Vec<Terminal>, EventStream), ClientError>`
  - `EventStream::next(&mut self) -> Result<Notification, ClientError>` — read timeout 45 s (heartbeat cada 15 s); timeout = conexión muerta.

- [ ] **Step 1: Tests que fallan.**
  - Unit `resolve_order`: con `HC_SOCKET=/x.sock` → `/x.sock`; sin él y `XDG_RUNTIME_DIR=/r` existiendo `/r/herdr-core/default.sock` → ese; sin XDG y existiendo `/run/user/1000/...` → ese; nada existe → None.
  - Integración `tests/herdr_client.rs`:
    - `handshake_and_call`: el servidor falso responde `hello` y `terminal.list` → `call` devuelve el `result`.
    - `rpc_error_carries_kind`: respuesta `{"code":-32000,"message":"no terminal t9","data":{"kind":"not_found","hint":"h"}}` → `ClientError::Rpc` con `kind == Some("not_found")`, `hint == Some("h")`.
    - `unsupported_generation_is_reported`: `hello` responde error `kind: "unsupported_generation"` → `connect` devuelve `Rpc` con ese kind.
    - `subscribe_then_events`: snapshot `{seq: 3, terminals:[…]}` y luego una notificación `status` → `next()` la devuelve.
- [ ] **Step 2:** `cargo test herdr` → FAIL.
- [ ] **Step 3: Implementar.** Leer con `BufReader::read_line`; escribir con `writeln!` + flush. Verificar en el schema el nombre exacto de los campos del resultado de `events.subscribe` antes de mapear.
- [ ] **Step 4:** `cargo test herdr` → PASS. Anotar el tiempo de la suite.
- [ ] **Step 5: Commit** `feat(herdr): add hc socket client`.

### Task 3: Servicio en hilo + comandos de herdr-app

**Files:**
- Create: `src/herdr/herdr_app.rs` (lib, puro), `src/herdr_service.rs` (bin)
- Modify: `src/main.rs` (`mod herdr_service;`)
- Test: unit en `herdr_app.rs` y en `herdr_service.rs`

**Interfaces:**
- Consumes: Tasks 1–2.
- Produces:
  - `herdr_app::focus_args(address: &str) -> Vec<String>` → `["do","pane.focus","{\"terminal\":\"t7\"}"]`
  - `herdr_app::launch_args(space: Option<&str>, name: &str, folder: &Path, argv: &[String], task: Option<&str>) -> Vec<String>` → `tab.new` con `space`,`folder`,`argv`,`task` si hay espacio; si no `space.new` con `name`,`folder`,`argv`,`task` (omitir `task` vacío).
  - `herdr_app::find_space(ls_output: &str, name: &str) -> Option<String>` — formato de `herdr-app ls` **a verificar**: con una ventana de Herdr abierta, capturar `herdr-app ls` en `tests/fixtures/herdr_app_ls.txt` y escribir el parser contra eso.
  - `herdr_service::ConnState { Connecting, Disconnected, Connected { version: Option<String> }, Incompatible, Denied }`
  - `herdr_service::HerdrRequest { Read { address: String, lines: u32 }, Send { address: String, text: String, force: bool }, Interrupt { address: String }, MarkSeen { address: String, turn: u64 }, FocusInHerdr { address: String }, LaunchAgent { repo_name: String, folder: PathBuf, argv: Vec<String>, task: Option<String> } }`
  - `herdr_service::HerdrEvent { Conn(ConnState), Terminals(Vec<Terminal>), Screen { address: String, text: String, complete: bool, why: Option<String> }, SendBlocked { address: String, text: String, msg: Option<String> }, Done { address: Option<String>, label: String }, Error(String) }`
  - `herdr_service::HerdrHandle::start(ctx: egui::Context) -> HerdrHandle`, `fn request(&self, r: HerdrRequest)`, `fn try_recv(&self) -> Option<HerdrEvent>`
  - `herdr_service::backoff_delay(attempt: u32) -> Duration` — 2, 4, 8, 16, 30, 30… s.

- [ ] **Step 1: Tests que fallan:** `focus_args_json`, `launch_uses_tab_when_space_exists`, `launch_uses_space_new_otherwise`, `launch_omits_empty_task`, `find_space_by_name` (contra el fixture), `backoff_delay_caps_at_30s`.
- [ ] **Step 2:** `cargo test` (solo esos) → FAIL.
- [ ] **Step 3: Implementar.**
  - Hilo de eventos: `resolve_socket` → `connect` → `subscribe` → `HerdrModel`; tras cada `apply` que cambió, `Terminals(model.live())` + `ctx.request_repaint()`. Error/EOF → `Conn(Disconnected)`, dormir `backoff_delay`, reintentar; `unsupported_generation` → `Incompatible` (reintentar cada 30 s por si actualizan); `denied` → `Denied`.
  - Cada `HerdrRequest` corre en su propio hilo corto con su propia `Connection`: `Read` → `terminal.read {terminal, lines}`; `Send` → `terminal.send {terminal, text, force}`, y si el error tiene `kind == "blocked"` y `!force` → `SendBlocked` (con `status.msg` del modelo); `Interrupt` → `terminal.interrupt`; `MarkSeen` → `terminal.label {terminal, labels: {"herdr.seen": turn}}`.
  - `FocusInHerdr`/`LaunchAgent` → `std::process::Command::new("herdr-app")` en hilo; `LaunchAgent` primero `herdr-app ls` + `find_space`. Errores RPC → `Error("<message> — <hint>")` (`unavailable` → "esperando su nuevo shell"). Salida de error no vacía o binario ausente → `Error(stderr)`; si contiene `no Herdr window` → `Error("Abrí Herdr para usar esta acción")`.
- [ ] **Step 4:** tests → PASS; `cargo build` sin warnings nuevos.
- [ ] **Step 5: Commit** `feat(herdr): add background Herdr service`.

### Task 4: Barra de estado, tarjeta de repo y modal "Nuevo agente"

**Files:**
- Modify: `src/app.rs` (campo `herdr: HerdrHandle`, `herdr_conn: ConnState`, `herdr_terminals: Vec<Terminal>`; drenar eventos en `ui()` junto a `drain_worker_events`; `show_status_bar`), `src/ui/mod.rs` (`UiCommand::OpenAgent { address: String }`, `UiCommand::OpenNewAgentModal(PathBuf)`, `UiCommand::LaunchAgent { repo_root: PathBuf, argv: Vec<String>, task: Option<String> }`), `src/ui/sidebar.rs` (`show_repo_card_header`, nueva `show_repo_card_agents`), `src/ui/modals.rs` (variante de `ModalState` para nuevo agente)
- Test: `agents_by_repo` unit en `src/app.rs` o junto a la función

**Interfaces:**
- Consumes: `HerdrHandle`, `HerdrEvent`, `ConnState` (Task 3); `Terminal`, `AgentState`, `repo_for` (Task 1).
- Produces: `fn agents_by_repo(terminals: &[Terminal], roots: &[PathBuf]) -> HashMap<PathBuf, Vec<Terminal>>` — canoniza `work_dir()` (si falla, usa la ruta tal cual), ordena por `severity` desc y luego `reported` primero.

- [ ] **Step 1: Test que falla** `agents_by_repo_groups_and_orders`: dos repos, terminales con `NeedsYou`, `Working`, y una `reported:false` → cada repo recibe las suyas, `NeedsYou` primero, la no-reportada al final; terminal fuera de todo repo no aparece.
- [ ] **Step 2:** → FAIL. **Step 3:** implementar la función.
- [ ] **Step 4: UI** (sin tests):
  - Barra de estado: `Herdr ●` (verde conectado, gris desconectado, ámbar incompatible/sin permiso) + `N agentes · M te necesitan` (M = `NeedsYou`; solo `reported`). Tooltip con `version`.
  - Header de tarjeta: badge con cantidad de agentes `reported`, color del peor estado; botón `+ agente` → `OpenNewAgentModal`.
  - Sección `AGENTES` (solo si hay): fila con punto de color, `display_name`, `foreground.name`; si `NeedsYou` y hay `kind`/`msg`, segunda línea tenue (`pide permiso: <msg>`). No-reportadas atenuadas al final. Click → `OpenAgent`.
  - Modal: programa (default `claude`, separado por espacios a `argv`), primer mensaje opcional → `LaunchAgent` → `HerdrRequest::LaunchAgent { repo_name, folder: repo_root, … }`.
  - `HerdrEvent::Error`/`Done` → `push_toast`.
- [ ] **Step 5:** `cargo test` → PASS; correr la app con Herdr abierto y cerrado (ver Task 6) para ver que no rompe.
- [ ] **Step 6: Commit** `feat(herdr): show agents per repo and launch new ones`.

### Task 5: Pestaña Agente

**Files:**
- Create: `src/ui/agent_view.rs`
- Modify: `src/ui/mod.rs` (`OpenTab` gana `agent: Option<AgentTabState>`; comandos `AgentSend { address, text, force }`, `AgentInterrupt(String)`, `AgentFocusInHerdr(String)`), `src/ui/diff_view.rs` (`show_central_area` delega a `agent_view::show_agent_tab` cuando `tab.agent.is_some()`), `src/app.rs` (abrir/enfocar por `address`, refresco, seen, confirmación de bloqueado vía `ModalState`)
- Test: unit en `src/ui/agent_view.rs`

**Interfaces:**
- Consumes: Tasks 1, 3, 4.
- Produces:
  - `struct AgentTabState { address: String, screen: String, complete: bool, why: Option<String>, draft: String, sending: bool, last_read: Option<Instant>, seen_written: Option<u64>, finished: bool }`
  - `fn needs_screen_refresh(visible: bool, state: AgentState, since_last: Option<Duration>) -> bool` — true si visible y (nunca leído, o `Working` y ≥ 2 s).
  - `fn seen_to_write(t: &Terminal, already_written: Option<u64>) -> Option<u64>` — `Some(turn)` si `turn > seen` o falta el label, y `already_written != Some(turn)`.
  - Restricción: una pestaña de agente se identifica por `address`; **no** agregar variantes a `git::DiffSource`.

- [ ] **Step 1: Tests que fallan:** `needs_screen_refresh` (no visible → false; visible sin lectura → true; `Working` 1 s → false, 2 s → true; `Idle` 10 s → false) y `seen_to_write` (turn 3 seen 2 → Some(3); seen 3 → None; sin label turn 0 → Some(0); ya escrito 3 → None).
- [ ] **Step 2:** → FAIL. **Step 3:** implementar ambas.
- [ ] **Step 4: UI y cableado:**
  - Encabezado: nombre, estado (y `kind`/`msg`/`progress`), carpeta, `foreground.name`, turno.
  - Pantalla: `screen` en monoespaciado, solo lectura, scroll; si `!complete`, nota con `why`.
  - Pedir `Read{lines:200}` al abrir, en eventos `status`/`turn`/`title` de esa terminal, y cuando `needs_screen_refresh`; `request_repaint_after(2 s)` solo mientras haga falta.
  - `Enviar` (Ctrl+Enter también) → `Send{force:false}`; `sending` hasta `Done`/`Error`/`SendBlocked`. `SendBlocked` → modal "Está esperando: <msg>. ¿Responder igual?" → `Send{force:true}`.
  - `Interrumpir` → `Interrupt`; `Abrir en Herdr` → `FocusInHerdr`.
  - Seen: si pestaña activa y `ctx.input(|i| i.focused)`, `seen_to_write` → `MarkSeen` y guardar en `seen_written`.
  - Terminal que sale de `live()` → `finished = true`, se conserva la última pantalla y aviso "terminó".
- [ ] **Step 5:** `cargo test` → PASS.
- [ ] **Step 6: Commit** `feat(herdr): add agent tab`.

### Task 6: Verificación manual y documentación

**Files:**
- Modify: `README.md` (feature "Herdr agents" en Features), `docs/herdr-integration.md` (formato real de `herdr-app ls`, cualquier diferencia encontrada)

- [ ] **Step 1:** `cargo build --release` (chequear carga antes).
- [ ] **Step 2: Sin Herdr:** `HC_SOCKET=/tmp/nada.sock ./target/release/gitdeck <workspace>` → abre normal, indicador gris, CPU en reposo (`top` < 2 %).
- [ ] **Step 3: Con Herdr:** abrir `herdr-app`, lanzar un agente desde GitDeck en un repo → aparece en Herdr (pestaña del espacio del repo) y en la tarjeta; estados cambian en vivo; pestaña Agente lee pantalla, envía, interrumpe, "Abrir en Herdr" enfoca; tras mirarlo, Herdr deja de mostrarlo como "done".
- [ ] **Step 4:** `hc server restart` con GitDeck abierto → se reconecta solo, sin agentes duplicados.
- [ ] **Step 5:** actualizar README y contrato; **Commit** `docs(herdr): document Herdr integration`.
