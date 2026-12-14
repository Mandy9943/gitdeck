# Dictado por voz a agentes — diseño

Fecha: 2026-12-14 · Estado: borrador para aprobar

## Por qué

Cesar quiere dictarles prompts a los agentes abiertos en GitDeck en vez de
tipearlos. Lo va a usar sobre todo en la PC del trabajo (Intel i5-1135G7,
4 núcleos / 8 hilos, 16 GB de RAM, sin GPU, Ubuntu), donde en paralelo corren
varios servidores de API, frontend, base de datos, Redis y Docker. Dos
condiciones mandan sobre todo lo demás:

1. **Nada sale de la máquina.** La política de uso de IA del trabajo no le
   permite mandar sus prompts a servicios de terceros (Google, OpenAI, Groq…).
2. **GitDeck no les puede robar recursos a los otros programas.** Es la razón de
   ser de GitDeck.

Es una prueba. Si en la PC del trabajo convence, queda; si no, se revisa.

## Elección del motor (ya decidida, con benchmark)

Benchmark del 2026-12-14 con 4 clips de dictado real de Cesar (2,5 min, ~400
palabras), en Docker sin red y limitado a 2 y a 4 núcleos lentos (E-cores de un
i7-12700H) para simular la PC del trabajo:

| Modelo | WER | RAM pico | 15 s de dictado, 2 núcleos |
|---|---|---|---|
| whisper base q5 | 26,8 % | 230 MB | 3 s, inutilizable por precisión |
| whisper small q5 | 13,8 % | 495 MB | 10 s |
| whisper large-v3-turbo q5 | 8,9 % | 840 MB | 50 s, demasiado lento |
| **Parakeet TDT 0.6B v3 int8 (sherpa-onnx)** | **11,6 %** | **~1,9 GB*** | **3 s** |

\* Medido con Python + onnxruntime. Hay que volver a medirlo en Rust.

**Elegido: Parakeet v3 int8.** Es la mejor relación entre precisión y
velocidad en CPU. Su contra es la RAM mientras está cargado, y por eso existe el
proceso hijo descrito más abajo.

## Objetivos

- Dictar en la pestaña de agente abierta y ver el texto aparecer **frase por
  frase mientras se habla**, no todo al final.
- 100 % local: el audio y el texto nunca salen de la máquina.
- **Costo cero en reposo:** sin dictar, GitDeck no tiene el modelo en memoria ni
  ningún hilo de audio vivo.
- Todo dentro del binario de GitDeck al compilar. Lo único que va aparte es el
  modelo, que se descarga una vez.

## No objetivos

- Dictar en otros campos (mensaje de commit, editor, buscador).
- Ver palabra por palabra en vivo: alcanza con frases.
- APIs en la nube, GPU o elegir entre varios modelos.
- Un atajo global del sistema que funcione fuera de GitDeck.

## Anti-objetivos (fallaría aunque funcione)

- Que GitDeck en reposo use más RAM o CPU que hoy.
- Que el texto dictado se envíe solo, con un Enter automático. Cesar siempre
  revisa y manda.
- Que una falla del motor de voz tire GitDeck abajo.
- Que el texto termine en otra pestaña distinta de la que estaba dictando.

## Enfoques considerados

1. **Dentro del mismo proceso** (un hilo con el modelo). Es más simple, pero al
   descargar el modelo el gestor de memoria puede no devolverle al sistema
   parte de los ~2 GB, y si el motor nativo falla se cae GitDeck.
2. **Proceso hijo con el mismo binario (`gitdeck --dictate`).** ← *Elegido por
   Cesar.* Al morir el hijo, el sistema recupera toda la RAM, y una falla del
   motor solo afecta al dictado. Sigue siendo un solo binario. Cuesta un poco más
   de código para comunicar los procesos y ~1–2 s de arranque en frío.
3. Un servicio aparte o un script en Python: descartado, porque obliga a instalar
   cosas fuera de GitDeck.

## Diseño

### Flujo

```
Cesar activa el dictado en la pestaña de agente X
  └─ ¿el modelo está en disco? no → modal de descarga (ver más abajo)
  └─ GitDeck lanza `gitdeck --dictate <dir-del-modelo>` (o reusa el hijo, si vive)
        hijo: micrófono (pw-record) → 16 kHz mono → VAD Silero → frase → Parakeet
        hijo → stdout: una línea JSON por evento
  └─ GitDeck lee stdout en un hilo → evento a la UI
        frase → reemplazos de vocabulario → `TermState::paste` en la pestaña X
Cesar desactiva el dictado
  └─ GitDeck le escribe `stop` por stdin → el hijo transcribe lo pendiente, emite
     la última frase y queda esperando sin micrófono
  └─ 60 s sin un nuevo `start` → el hijo termina solo y libera todo
```

### El proceso hijo (`--dictate`)

- `main.rs` revisa `--dictate <dir>` **antes** de interpretar el argumento como
  workspace. En ese modo no abre ninguna ventana.
- **Protocolo por stdin**, una línea por comando: `start` abre el micrófono y
  empieza a escuchar; `stop` cierra el micrófono y vacía lo pendiente. EOF o un
  error de stdin hace terminar el hijo, así nunca queda huérfano si GitDeck muere.
- **Protocolo por stdout**, JSON por línea:
  - `{"ev":"ready"}` cuando el modelo terminó de cargar.
  - `{"ev":"listening"}`
  - `{"ev":"text","text":"…"}`
  - `{"ev":"idle"}` cuando terminó de vaciar después de un `stop`.
  - `{"ev":"error","msg":"…"}`
- **Audio:** el grabador del sistema, `pw-record` (o `arecord` si no hay
  PipeWire), pedido directamente en 16 kHz mono f32 por stdout. Así compilar
  GitDeck no necesita headers de audio ni `pkg-config` (antes `cpal` los
  pedía). Si el grabador termina solo, el hijo emite `error`.
- **Corte en frases:** el VAD Silero de sherpa-onnx (`silero_vad.onnx`, ~2 MB,
  se baja junto con el modelo). Cada segmento de voz que cierra el VAD se
  decodifica con el reconocedor offline de Parakeet. Los segmentos muy largos
  se cortan a un máximo de ~20 s (valor del builder) para que nunca haya una
  espera larga.
- **Arranque sin interfaz:** en modo `--dictate` no se inicializa eframe ni
  ninguna conexión al display.
- **Micrófono:** solo el dispositivo de entrada por defecto. En Ubuntu con
  PipeWire lo elige PipeWire.
- **Hilos:** `num_threads = 2` por defecto, para dejar el resto del CPU a los
  otros programas.
- **Inactividad:** el hijo termina a los 60 s de **su último `stop`** si no
  llega un `start` nuevo.
- Crate: `sherpa-onnx` oficial (2.0.4, enlace estático por defecto). Es la
  misma versión del núcleo que se midió en el benchmark.

### Lado de GitDeck

- **Gestor del dictado:** lanza y reusa el hijo, escribe `start`/`stop` y lee el
  stdout en un hilo propio. Le manda eventos a la UI con el mismo patrón de
  `mpsc` que usa `worker.rs`.
- **Destino fijo** (decisión de Cesar): al activar se recuerda la pestaña de
  agente. **Cambiar de pestaña, o cerrarla, apaga el dictado**: se manda
  `stop`, y lo que quedaba pendiente se pega en la pestaña original (cada
  pestaña tiene su `TermState` en `AgentTab` aunque no esté visible). Así nunca
  cae texto donde Cesar no lo está viendo. Si la sesión de la pestaña se
  desconecta a mitad del dictado, el dictado se apaga con un aviso, en vez de
  descartar frases en silencio.
- **Pegado:** se usa `TermState::paste` (bracketed paste si el agente lo pide),
  **sin** Enter. Entre frases va un espacio.
- **Vocabulario:** un mapa de reemplazos en la config (`dictation_replacements`),
  aplicado a cada frase sin distinguir mayúsculas y solo a palabras completas.
  Es un campo nuevo con default de serde, así que las configs que ya existen
  cargan sin problema. Los valores por defecto se aplican en memoria y no se
  escriben al archivo.
  Trae por defecto `Cloud Code → Claude Code` y `Header/Hedder → Herdr`, los
  errores que se vieron en el benchmark. Cesar lo extiende editando la config.
- **Cómo se activa:** un botón de micrófono en la barra de la pestaña de agente
  y un atajo de teclado (propuesta: `Ctrl+Shift+Space`). Las dos formas
  alternan prendido y apagado. El atajo se intercepta antes de reenviar las
  teclas al terminal, porque hoy el terminal enfocado se queda con todas
  (`Ctrl+Space` sería NUL). *Decisión mía:* `Esc` **no** apaga el dictado,
  porque los agentes lo usan para interrumpir una ejecución y tiene que
  seguir llegándoles.
- **Indicador:** en la pestaña y en la barra de estado, con los estados
  "cargando modelo…", "● escuchando", "transcribiendo…" y error.

### Descarga del modelo

- La primera vez que se activa el dictado, un modal explica qué se baja, de
  dónde y cuánto pesa (~640 MB de Parakeet + ~2 MB de VAD, desde los releases de
  GitHub de k2-fsa/sherpa-onnx), y pide confirmación.
- Se baja con `curl` y `tar` del sistema, igual que GitDeck usa `git` y `docker`
  del sistema: no se suma un cliente HTTP al binario. El modal muestra el
  progreso.
- Se guarda en `~/.local/share/gitdeck/models/parakeet-tdt-0.6b-v3-int8/` (vía
  `dirs::data_dir()`). Se escribe primero en un directorio temporal y se mueve
  al final, para que una descarga cortada nunca quede como modelo válido. Se
  verifica el sha256 de cada archivo contra valores fijados en el código.
  *Decisión mía:* esos valores se sacan del archivo bajado en el benchmark,
  el asset `sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8.tar.bz2` del tag
  `asr-models`:
  - `encoder.int8.onnx` `269c3819b33395c9a85b68afa6378d76cb52ccb2f38cb9e657285c23e0a1ebe8`
  - `decoder.int8.onnx` `0222a86147299d4dee90edf95b6d13827edb42ad8b7c9cf0b2582f030937c0b5`
  - `joiner.int8.onnx` `cbd02f3696e9944970111fb439d9c3fd365a80374565f13f2b9c7007d253fc98`
  - `tokens.txt` `d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d`
  - Silero VAD: se fija al implementar.

  Descomprimir necesita `bzip2`, que Ubuntu trae por defecto.

### Errores y casos borde

- No hay micrófono o no se puede abrir: `error`, se muestra, el dictado se apaga.
- El hijo muere de golpe: se apaga el dictado, se muestra un error y el próximo
  intento lanza un hijo nuevo.
- Modelo corrupto o incompleto: error, con la opción de volver a bajarlo.
- La pestaña de agente todavía no está conectada a Herdr: `paste` descarta lo
  que llega hasta que esté viva, así que el dictado se habilita solo con la
  pestaña conectada.
- Cerrar GitDeck: se cierra el stdin del hijo, y el hijo termina.

### Build

- Nueva dependencia: `sherpa-onnx` (estático). En tiempo de ejecución usa
  `pw-record` o `arecord` del sistema. El binario crece unos 20 MB por onnxruntime.
- Si `sherpa-onnx-sys` baja binarios precompilados durante el build, se
  documenta en el README.

### Pruebas

- Unitarias, de lo que puede romperse: los reemplazos de vocabulario (palabra
  completa, sin distinguir mayúsculas) y el parseo del protocolo JSON del hijo.
- Manual en la PC del trabajo, con los servidores corriendo. **Criterio para
  que se quede** (decisión de Cesar):
  - RAM pico del proceso de dictado de **1,5 GB o menos**;
  - cada frase aparece **3 s o menos** después de terminar de decirla;
  - GitDeck en reposo igual que antes.
- **Si no se cumple, se pasa a whisper small.** Por eso el motor queda detrás
  de una interfaz chica (cargar el modelo y transcribir un segmento) y el
  modelo se describe en una tabla con URL, archivos y hashes. sherpa-onnx
  también corre Whisper, así que el cambio es solo de modelo y de
  configuración, sin dependencias nuevas. Ojo: whisper small se midió con
  whisper.cpp, no con sherpa-onnx, así que habría que volver a medirlo.

## Queda a criterio del builder

- El remuestreo concreto, los parámetros finos del VAD (silencio mínimo para
  cortar) y el corte máximo por segmento.
- Si el gestor vive en un módulo nuevo (`src/dictation/`) o en uno existente.
- El ícono y la ubicación exacta del botón en la barra de la pestaña.
