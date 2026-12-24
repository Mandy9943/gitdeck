# Agentes y consolas — diseño

Fecha: 2026-12-24 · Estado: aprobado

## Por qué

Cesar trabaja con varios agentes a la vez. La etapa 1 le dio dos grupos de pestañas y
atajos; falta enterarse de qué pasa con cada agente sin ir a mirarlo, y pasar de lo que
un agente dice a la línea de código que menciona.

**Éxito:** saber de un vistazo quién lo necesita, enterarse aunque GitDeck esté tapado,
y llegar a `src/a.rs:12` con un clic.

Es la etapa 2 de 4. Siguen: editor, inteligencia de código.

## Objetivos

1. Una sola lista de agentes y terminales en la barra lateral.
2. Ver el estado de cada agente en su pestaña.
3. Aviso de escritorio cuando un agente te necesita o termina y GitDeck no tiene el foco.
4. Abrir en GitDeck, en su línea, los archivos que aparecen en una terminal.

## No objetivos

- Avisos con GitDeck cerrado, sonidos propios o avisos fuera de esta computadora.
- Responderle al agente desde el aviso.
- Leer de la pantalla qué pregunta un agente que no lo reporta.
- Ir a una línea con un atajo, `Ctrl+P` y búsqueda global: etapa 3.
- Cambiar el título de las pestañas de agentes.

## Anti-objetivos (sería un fracaso aunque funcione)

- Avisos que se acumulan o repiten hasta que uno los ignora.
- Que un aviso cambie de pestaña o quite el teclado sin que se le haga clic.
- Que la lista se reordene todo el tiempo y el clic caiga en otro agente.

## Restricciones

- Sin dependencias nuevas.
- Escritorio de referencia: GNOME 50 con Wayland.

## Enfoques considerados

Dónde viven los agentes en la barra lateral:

| Enfoque | Trade-off | Decisión |
|---|---|---|
| A. Panel único arriba | Todo de un vistazo y tarjetas cortas; el repo se lee en la fila | **Elegido por Cesar** |
| B. Solo en la tarjeta de cada repo | El agente junto a sus cambios; con muchos repos hay que desplazarse | Descartado |

Cómo lleva el aviso al agente:

| Enfoque | Trade-off | Decisión |
|---|---|---|
| Aviso con acción propia | Dice con certeza que hubo clic, pero la app no puede traer su ventana al frente: en Wayland `winit` no lo implementa para una ventana ya abierta | Descartado |
| Un aviso por agente, sin acción | GNOME trae la ventana, pero al hacer clic cierra juntos todos los avisos de la app: no se sabe cuál se tocó | Descartado |
| Un solo aviso para todos, sin acción | GNOME trae la ventana; el clic se deduce de que el aviso se cerró casi al mismo tiempo que la ventana tomó el foco | **Elegido** |

## Comportamiento

### Panel único

```
AGENTS · 3                             🔔
● api     revisar login claude   needs you
    permission: ¿ejecutar migración?
○ api     tests claude                done
◐ front   claude                   working
TERMINALS · 1
  front   npm run dev
```

- Primero los agentes, después las terminales. Sin terminales no hay encabezado
  `TERMINALS`; sin agentes no hay `AGENTS`; sin ninguno no hay panel.
- **Orden:** los que te necesitan arriba. El resto, por repo y, dentro del repo, por
  orden de inicio, para que las filas no salten cada vez que uno empieza o termina.
- La segunda línea muestra lo que pide el agente, si lo reporta. Claude Code no lo
  reporta: ahí se ve solo `needs you`.
- El panel ocupa hasta la mitad del alto de la barra lateral y después se desplaza.
- Clic, clic derecho y texto al pasar el mouse quedan como hoy.
- Las tarjetas de repo y la del workspace pierden sus listas de agentes y terminales.
  Conservan el contador (`2 agents`, con el color del más urgente), `+` y `>_`.
- El filtro `changed` no oculta agentes ni terminales.

### Estado en la pestaña

- Las pestañas de agentes llevan un punto a la izquierda del título, con los mismos
  colores que el panel. Las de terminales comunes, no.
- Si el agente ya terminó y su terminal no existe más, el punto queda gris.
- Al pasar el mouse: repo, programa y estado, por ejemplo `api · claude · needs you`.

### Avisos de escritorio

- **Cuándo:** un agente pasa a `needs you` o a `done` mientras la ventana no tiene el
  foco, también si está minimizada o tapada. Con la ventana en foco alcanzan el panel y
  la pestaña.
- **Agentes lanzados por otro agente:** avisan solo si te necesitan. Que terminen le
  interesa a su padre.
- **Sin ráfagas:** lo que ya estaba así al abrir GitDeck o al reconectar con Herdr no
  avisa. GitDeck tiene un solo aviso a la vez; una novedad lo reemplaza por otro que
  incluye a todos los que siguen esperando.
- **Texto con un agente:** título `api · revisar login`; cuerpo `Needs you`, con el
  detalle si lo reporta, o `Finished`.
- **Texto con varios:** título `2 agents need you · 1 finished`; cuerpo, sus nombres.
- **Clic:** trae GitDeck al frente y muestra ese agente, con el teclado en él. Si son
  varios, muestra el primero que te necesita, el mismo que elegiría `Ctrl+Shift+A`.
- **Cierre:** el aviso se retira cuando GitDeck toma el foco, cuando ya no queda ningún
  agente esperando y al cerrar GitDeck. Descartarlo no hace nada más.
- **Apagarlos:** la campana del encabezado `AGENTS` los apaga y enciende, y se recuerda
  (`agent_notifications`, encendido por defecto).
- Si el escritorio no muestra avisos, se avisa una vez en la barra de estado y no se
  reintenta hasta reabrir GitDeck.

### Clic en una ruta de la terminal

- Reconoce rutas absolutas, con `~/` y relativas, con o sin posición: `src/a.rs`,
  `./a.rs`, `../b/c.rs:12`, `src/a.rs:12:5`, `src/a.rs:12-20`, `src/a.rs#L12`.
- Una ruta relativa se busca en la carpeta de trabajo del agente, después en la raíz de
  su repo y después en el workspace. Vale la primera que exista.
- Solo es un enlace si existe en disco, como hoy. Una palabra suelta sin `/` ni
  extensión no se busca, para que `src` o `test` en una frase no sean enlaces.
- **Archivo dentro del workspace:** abre en GitDeck. Con línea, abre en `Edit`, con esa
  línea a la vista y el cursor al comienzo. Sin línea, abre como desde el árbol de
  archivos.
- **Ya abierto:** se muestra esa pestaña donde esté y conserva los cambios sin guardar.
  Una línea mayor que el largo del archivo lleva a la última.
- **Carpetas, archivos fuera del workspace y binarios que no son imagen** (un PDF, por
  ejemplo): se abren con el programa externo, como hoy.

## Técnica

- **Procesar con la ventana oculta.** `eframe` no llama a `ui` con la ventana minimizada
  o tapada; solo a `logic`. Los eventos de Herdr y la lectura de actividad se atienden
  hoy en `ui` (`src/app.rs`), así que pasan a `logic`. Ahí el foco se lee del viewport:
  el resto de la entrada es la del último cuadro mostrado. Una ventana oculta cuenta
  como sin foco, y no marca agentes como vistos.
- **Decidir los avisos** es una función pura: estados anteriores y actuales, foco y
  parentesco → avisos por mostrar y por retirar.
- **Mostrarlos:** un servicio aparte habla con el bus de sesión desde una conexión propia
  (`src/session_bus.rs`, solo biblioteca estándar) y manda el hint
  `desktop-entry:gitdeck`. El primer diseño usaba `notify-send --wait` y `gdbus`, y no
  sirve: Ubuntu confina a `notify-send` con AppArmor y no le deja saber que el aviso se
  cerró, y GNOME informa el cierre solo a quien lo envió y no deja que otro lo cierre.
  Un aviso nuevo reemplaza al anterior con el mismo id. La conexión queda abierta: GNOME
  borra los avisos de quien se va del bus.
- **Clic:** el aviso se cerró sin que GitDeck lo retire y la ventana tomó el foco, con
  menos de un segundo entre ambos y en cualquier orden. Por eso, al tomar el foco,
  GitDeck espera ese segundo antes de retirarlo.
- **Rutas:** se extiende `path_candidates_at` (`src/ui/term_text.rs`) con relativas y
  posición. Abrir reutiliza `open_workspace_file`.
- **Saltar a una línea** es un pedido propio de la pestaña, que espera a que el archivo
  cargue. No reutiliza el salto de la búsqueda, que depende de tener una coincidencia.

## Riesgo principal

El clic en el aviso depende de cómo GNOME trata los avisos sin acción. Lo confirmé
leyendo el código de GNOME Shell 50.1, no probándolo. Por eso es lo primero que se
construye, como prueba suelta que Cesar valida con un clic. Si no funciona, el clic no
lleva al agente: se vuelve a GitDeck a mano y `Ctrl+Shift+A` va a él.

## Casos borde

- Los agentes del aviso dejan de esperar justo antes del clic: GitDeck queda como estaba.
- Hay un diálogo abierto en GitDeck: la ventana viene al frente, el diálogo sigue
  adelante y la pestaña se muestra detrás.
- Se vuelve a GitDeck con `Alt+Tab` sin tocar el aviso: no cambia de pestaña.
- El archivo del enlace se borra antes del clic: mensaje de error, sin pestaña vacía.

## Pruebas

Automáticas, las de reglas que se pueden romper sin que se note:

- Qué transiciones avisan: foco, primera lista, reconexión, hijos, varios agentes y retiro.
- Clic, en los dos órdenes, frente a descarte y frente a `Alt+Tab`.
- Orden del panel: los que te necesitan primero y el resto estable.
- Rutas: cada formato, relativas por orden de búsqueda, palabras sueltas, una ruta
  cortada en dos filas y una línea fuera de rango.
- Saltar a una línea en un archivo que todavía no cargó.

A mano: ventana minimizada y tapada, clic en el aviso, apagar y encender la campana.

## Documentos

`README.md` (features) y `docs/herdr-integration.md` (avisos y procesamiento con la
ventana oculta).

## A criterio de quien lo construya

El dibujo de la campana, los espacios y tamaños de las filas, y cómo se reparte el
código entre archivos, siguiendo lo que ya existe.
