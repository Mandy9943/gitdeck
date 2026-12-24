# Dos grupos de pestañas y teclado — diseño

Fecha: 2026-12-23 · Estado: pendiente de aprobación

## Por qué

Cesar usa GitDeck para programar con varios agentes a la vez. Hoy la zona central
muestra una sola pestaña: o el agente, o el archivo que ese agente está tocando.
Con muchos agentes y archivos abiertos, casi todo es ir y volver con el mouse, y
con el foco en una terminal los atajos de la app no responden.

**Éxito:** seguir a un agente mientras se revisa o edita un archivo, comparar dos
agentes lado a lado, y moverse entre todo eso sin tocar el mouse.

Es la etapa 1 de 4. Siguen: agentes y consolas, editor, inteligencia de código.

## Objetivos

1. Ver dos pestañas a la vez, cada una en su grupo con su propia barra.
2. Poder mover cualquier pestaña al otro grupo.
3. Atajos de navegación que funcionen también desde una terminal.
4. Ocultar el sidebar y agrandar un grupo para recuperar espacio.

## No objetivos

- Más de dos grupos, división vertical o ventanas separadas.
- Mostrar el mismo archivo en los dos grupos a la vez.
- Arrastrar pestañas con el mouse (alcanza con atajo y menú contextual).
- Reabrir las pestañas al reiniciar.
- Estado del agente en la pestaña, avisos de escritorio, lista única de agentes y
  abrir en GitDeck las rutas de la terminal: etapa 2.
- `Ctrl+P`, búsqueda global, ir a línea: etapa 3.

## Anti-objetivos (sería un fracaso aunque funcione)

- Quitarle a la terminal teclas que usan los agentes o la shell (`Ctrl+W`, `Ctrl+R`…).
- Que haya que acomodar paneles para trabajar: lo normal tiene que salir solo.
- Que algo que ocurre en segundo plano robe el foco mientras se escribe.
- Perder ediciones sin guardar al mover o cerrar pestañas.

## Restricciones

- Sin dependencias nuevas: `egui` 0.38 alcanza.
- Quien usa una sola pestaña, o un solo tipo de pestaña, ve la app como hoy.

## Enfoques considerados

| Enfoque | Trade-off | Decisión |
|---|---|---|
| A. Dos paneles fijos por tipo | Lo más simple; no permite dos agentes ni dos archivos a la vez | Descartado |
| B. Dos grupos libres | Abre como A y permite mover pestañas; cada pestaña recuerda su lado | **Elegido por Cesar** |
| C. Grilla libre con librería de docking | Máxima flexibilidad; dependencia nueva, más cambio y tiempo acomodando ventanas | Descartado |

## Comportamiento

### Grupos

```
┌ app.rs ● │ tabs.rs ───────┬ claude api │ claude front │ >_ ┐
│                           │                                │
│   editor / diff           │   terminal                     │
│                           │                                │
└───────────────────────────┴────────────────────────────────┘
        izquierdo          divisor          derecho
```

- Archivos, diffs, imágenes y vistas previas abren en el grupo izquierdo. Agentes,
  shells y logs o shells de Docker abren en el derecho.
- Si la pestaña ya está abierta, se va a ella donde esté; no vuelve a su lado original.
- Un agente hijo abre junto a su padre, en el grupo del padre y sin quitar el foco.
- Si un grupo queda sin pestañas, el otro ocupa todo el ancho.
- El divisor se arrastra. Empieza a la mitad, cada grupo mide al menos 320 puntos y
  la proporción se guarda. Si no entran los dos mínimos, se ve solo el grupo con foco.

### Foco

- Siempre hay un grupo con foco; es el que reciben los atajos y la barra de estado.
  Su pestaña activa lleva la línea de acento; la del otro, una línea apagada.
- Un clic en cualquier parte de un grupo le da el foco.
- Al cambiar de pestaña o de grupo con el teclado, si el destino es una terminal o un
  editor, se puede escribir ahí de inmediato. En los demás casos, ninguna terminal
  conserva el foco del teclado.
- Abrir algo desde el sidebar da el foco al grupo donde abre.

### Cerrar y mover

- Al cerrar la pestaña activa, queda activa la siguiente del mismo grupo o, si no
  hay, la anterior.
- Al mover una pestaña, va al final del otro grupo, queda activa y se lleva el foco.
  Conserva todo: ediciones, búsqueda, desplazamiento y conexión de la terminal.
- "Cerrar otras", "a la derecha", "guardadas" y "todas" actúan solo sobre el grupo de
  la pestaña. `Ctrl+Shift+W` cierra las del grupo con foco. Antes actuaban sobre todas.

### Agrandar un grupo

- El grupo con foco ocupa toda la zona central; repetir el atajo vuelve a los dos.
- También se vuelve a los dos al ir a una pestaña del grupo oculto o al vaciarse uno.
  Un agente hijo que abre en segundo plano no lo cambia.

### Atajos

| Atajo | Acción | ¿Desde una terminal? |
|---|---|---|
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | Pestaña siguiente / anterior del grupo, en orden visual y circular | Sí |
| `Ctrl+1` / `Ctrl+2` | Foco en el grupo izquierdo / derecho | Sí |
| `Ctrl+Shift+M` | Mover la pestaña al otro grupo | Sí |
| `Ctrl+Shift+A` | Próximo agente que te necesita | Sí |
| `Ctrl+Shift+B` | Mostrar u ocultar el sidebar | Sí |
| `Ctrl+Shift+Enter` | Agrandar el grupo y volver | Sí |
| `Ctrl+Shift+T` | Terminal nueva (existente) | Sí, antes no |
| `Ctrl+Shift+Space` | Dictar (existente) | Sí, como hoy |
| `Ctrl+W`, `Ctrl+R`, `Ctrl+S`, `Ctrl+F`, `Ctrl+H`, `Alt+↑/↓`, `Ctrl+Shift+W` | Como hoy | No: son de la terminal |

- Con un modal abierto no funciona ninguno, como hoy.
- Mantener la tecla apretada solo repite `Ctrl+Tab`; el resto actúa una vez.
- `Ctrl+Shift+A` recorre los agentes del panel `AGENTS`, en su orden, empezando
  después del que tiene el foco: primero los que te necesitan; si no hay, los que
  terminaron y no viste. Si su pestaña no está abierta, la abre. Si no queda ninguno,
  lo dice en la barra de estado.
- El de agrandar era `Ctrl+Shift+Z` en la propuesta. Cambió porque esa combinación es
  "rehacer" en el editor.

### Sidebar y espacio angosto

- El sidebar se oculta entero y la preferencia se guarda. Un botón en la barra
  superior hace lo mismo que el atajo, para no depender de recordarlo.
- El diff lado a lado se muestra en línea cuando el grupo mide menos de 720 puntos.
  La preferencia guardada no cambia; el botón `Split` queda deshabilitado y explica
  que falta ancho.
- En un grupo angosto, la ruta del archivo se acorta y no pisa los botones. En la
  cabecera del agente quedan a la vista `Dictate` e `Interrupt`; el resto pasa a un
  menú `⋯`.

### Agentes y dictado con dos grupos

- Un agente cuenta como visto si su pestaña está visible en cualquiera de los dos
  grupos y la ventana tiene el foco.
- El dictado sigue mientras el agente esté visible, aunque se pase al otro grupo. Se
  detiene cuando deja de verse. Hoy se detiene al cambiar de pestaña.
- `Ctrl+Shift+Space` desde un archivo dicta al agente visible en el otro grupo.

## Cómo encaja en el código

- `GitDeckApp.tabs` sigue siendo una sola lista. Cada `OpenTab` suma su lado, y un
  módulo nuevo, `src/app/panes.rs`, guarda la pestaña activa de cada lado (por `id`, no
  por índice), el lado con foco, la proporción y si hay uno agrandado. Las reglas de
  abrir, cerrar, mover y recorrer viven ahí, sin `egui`, para probarlas solas.
- `active_tab: Option<usize>` desaparece. Lo reemplazan dos consultas: la pestaña con
  foco (atajos, barra de estado) y las pestañas visibles (carga de archivos, "visto",
  dictado, `AgentWatch::poll`, que pasa a aceptar varias direcciones).
- `show_central_area` en `src/ui/diff_view.rs` se divide: el reparto en grupos va a
  `src/ui/panes.rs` y lo que hoy dibuja una pestaña se llama una vez por grupo, con
  `id` y `h_scroll` propios.
- La marca `FOCUS_FLAG` de `agent_term.rs` hoy la escribe cada terminal dibujada, y con
  dos la última pisa a la otra. Solo debe escribirla la que tiene el foco.
- Los atajos que valen en la terminal se consumen al principio del cuadro, antes de
  dibujar, para que no lleguen también a la terminal o al editor.
- Diff en línea o lado a lado pasa a ser un valor por grupo. Al cambiar, por ancho o por
  preferencia, se recalculan el bloque actual y la búsqueda de las pestañas visibles.
- `AppConfig` suma `sidebar_visible` (sí por defecto) y `pane_split` (0,5).
- Se actualizan la tarjeta de atajos, el texto de la barra de estado, el `README` y
  `docs/herdr-integration.md` donde describe pestañas, "visto" y dictado.

## Errores y casos borde

- Cambiar de workspace vacía los dos grupos, con la confirmación actual si hay cambios
  sin guardar.
- Un repo que desaparece cierra sus pestañas en ambos grupos, salvo las que tienen
  cambios sin guardar.
- Si al guardar para cerrar o salir una pestaña falla, pasa a ser la activa de su grupo
  y recibe el foco, aunque ese grupo estuviera oculto.
- Al mover el divisor, las terminales visibles se ajustan al nuevo tamaño. Las ocultas
  conservan el suyo hasta volver a verse.
- `Ctrl+1` o `Ctrl+2` hacia un grupo vacío no hace nada.

## Pruebas

Unitarias, sobre las reglas de `src/app/panes.rs`:

- cada tipo abre en su lado, y una pestaña ya abierta se reutiliza donde esté;
- cerrar elige la vecina del mismo grupo y colapsa el grupo vacío;
- mover conserva la pestaña, activa la vecina en el origen y lleva el foco;
- los cierres en lote no tocan el otro grupo ni descartan cambios sin guardar;
- `Ctrl+Shift+A` avanza, da la vuelta y pasa a los terminados;
- un agente hijo no cambia el foco ni el grupo agrandado.

Sobre eventos de `egui`: con dos terminales visibles, un atajo de la app no llega a la
terminal con foco, y `Ctrl+W` sí. A mano: un agente real junto a un archivo, dictado
cruzando de grupo, divisor y ventana angosta.

## Decidido por Claude, para revisar

1. Los cierres en lote y `Ctrl+Shift+W` actúan solo sobre un grupo.
2. El dictado no se corta al pasar al otro grupo.
3. `Ctrl+Shift+A` pasa a los agentes terminados cuando ninguno te necesita.
4. Mover pestañas es por atajo o menú, sin arrastrar.
5. El diff pasa a en línea por debajo de 720 puntos.

## Queda a criterio de quien lo construya

Nombres, forma exacta del botón del sidebar y del menú `⋯`, y el umbral en que la
cabecera del agente se compacta.
