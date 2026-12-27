# Editor — diseño

Fecha: 2026-12-26 · Estado: aprobado

## Por qué

Cesar programa con GitDeck abierto todo el día, pero para llegar a un archivo tiene que
recorrer el árbol, y para escribir algo más que un retoque le conviene otro editor.

**Éxito:** llegar a cualquier archivo, línea o texto del workspace sin tocar el mouse, y
escribir varias líneas de código sin pelearse con la sangría.

Es la etapa 3 de 4. Sigue: inteligencia de código (LSP).

## Objetivos

1. Abrir un archivo por nombre (`Ctrl+P`) e ir a una línea (`Ctrl+G`).
2. Buscar un texto en todo el workspace y recorrer los resultados.
3. Ver en el margen qué líneas cambiaron.
4. Escribir cómodo: sangría, comentar, reemplazar en el archivo.
5. Que abrir y guardar un archivo grande no congele la ventana.

## No objetivos

- Autocompletar, ir a la definición, errores en el código: etapa 4.
- Reemplazar en varios archivos a la vez.
- Varios cursores, plegar código, cerrar paréntesis solo, mover o duplicar líneas.
- Preparar o descartar cambios desde el margen: eso está en `Diff`.
- Buscar agentes, comandos o commits desde `Ctrl+P`.

## Anti-objetivos (sería un fracaso aunque funcione)

- Que recorrer resultados llene la barra de pestañas.
- Que una edición automática cambie texto que no se pidió, o no se pueda deshacer.
- Que un atajo nuevo le quite a un agente o a una terminal una tecla que usa.

## Restricciones

- Sin dependencias nuevas.
- `git` es el único programa externo; `rg` puede no estar instalado.

## Enfoques considerados

Dónde se ven los resultados de la búsqueda global:

| Enfoque | Trade-off | Decisión |
|---|---|---|
| A. Una pestaña | Los resultados quedan a la vista y usan los dos grupos; ocupa una pestaña | **Elegido por Cesar** |
| B. La barra lateral | Conocido por VS Code; tapa agentes y repos | Descartado |
| C. La caja de `Ctrl+P` | La más simple; al abrir un resultado se pierde la lista | Descartado |

Sobre qué se construye:

| Enfoque | Trade-off | Decisión |
|---|---|---|
| Ampliar el `TextEdit` de egui | Conserva selección, deshacer y acentos. Medido: 3 a 4 ms por tecla con 2.000 a 3.500 líneas | **Elegido** |
| Editor propio | Permite varios cursores y plegar; hay que rehacer todo lo anterior | Descartado |

De dónde salen los archivos y los textos:

| Enfoque | Trade-off | Decisión |
|---|---|---|
| `git ls-files` y `git grep` en cada pedido | Siempre al día y respeta `.gitignore`. Medido con 92 repos: 0,1 s y 0,9 s | **Elegido** |
| Índice en memoria | Instantáneo, pero hay que mantenerlo al día con cada cambio | Descartado |

## Comportamiento

### Abrir un archivo: `Ctrl+P`

```
┌──────────────────────────────────────┐
│ > checkout page:120                  │
├──────────────────────────────────────┤
│ page.tsx     esmoda · app/checkout   │
│ page.tsx     esmoda · app/checkout/ok│
└──────────────────────────────────────┘
```

- **Qué encuentra:** los archivos de los repos marcados en la barra lateral, incluidos
  los nuevos sin agregar a git, y los del workspace que no están en ningún repo. Lo
  ignorado por git no aparece.
- **Cómo busca:** sin distinguir mayúsculas y con letras salteadas (`chkpg` encuentra
  `checkout/page.tsx`). Con espacios, tienen que coincidir todas las palabras, en
  cualquier orden. Pesa más el nombre que la carpeta, y las letras seguidas o al comienzo
  de una palabra.
- **Vacía:** muestra los archivos ya abiertos.
- `↑` `↓` eligen y `Enter` abre. `Ctrl+Enter` abre en el otro grupo. `Esc` o un clic
  afuera cierran y el teclado vuelve a donde estaba.
- Con `:120` al final, abre en esa línea.
- Un archivo ya abierto se muestra donde esté y conserva lo que tenga sin guardar.
- Funciona también con el teclado en una terminal. Ahí `Ctrl+P` equivalía a `↑`.

### Ir a una línea: `Ctrl+G`

- Abre la misma caja con `:` escrito. Sin nombre de archivo, `:120` va a esa línea del
  archivo que está en el grupo activo. Pasada la última línea, va a la última.
- En una terminal `Ctrl+G` sigue siendo de la terminal: Claude Code lo usa.

### Buscar en todo el workspace: `Ctrl+Shift+F`

```
┌ Search: useCart ──────┬ page.tsx ──────────────┐
│ 14 in 5 files         │ 118                    │
│ page.tsx              │ 119  const router = …  │
│   120  const cart = … │▌120  const cart = …    │
│   188  cart.items…    │ 121                    │
│ header.tsx            │                        │
│    42  useCart()      │                        │
└───────────────────────┴────────────────────────┘
```

- Hay una sola pestaña de búsqueda. El atajo la abre o vuelve a ella, con el teclado en
  el campo. Si había texto seleccionado en el editor, lo busca. Funciona también desde
  una terminal.
- **Qué recorre:** los mismos archivos que `Ctrl+P`, como están en disco. Los binarios no.
- Busca sola al dejar de escribir, desde 3 letras; `Enter` busca ya, con cualquier largo.
- Tres opciones junto al campo: distinguir mayúsculas, palabra completa y expresión
  regular. Apagadas al empezar.
- Resultados agrupados por archivo, con el número de línea y la coincidencia resaltada.
  Van apareciendo por repo. Hasta 2.000 líneas; si hay más, lo dice.
- **Dónde abre:** con los dos grupos a la vista, en el otro grupo; con uno solo, en ese.
  `Ctrl` + clic (o `Ctrl+Enter`) abre junto a la lista.
- **Pestaña de paso:** un resultado abre en una pestaña con el título en cursiva, y el
  siguiente la reemplaza. Queda fija al editarla, moverla o hacerle doble clic. Un
  archivo que ya tenía su pestaña usa la suya.
- `↓` pasa del campo a la lista. `F4` y `Shift+F4` abren el resultado siguiente y el
  anterior desde cualquier pestaña que no sea una terminal.

### Marcas en el margen

- Verde: línea agregada. Azul: modificada. Una punta roja: ahí se borró algo.
- Comparan con lo preparado en git, igual que `Diff`: al preparar un cambio, su marca se
  va. Se actualizan mientras se escribe, sin guardar.
- Un archivo nuevo o fuera de un repo no tiene marcas.
- `Alt+↓` y `Alt+↑` en `Edit` van al cambio siguiente y al anterior, como en `Diff`.

### Escribir

- **`Tab`:** con texto seleccionado corre un nivel las líneas que toca, sin borrar nada;
  `Shift+Tab` las trae de vuelta. Sin selección, avanza hasta el próximo nivel.
- **Nivel:** el que ya usa el archivo, tabuladores o tantos espacios. Si no se puede
  saber: tabuladores en Go y Makefile, 4 espacios en Rust y Python, 2 en el resto.
- **`Enter`** conserva la sangría y suma un nivel después de `{`, `(`, `[` y, en Python,
  `:`. Entre un par como `{|}` deja el cierre en su propia línea.
- **Cerrar un bloque:** `}`, `)` o `]` en una línea que solo tiene espacios baja un nivel.
- **`Ctrl+/`** comenta o descomenta las líneas seleccionadas con el comentario del
  lenguaje. Si no lo conoce, o el formato no tiene comentarios (JSON), no hace nada.
- **Reemplazar:** en `Edit`, la barra de `Ctrl+F` suma un segundo campo con `Replace` y
  `Replace all`. `Ctrl+H` sigue siendo History.
- **Barra de `Ctrl+F`:** al abrirse toma el teclado; `Enter` y `Shift+Enter` van a la
  coincidencia siguiente y anterior, y `Esc` la cierra.
- Cada una de estas ediciones se deshace con un solo `Ctrl+Z`, sin llevarse lo escrito
  antes.

### Archivos grandes

- Hoy la primera vez que se dibuja un TypeScript de 2.000 líneas la ventana se congela
  0,9 s. Por cómo se recarga, vuelve a pasar cada vez que se guarda y cada vez que algo
  cambia en ese repo, por ejemplo mientras un agente trabaja.
- El color se calcula en segundo plano al cargar el archivo. Al recargar, si el texto es
  el mismo, se conserva lo que ya está en pantalla.

## Técnica

- **Teclas del editor:** se atienden antes de dibujar el `TextEdit`, con funciones puras
  (texto, selección y tecla → texto y selección nuevos). El punto de deshacer se agrega a
  mano antes de cada una: egui solo crea uno tras un segundo sin cambios.
- **Pestaña de búsqueda:** un estado opcional en `OpenTab`, como el de los agentes.
- **Pedidos al worker:** listar archivos y buscar llevan un número; se descartan las
  respuestas viejas. La búsqueda responde por repo.
- **Archivos sueltos:** los recorre la misma regla que descubre repos (carpetas
  ignoradas y hasta 4 niveles), y se buscan con `git grep --no-index`.
- **Marcas:** el worker ya lee la versión de git para `Diff`; el editor la conserva y
  recalcula la diferencia por líneas al dejar de escribir.
- **Color en segundo plano:** el estado de `EditorHighlighter` tiene que poder pasar de
  un hilo a otro (hoy usa `Rc`).
- **Saltar a una línea** reutiliza `go_to_line`, de la etapa 2.

## Casos borde

- Un resultado cuyo archivo cambió desde la búsqueda abre en la línea que tenía.
- Un archivo borrado del disco pero todavía en git no aparece en `Ctrl+P`.
- Un repo que falla al buscar no frena a los demás; se dice cuál falló.
- Una expresión regular inválida muestra el mensaje de git bajo el campo.
- Repos dentro de otro repo: cada archivo aparece una sola vez.
- Archivos con fin de línea de Windows, acentos y emojis: las ediciones no los rompen.
- Cerrar la pestaña de búsqueda descarta los resultados y lo que falte llegar.

## Pruebas

Automáticas:

- Orden de los resultados de `Ctrl+P`, varias palabras y `:línea`.
- Cada edición: `Tab` y `Shift+Tab` con y sin selección, `Enter`, cierre de bloque,
  comentar, reemplazar; con acentos, y deshacer de a una.
- Detección del nivel de sangría.
- Lectura de `git ls-files` y `git grep` sobre un repo real de prueba: ignorados, nuevos,
  borrados, binarios y nombres con espacios.
- Marcas: agregada, modificada, borrada al comienzo, en el medio y al final.
- Pestaña de paso: se reemplaza, y queda fija al editarla.
- Recargar un archivo que no cambió conserva el editor en pantalla.

A mano: los atajos con el teclado en una terminal, recorrer resultados con los dos
grupos, y abrir y guardar un archivo de 2.000 líneas de `esmoda` midiendo la pausa.

## Documentos

`README.md`: funciones y tabla de atajos.

## A criterio de quien lo construya

Colores exactos, tamaños, íconos de las tres opciones y cómo se reparte el código entre
archivos, siguiendo lo que ya existe.
