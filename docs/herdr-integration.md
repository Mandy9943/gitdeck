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
| `terminal.interrupt` | botón Interrumpir | `terminal` |
| `terminal.run` | consola integrada: shell nuevo en la carpeta del repo o del workspace (botón `>_`, ctrl+shift+t). Sin padre, con `rm` para que `exit` lo borre, y el label `gitdeck.shell=1` que lo distingue (botón Kill en vez de Open in Herdr) | `argv: []` (shell propio de la máquina), `cwd`, `no_parent`, `rm`, `labels` |
| `terminal.kill` | botón Kill de una consola; con `rm` hc la borra al terminar | `terminal` |
| `terminal.attach` (viewer) | pestaña de agente = terminal real. Conexión aparte en modo framed (`hello {framed:true}`); los bytes crudos van a un emulador vt100 y las teclas vuelven como DATA en el mismo canal, más RESIZE, FOCUS y CREDIT | `terminal`, `cols`, `rows`, `history` |
| `terminal.attach` (observer) | lee en segundo plano la pantalla de los agentes que no reportan estado, para inferir working/needs you/done | `observe: true`, `resize_notifications: true`, `history: 0` |
| `terminal.label` | escribir `herdr.seen` | `terminal`, `labels` |

Campos de `Terminal` que leemos: `address`, `name`, `title`, `cwd`,
`foreground.cwd`, `foreground.name`, `state`, `status` (objeto
`{state, app, kind, msg, title, progress}` o null), `reported`, `turn`, `labels`,
`parent`, `created_ms`.

## Agentes hermanos sin la ventana de Herdr

Un agente que tenés abierto en una pestaña de GitDeck puede lanzar otros con
`hc run` (por ejemplo `hc run --outlive-parent claude "tarea"` en la carpeta del
repo). hc guarda quién lo lanzó en `parent`; cuando aparece un agente nuevo cuyo
`parent` tiene pestaña en GitDeck, GitDeck le abre una pestaña justo al lado, en
el mismo lado de la ventana que su padre (sin quitarte la que estás mirando). No hace falta `herdr-app` ni la ventana de Herdr.
Con `--no-parent` (o si `hc` no sabe desde qué terminal lo llamaron, porque
falta `HC_TERMINAL_ID`) el vínculo se pierde y no se abre nada: `hc ls --json`
muestra el `parent` de cada terminal. Se decide por `created_ms`: solo se abren
los que nacieron después de abrir GitDeck, así que una pestaña que cerraste no
vuelve al reiniciar, y un agente que nació mientras se cortó la conexión con hc
igual se abre al volver (`ChildTabs` en `src/herdr/model.rs`). El prompt que GitDeck le pasa a Claude
(`DEFAULT_AGENT_PROMPT`) se lo explica al agente.

## Eventos

Notificaciones `{"method":"event","params":{seq,type,terminal,data}}`, más
`heartbeat` (cada 15 s) y `missed` (snapshot nuevo; descartar eventos con
`seq` ≤ el del snapshot). `seq` se reinicia con cada proceso del core.
Tabla de cómo aplicar cada tipo: `herdr-core/schema/README.md`, sección "Events".

Se atienden en `logic` (`GitDeckApp::track_agents`), que `eframe` llama también con la
ventana minimizada o tapada; `ui`, no.

## Avisos de escritorio

- Avisan los agentes que pasan a needs you o a done mientras la ventana no está al
  frente. Los que lanzó otro agente avisan solo si te necesitan. Las reglas están en
  `src/app/notices.rs`.
- **Venir de `NoStatus` no avisa.** Al arrancar o reconectar, un agente pasa por ahí
  antes de que se lea su estado: ya estaba así. La excepción es un agente creado después
  de abrir GitDeck, por ejemplo el que arranca preguntando si confiás en la carpeta. Por
  lo mismo, una pantalla en blanco no
  se toma como idle (`screen_activity`).
- Hay un solo aviso para todos los agentes: GNOME, al hacer clic en uno, cierra todos
  los de la app y no dice cuál fue. El clic se deduce de que el aviso se cierra y la
  ventana toma el foco con menos de un segundo entre ambos.
- GitDeck manda el aviso por su propia conexión al bus (`src/session_bus.rs`), que
  mantiene abierta: GNOME solo le informa el cierre a quien lo envió.

## Estado del agente y label compartido

- `status` es lo que el programa reporta por **OSC 7501**; hc nunca lo infiere.
  Programas que no reportan → `status: null`.
- Convención `herdr.seen=<turn>` (`herdr-app/docs/labels.md`): "terminado" si
  `turn > herdr.seen`; escribirlo solo para subirlo, una vez por turno, cuando el
  agente está realmente a la vista: en pantalla en cualquiera de los dos lados y
  con la ventana en foco, aunque el teclado esté en el otro lado. GitDeck no escribe ningún otro label.
- **Carpeta del workspace como raíz.** Además de los repos, la carpeta abierta en
  GitDeck es una raíz más: un agente orquestador corriendo en la carpeta padre (que
  no es repo) aparece en la lista con el nombre de esa carpeta. El modal de
  nuevo agente deja elegir cualquier carpeta; Herdr usa el espacio cuyo `folder`
  coincide o crea uno con el nombre del repo o de la carpeta.
- **Claude Code no reporta OSC 7501** (verificado el 2026-12-11: `status` null,
  `turn 0`, `title` vacío). GitDeck cuenta como agente a toda terminal que reporta
  estado o cuyo programa (`foreground.name` o `argv[0]`) es un agente conocido
  (`KNOWN_AGENTS` en `src/herdr/model.rs`). Para los que no reportan, un observer
  (`terminal.attach` con `observe`) lee su pantalla: "esc to interrupt" = working,
  un menú "1. Yes" = needs you, y working→quieto = done hasta que mirás su pestaña
  (`src/herdr/activity.rs`). Si Claude cambia esos textos, hay que ajustar
  `screen_activity`. Si Herdr o Claude suman reporte de estado, gana el reportado.