# Contrato GitDeck ↔ Herdr

GitDeck es cliente de **herdr-core** (`hc`). Este documento fija qué parte de
Herdr usamos, de dónde sale cada dato y cómo re-verificarlo cuando Herdr cambie.
Ante cualquier duda, la fuente de verdad son los repos de Herdr, no este archivo.

## Fuentes revisadas

| Repo | Commit | Qué miramos |
|---|---|---|
| [herdrdev/herdr-core](https://github.com/herdrdev/herdr-core) | `fd5e917` (2026-12-11) | `schema/hc.openrpc.json` (API v0.1.23), `schema/released.openrpc.json`, `schema/README.md`, `docs/security.md` |
| [herdrdev/herdr-app](https://github.com/herdrdev/herdr-app) | `b0e6d7d` (2026-12-11) | `docs/labels.md`, `docs/commands.md` |
| [herdrdev/herdr](https://github.com/herdrdev/herdr) | `fc0f99a` (2026-12-05) | TUI; no la usamos directamente |

`hc` instalado al momento del diseño: 0.1.21. Protocolo: **generación 1**.
Verificado el 2026-12-11 contra ese core real (`hello` + `events.subscribe`): los
campos de `Terminal` que usamos están presentes.

## Garantía de compatibilidad (por qué esto es estable)

`herdr-core/schema/README.md`: la API "solo crece". `released.openrpc.json` es la
API publicada y un test de Herdr falla ante cualquier cambio que rompa a un
cliente (método/param/campo quitado, input requerido nuevo, etc.). Un quiebre real
exige una **nueva generación de protocolo**. Por eso GitDeck:

- Manda `hello {generation: 1}` y se desactiva si recibe el error
  `unsupported_generation`.
- Ignora campos y tipos de evento desconocidos.
- No depende de la salida de texto del CLI `hc`.

## Conexión

- Socket Unix, JSON-RPC 2.0, **un mensaje por línea** (modo plano).
- Endpoint (`herdr-core/docs/security.md`, "State and endpoints"):
  1. `HC_SOCKET`
  2. `$XDG_RUNTIME_DIR/herdr-core/<session>.sock`
  3. `/run/user/<uid>/herdr-core/<session>.sock`
  4. `~/.local/state/herdr-core/<session>/<session>.sock`
  Sesión por defecto: `default`. **No soportado:** override `socket` en
  `~/.config/herdr-core/config.toml`.
- Errores: `{"code":-32000,"message":…,"data":{"kind":…,"hint":…}}`; `kind` es estable.

## Métodos de hc que usamos

| Método | Para qué | Params usados |
|---|---|---|
| `hello` | handshake / generación | `generation` |
| `events.subscribe` | snapshot + cambios en vivo | (ninguno: todas las terminales) |
| `terminal.list` | snapshot puntual si hace falta | — |
| `terminal.read` | pantalla en texto → `{text, complete, how, why}` | `terminal`, `lines` |
| `terminal.send` | mandar un mensaje (pega + Enter); con el programa `blocked` falla con `kind: blocked` salvo `force` | `terminal`, `text` |
| `terminal.interrupt` | botón Interrumpir | `terminal` |
| `terminal.read` (watcher) | pantalla de la pestaña visible cada 250 ms por una conexión fija; emite solo cambios | `terminal`, `lines` |
| `terminal.keys` | botones de teclas (↑ ↓ ← → Enter Esc Tab) para menús y diálogos | `terminal`, `keys` |
| `terminal.label` | escribir `herdr.seen` | `terminal`, `labels` |

Campos de `Terminal` que leemos: `address`, `name`, `title`, `cwd`,
`foreground.cwd`, `foreground.name`, `state`, `status` (objeto
`{state, app, kind, msg, title, progress}` o null), `reported`, `turn`, `labels`.

## Eventos

Notificaciones `{"method":"event","params":{seq,type,terminal,data}}`, más
`heartbeat` (cada 15 s) y `missed` (snapshot nuevo; descartar eventos con
`seq` ≤ el del snapshot). `seq` se reinicia con cada proceso del core.
Tabla de cómo aplicar cada tipo: `herdr-core/schema/README.md`, sección "Events".

## Estado del agente y label compartido

- `status` es lo que el programa reporta por **OSC 7501**; hc nunca lo infiere.
  Programas que no reportan → `status: null`.
- Convención `herdr.seen=<turn>` (`herdr-app/docs/labels.md`): "terminado" si
  `turn > herdr.seen`; escribirlo solo para subirlo, una vez por turno, cuando el
  agente está realmente a la vista. GitDeck no escribe ningún otro label.
- **Carpeta del workspace como raíz.** Además de los repos, la carpeta abierta en
  GitDeck es una raíz más: un agente orquestador corriendo en la carpeta padre (que
  no es repo) aparece en la tarjeta del workspace, arriba de los repos. El modal de
  nuevo agente deja elegir cualquier carpeta; Herdr usa el espacio cuyo `folder`
  coincide o crea uno con el nombre del repo o de la carpeta.
- **Claude Code no reporta OSC 7501** (verificado el 2026-12-11: `status` null,
  `turn 0`). GitDeck cuenta como agente a toda terminal que reporta estado o cuyo
  programa (`foreground.name` o `argv[0]`) es un agente conocido (`KNOWN_AGENTS` en
  `src/herdr/model.rs`), y relee cada 2 s la pantalla de los que no reportan mientras
  su pestaña está activa. Si Herdr suma una integración de estado para Claude,
  esto sigue funcionando y pasa a mostrar working/done.

## Acciones de ventana (herdr-app)

No existen en hc; se ejecutan con el CLI (`herdr-app commands` lista todas):

| Acción GitDeck | Comando |
|---|---|
| Abrir en Herdr | `herdr-app do pane.focus '{"terminal":"t7"}'` |
| Nuevo agente (espacio del repo existe) | `herdr-app do tab.new '{"space":…,"folder":…,"argv":[…],"task":…}'` |
| Nuevo agente (no existe) | `herdr-app do space.new '{"name":…,"folder":…,"argv":[…],"task":…}'` |
| Buscar el espacio | `herdr-app ls` |

Sin ventana abierta, `herdr-app` falla con `no Herdr window at ~/.config/herdr-app/herdr-app.sock`.

**Formato de `herdr-app ls`** (JSON; lo arma `world()` en `herdr-app/src/window.rs`):
`{"spaces": [{"id", "name", "folder", "machine", "active", "tabs": [...]}], "recent": [...]}`.
GitDeck busca el espacio del repo por `folder` y, si no hay, por `name`, solo entre
los locales (`machine` vacío). Fixture de prueba: `tests/fixtures/herdr_app_ls.json`.

## Dónde está cada cosa en GitDeck

| Pieza | Archivo |
|---|---|
| Tipos, estados, eventos, mapeo a repos | `src/herdr/model.rs` |
| Endpoint del socket | `src/herdr/endpoint.rs` |
| Cliente JSON-RPC | `src/herdr/client.rs` |
| Argumentos de `herdr-app` y lectura de `ls` | `src/herdr/herdr_app.rs` |
| Hilos de conexión y pedidos | `src/herdr_service.rs` |
| UI: tarjeta, barra, pestaña | `src/ui/sidebar.rs`, `src/app.rs`, `src/ui/agent_view.rs` |

## Cuando Herdr cambie: cómo re-verificar

1. Clonar (solo lectura) los tres repos y comparar contra los commits de arriba:
   ```bash
   git -C herdr-core diff fd5e917 -- schema/ docs/security.md
   git -C herdr-app diff b0e6d7d -- docs/labels.md docs/commands.md
   ```
2. Si cambió `schema/released.openrpc.json`, revisar los métodos de la tabla.
   Si aparece una generación de protocolo nueva, GitDeck mostrará
   "versión incompatible" hasta adaptarlo.
3. Revisar `CHANGELOG.md` de herdr-core y herdr-app.
4. Actualizar commits/versión de este archivo.

Un core corriendo también devuelve su API con `hc schema` o el método `rpc.discover`.
