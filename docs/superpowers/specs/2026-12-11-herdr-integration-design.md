# Integración de GitDeck con Herdr — diseño

Fecha: 2026-12-11 · Estado: decisiones abiertas tomadas por Claude; pendiente de aprobación

## Por qué

Cesar usa Herdr para correr y coordinar varios agentes de código (Claude, Codex…)
en terminales que sobreviven al cierre, y GitDeck para revisar ramas, diffs y
archivos de varios repos. Hoy son dos ventanas que no se conocen: para saber qué
agente está tocando qué repo, y si terminó o está bloqueado, hay que saltar entre
ellas. La meta es que GitDeck muestre, al lado de cada repo/worktree, qué agentes
trabajan ahí y en qué estado están, y permita las acciones básicas sin dejar
GitDeck.

**Éxito:** abrir GitDeck y ver en cada tarjeta de repo sus agentes con su estado
en vivo; abrir uno, leer su pantalla, mandarle un mensaje o saltar a su panel en
Herdr; lanzar un agente nuevo en un repo/worktree con dos clics.

## Objetivos

1. Conectarse a herdr-core (`hc`) como cliente y reflejar sus terminales en vivo.
2. Asociar cada terminal al repo/worktree de GitDeck donde está trabajando.
3. Mostrar el estado de cada agente (te necesita / trabajando / terminado / inactivo).
4. Pestaña "Agente": pantalla en texto, enviar mensaje, interrumpir, abrir en Herdr.
5. Lanzar un agente nuevo en un repo/worktree.
6. Documentar el contrato con Herdr para poder actualizarlo cuando Herdr cambie
   (`docs/herdr-integration.md`).

## No objetivos (por ahora)

- Terminal embebida/interactiva dentro de GitDeck (opción C: `terminal.attach` en
  modo framed + emulador VT). Queda como fase posterior.
- Máquinas remotas (`machine/t7`), red de Herdr, Windows (named pipe), documentos (`doc.*`).
- Administrar espacios/pestañas/paneles de Herdr más allá de "mostrar" y "crear espacio".
- Arrancar, detener o reiniciar el core de `hc`.

## Anti-objetivos (sería un fracaso aunque funcione)

- GitDeck más lento, o roto, cuando Herdr no está instalado o no corre.
- Sondeo agresivo (leer pantallas en bucle) que gaste CPU con muchos agentes.
- Escribir, interrumpir o matar algo sin una acción explícita del usuario.
- Pisar estado compartido de Herdr: el único label que GitDeck escribe es `herdr.seen`.

## Restricciones

- Rust nativo con `eframe/egui`; mantener el binario liviano: **sin dependencias
  nuevas** (std `UnixStream` + `serde_json`, ya presentes). Sin runtime async.
- Seguir el modelo de concurrencia actual: hilos + `mpsc` + `ctx.request_repaint()`
  (como `src/worker.rs`).
- Hablar con el **contrato estable** de hc (OpenRPC, generación de protocolo 1),
  no con la salida del CLI `hc`.
- Acciones de ventana (mostrar un panel, crear espacio) no existen en hc: van por
  el CLI `herdr-app do …`.
- Linux primero (`/run/user/<uid>`); macOS debería funcionar igual por socket Unix.

## Enfoques considerados

| Enfoque | Trade-off | Decisión |
|---|---|---|
| 1. Cliente de socket nativo (JSON-RPC por línea + `events.subscribe`) | En vivo, sin procesos, contra API con garantía de compatibilidad; mantenemos ~un módulo de protocolo | **Elegido por Cesar** |
| 2. Llamar al CLI `hc` (`hc ls`, `hc events`, `hc send`) | Más rápido de escribir, pero el formato del CLI no tiene la garantía de la API y lanza un proceso por acción | Descartado |
| 3. Terminal propia en GitDeck (PTY + emulador) | Rehace lo que Herdr ya resuelve (sesiones vivas, estados, mensajes entre agentes) | Descartado; la vista de terminal llegará sobre hc (fase C) |

## Diseño

### Arquitectura

```
GitDeck UI (egui) ──UiCommand──▶ app.rs ──HerdrRequest──▶ hilo herdr
       ▲                                                   │  conexión A: events.subscribe (solo lee)
       └──── HerdrEvent (mpsc) + request_repaint ◀────────┤  conexión B: llamadas (list/read/send/label/interrupt)
                                                           └▶ proceso `herdr-app do …` (acciones de ventana)
```

Módulo nuevo `src/herdr/` *(estructura interna: decisión del builder; propuesta:
`client.rs` protocolo y conexión, `model.rs` estado y aplicación de eventos,
`mapping.rs` terminal → repo)*. La lógica de modelo y mapeo es pura y testeable
sin socket.

### Conexión (decisiones de Claude)

- **Endpoint**, en orden: `HC_SOCKET`; `$XDG_RUNTIME_DIR/herdr-core/default.sock`;
  `/run/user/<uid>/herdr-core/default.sock`; `~/.local/state/herdr-core/default/default.sock`.
  No se lee el override `socket` de `config.toml` de hc (limitación documentada).
- Handshake `hello {generation: 1}`. Si el core responde el error
  `data.kind = "unsupported_generation"` → estado "versión incompatible", sin
  más llamadas. `denied` → estado "sin permiso".
- Una conexión en modo plano queda dedicada a `events.subscribe` (en modo plano
  esa conexión ya solo trae notificaciones). Cada pedido (`read`, `send`,
  `interrupt`, `label`) abre **su propia conexión corta** en un hilo: `send` e
  `interrupt` esperan segundos del lado del core (~3 s de quietud, hasta ~10 s) y
  no deben frenar a los demás. La UI muestra "enviando…" mientras tanto.
  *(Decisión de Claude.)*
- Si no hay socket o se corta: estado "desconectado", reintento con backoff
  (2 s → 30 s tope). Nunca se arranca el core. Al reconectar, snapshot nuevo
  (el `seq` se reinicia con cada proceso del core).
- Eventos: aplicar según la tabla de `herdr-core/schema/README.md` (`created`,
  `removed`, `finished`, `lost`, `restarted`, `status`, `turn`, `title`, `labels`,
  `foreground`, `size`, `keep`). `missed` → reemplazar con su snapshot y descartar
  eventos con `seq` ≤ el del snapshot. `heartbeat` solo mantiene viva la conexión.
  Tipos desconocidos se ignoran (la API solo crece).
- Solo terminales locales `live`; se ignoran direcciones con `/` (remotas) y `doc`.

### Asociar terminal ↔ repo

Carpeta del agente = `foreground.cwd` si existe, si no `cwd`. Pertenece al repo
de GitDeck cuya raíz es el **prefijo de ruta más largo** de esa carpeta (así un
worktree anidado gana sobre su repo padre). Comparar con rutas canonizadas. Sin
coincidencia → la terminal no se muestra en tarjetas (sí cuenta en la barra de estado).
GitDeck ya trata cada worktree descubierto como tarjeta propia
(`src/git/discovery.rs`). Limitación aceptada: un worktree fuera del workspace
abierto no tiene tarjeta, así que sus agentes solo cuentan en la barra.

**Qué cuenta como agente** *(decisión de Claude)*: toda terminal `live` del repo
se lista, pero las que nunca reportaron estado (`reported` false, típicamente
shells) van al final, atenuadas, y no suman al badge.

### Estado de un agente

Siguiendo la convención compartida de herdr-app (`herdr-app/docs/labels.md`):

| Estado | Regla | Color |
|---|---|---|
| Te necesita | `status.state` = `blocked` o `error` | rojo |
| Trabajando | `status.state` = `working` | ámbar |
| Terminado | otro estado y `turn` > `herdr.seen` | verde |
| Inactivo | otro estado y `turn` ≤ `herdr.seen` | gris |
| Sin estado | `status` null (nunca reportó OSC 7501, o terminó) | gris tenue |

`status` es un objeto `{state, app, kind, msg, title, progress}`. En `blocked`,
`kind` (`permission`, `question`, `auth`) y `msg` se muestran en la fila y en la
pestaña ("pide permiso: …"); `progress` como barra cuando viene.

Sin label `herdr.seen`: se trata como "inactivo" (no es `0`, según la convención).

**Marcar visto:** cuando la pestaña de un agente está activa y la ventana de
GitDeck tiene foco, escribir `herdr.seen=<turn>` una vez por turno y solo para
subirlo (o si falta). Así se sincroniza con Herdr y su app de celular.

### UI

- **Barra de estado:** indicador `Herdr ●` (conectado / desconectado / incompatible)
  con conteo `N agentes · M te necesitan`. Tooltip con versión del core.
- **Tarjeta de repo** (`src/ui/sidebar.rs`): en el header, un badge con la cantidad
  de agentes coloreado por el peor estado. Debajo, sección `AGENTES` (solo si hay)
  con una fila por agente: punto de color, nombre (`title` o `name` o `address`),
  programa en primer plano. Click → pestaña Agente. Botón `+ agente` en el header.
- **Pestaña Agente** (nuevo tipo de pestaña junto a Diff/Edit):
  - Encabezado: nombre, estado, carpeta, programa en primer plano, turno.
  - Pantalla: `text` de `terminal.read {terminal, lines: 200}` (ya incluye la
    pantalla), monoespaciado, solo lectura. Si `complete` es false, nota chica con
    `why` (normal en TUIs a pantalla completa mientras trabajan).
    Se relee al abrir, en eventos `status`/`turn`/`title` de esa terminal, y cada
    2 s **solo mientras la pestaña está visible y el estado es `working`**.
  - Caja de mensaje + `Enviar` (`terminal.send {text}`). Si el agente está
    `blocked`, `Enviar` pide confirmar ("está esperando: <msg>. ¿Responder
    igual?") y reenvía con `force: true` *(decisión de Claude)*. Además `Interrumpir`
    (`terminal.interrupt`), `Abrir en Herdr` (`herdr-app do pane.focus` con la
    terminal).
  - Si la terminal termina: deja de contar en badges y tarjetas (solo `live`),
    pero una pestaña ya abierta queda con la última pantalla y aviso "terminó".
    *(Decisión de Claude.)*
- **Nuevo agente:** modal con programa (por defecto `claude`) y primer mensaje
  opcional. Se abre como **pestaña dentro del espacio del repo** *(decisión de
  Claude, para no llenar Herdr de espacios)*: `herdr-app ls` → si hay un espacio
  cuyo nombre es el nombre del repo, `herdr-app do tab.new` con `space`, `folder`
  = raíz del repo/worktree, `argv`, `task`; si no, `herdr-app do space.new` con
  `name` = nombre del repo y los mismos campos. El formato de salida de
  `herdr-app ls` hay que verificarlo con una ventana abierta (no estaba abierta al
  diseñar). Sin ventana, `herdr-app` responde "no Herdr window at …": toast
  "Abrí Herdr para lanzar agentes". Si `herdr-app` no está o falla → toast
  con el error. El agente aparece solo en la tarjeta vía el evento `created`.
- `herdr-app` se busca en `PATH`, se ejecuta en un hilo (nunca bloquea la UI) y
  si falla o no hay ventana abierta se muestra su salida de error en un toast.
  *(Decisión de Claude: la doc de herdr-app no define qué pasa sin ventana.)*

### Errores

Errores JSON-RPC traen `data.kind` estable (`not_found`, `unavailable`, `conflict`…)
y `data.hint`: mostrarlos como toast con el hint. `unavailable` en una terminal
recuperándose → "esperando su nuevo shell".

### Pruebas (alto valor, pocas)

- Unit: aplicar snapshot + secuencia de eventos (incluye `missed`, `seq` viejo,
  tipo desconocido); clasificación de estado con/sin `herdr.seen`; mapeo por
  prefijo más largo (repo + worktree anidado); resolución de endpoint.
- Una prueba de cliente contra un `UnixListener` falso en el test: handshake,
  `terminal.list`, notificación de evento y error JSON-RPC con `kind`.
- Sin pruebas de UI/estilos.

## Queda para el builder

- Estructura interna de `src/herdr/` y nombres de tipos.
- Cómo encajar la pestaña Agente en el sistema de pestañas existente (`app.rs`,
  `open_or_focus_tab`).
- Detalles visuales (espaciados, íconos de `src/ui/icons.rs`).

## Documentación de contrato

`docs/herdr-integration.md`: versiones y commits de Herdr revisados, métodos y
campos usados, reglas de endpoint, convención de labels, comandos de herdr-app,
y cómo re-verificar cuando Herdr cambie.
