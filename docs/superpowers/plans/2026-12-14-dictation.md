# Dictado por voz a agentes — plan de implementación

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** En una pestaña de agente, Cesar activa el dictado y el texto aparece en el prompt del agente frase por frase, transcrito localmente con Parakeet v3 en un proceso hijo que libera toda la RAM al terminar.

**Architecture:** Lógica pura y el proceso hijo en la librería (`src/dictation/`): protocolo JSON por línea, reemplazos de vocabulario, manifiesto/descarga/verificación del modelo, y el bucle del hijo (cpal → remuestreo → VAD Silero → Parakeet). `main.rs` entra en modo hijo con `--dictate <dir>` antes de tocar eframe. En el binario, `src/dictation_service.rs` lanza o reusa el hijo y habla con la UI por `mpsc`, igual que `herdr_service.rs`. La UI suma el botón, el atajo, el indicador, el modal de descarga y la regla de "cambiar de pestaña apaga".

**Tech Stack:** Rust 2024, eframe/egui 0.38, `sherpa-onnx` 2.0.4 (estático), `cpal` 0.18, `serde_json`; `curl`, `tar`/`bzip2` y `sha256sum` del sistema.

**Spec:** `docs/superpowers/specs/2026-12-14-dictation-design.md`

## Global Constraints

- **Nada sale de la máquina** salvo la descarga del modelo, que Cesar confirma en un modal. Sin APIs en la nube.
- GitDeck en reposo **no** carga el modelo ni abre el micrófono: todo eso vive solo en el proceso hijo.
- Proceso hijo = el mismo binario: `gitdeck --dictate <dir-del-modelo>`. Sin ventana, sin eframe.
- Protocolo stdin: líneas `start` / `stop`; EOF → el hijo termina. Protocolo stdout: JSON por línea `{"ev":"ready"}`, `{"ev":"listening"}`, `{"ev":"text","text":"…"}`, `{"ev":"idle"}`, `{"ev":"error","msg":"…"}`.
- `num_threads = 2`. El hijo termina a los **60 s de su último `stop`**. Segmentos de voz de **20 s máximo**.
- El texto se pega con `TermState::paste`, **nunca con Enter**, con un espacio entre frases.
- **Cambiar de pestaña, cerrarla o que se desconecte su sesión apaga el dictado**; lo pendiente termina en la pestaña original.
- Atajo `Ctrl+Shift+Space`, interceptado antes de llegar al PTY. `Esc` **no** se toca: sigue yendo al agente.
- Modelo: asset `sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8.tar.bz2` del tag `asr-models` de `github.com/k2-fsa/sherpa-onnx`, guardado en `dirs::data_dir()/gitdeck/models/parakeet-tdt-0.6b-v3-int8/`. sha256:
  - `encoder.int8.onnx` `269c3819b33395c9a85b68afa6378d76cb52ccb2f38cb9e657285c23e0a1ebe8`
  - `decoder.int8.onnx` `0222a86147299d4dee90edf95b6d13827edb42ad8b7c9cf0b2582f030937c0b5`
  - `joiner.int8.onnx` `cbd02f3696e9944970111fb439d9c3fd365a80374565f13f2b9c7007d253fc98`
  - `tokens.txt` `d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d`
  - `silero_vad.onnx` (`…/releases/download/asr-models/silero_vad.onnx`): su sha256 se fija en la Task 2.
- Reemplazos por defecto (en memoria, no se escriben a la config): `Cloud Code→Claude Code`, `Header→Herdr`, `Hedder→Herdr`. Se aplican a palabras completas y sin distinguir mayúsculas; los de la config del usuario pisan a los default.
- Commits: Conventional Commits (`feat(dictation): …`), **sin ningún trailer o footer de atribución a IA** (ni `Co-Authored-By`, ni "Generated with"). Los commits son de Cesar.
- Antes de builds o tests pesados: chequear la carga y la memoria (`/proc/loadavg`, `free -m`). Si la máquina está cargada, esperar o avisar.
- Código: reusar lo existente (toasts, `ModalState`, `theme`, `icons`, el patrón de `herdr_service.rs`) y no agregar comentarios que repitan el código.

## Review Focus

1. **GitDeck muere o se cierra con el hijo vivo** → el hijo ve EOF en stdin y termina, sin quedar huérfano con ~2 GB. *(Task 3: test `child_exits_on_stdin_eof`.)*
2. **El hijo muere de golpe** (OOM killer, segfault de onnxruntime) → el dictado se apaga con un error y el próximo intento lanza un hijo nuevo. *(Task 4: test `unexpected_exit_reports_error_and_allows_restart`.)*
3. **Descarga cortada o archivo alterado** → nunca queda como modelo válido, y reintentar funciona. *(Task 2: tests `failed_download_leaves_no_model` y `hash_mismatch_is_rejected`.)*
4. **Cambio de pestaña con una frase todavía transcribiéndose** → esa frase cae en la pestaña original, no en la visible. *(Task 5: test `late_phrase_goes_to_original_tab`.)*
5. **No hay micrófono o está ocupado** → evento `error`, sin colgarse en "cargando". *(Task 3: el error de `open_default_input` se emite como `ChildEvent::Error`; test `start_without_device_emits_error` con un dispositivo inexistente inyectado.)*

---

### Task 1: Protocolo y reemplazos de vocabulario

**Files:**
- Create: `src/dictation/mod.rs`, `src/dictation/protocol.rs`, `src/dictation/replace.rs`
- Modify: `src/lib.rs` (sumar `pub mod dictation;`), `src/config.rs` (campo nuevo)

**Interfaces:**
- Produces:
  - `pub enum ChildEvent { Ready, Listening, Text(String), Idle, Error(String) }` con `pub fn encode(&self) -> String` (una línea JSON sin `\n`) y `pub fn parse(line: &str) -> Option<ChildEvent>`.
  - `pub enum ChildCommand { Start, Stop }` con `encode(&self) -> &'static str` y `parse(line: &str) -> Option<ChildCommand>` (ignora espacios alrededor).
  - `pub const DEFAULT_REPLACEMENTS: &[(&str, &str)]`
  - `pub fn effective_replacements(user: &[(String, String)]) -> Vec<(String, String)>`: los default más los del usuario; si coinciden en la clave (sin distinguir mayúsculas), gana el del usuario.
  - `pub fn apply_replacements(text: &str, map: &[(String, String)]) -> String`
  - `AppConfig.dictation_replacements: Vec<(String, String)>`, con `#[serde(default)]` (ya está a nivel struct) y default vacío.

- [ ] **Step 1: Tests que fallan, en `src/dictation/protocol.rs` y `src/dictation/replace.rs`**

```rust
#[test]
fn events_roundtrip_through_one_line() {
    for ev in [ChildEvent::Ready, ChildEvent::Listening, ChildEvent::Idle,
               ChildEvent::Text("hola \"mundo\"\nsegunda".into()), ChildEvent::Error("sin micrófono".into())] {
        let line = ev.encode();
        assert!(!line.contains('\n'));
        assert_eq!(ChildEvent::parse(&line), Some(ev));
    }
    assert_eq!(ChildEvent::parse(r#"{"ev":"text","text":"a"}"#), Some(ChildEvent::Text("a".into())));
    assert_eq!(ChildEvent::parse("basura"), None);
    assert_eq!(ChildCommand::parse(" stop \n"), Some(ChildCommand::Stop));
}

#[test]
fn replacements_match_whole_words_ignoring_case() {
    let map = effective_replacements(&[]);
    assert_eq!(apply_replacements("usá cloud code y Header", &map), "usá Claude Code y Herdr");
    assert_eq!(apply_replacements("Headers y Cloud Codex", &map), "Headers y Cloud Codex");
    assert_eq!(apply_replacements("(Hedder).", &map), "(Herdr).");
}

#[test]
fn user_replacements_override_defaults() {
    let map = effective_replacements(&[("header".into(), "HEADER".into())]);
    assert_eq!(apply_replacements("el Header", &map), "el HEADER");
}
```

- [ ] **Step 2: Correr y ver que fallan.** `cargo test --lib dictation::` → no compila (faltan los tipos).
- [ ] **Step 3: Implementar.** `ChildEvent` con `serde` (`#[serde(tag = "ev", rename_all = "lowercase")]`, `Text { text }` y `Error { msg }` mapeados a los nombres del protocolo). Para `apply_replacements`, sin crate de regex: recorrer el texto buscando cada clave sin distinguir mayúsculas y aceptar la coincidencia solo si los caracteres vecinos no son `char::is_alphanumeric`. Sumar el campo a `AppConfig` y a su `Default`.
- [ ] **Step 4: Correr y ver que pasan.** `cargo test --lib dictation::` → PASS. También pasa `cargo test config`, si existe.
- [ ] **Step 5: Commit.** `git add src/dictation src/lib.rs src/config.rs && git commit -m "feat(dictation): add child protocol and vocabulary replacements"`

---

### Task 2: Manifiesto, descarga y verificación del modelo

**Files:**
- Create: `src/dictation/model.rs`
- Test: en el mismo archivo (`#[cfg(test)]`); fixtures generadas en un directorio temporal dentro del test

**Interfaces:**
- Consumes: nada de otras tasks.
- Produces:
  - `pub struct ModelFile { pub name: &'static str, pub sha256: &'static str }`
  - `pub struct ModelSpec { pub id: &'static str, pub archive_url: &'static str, pub archive_root: &'static str, pub archive_bytes: u64, pub files: &'static [ModelFile], pub extra: &'static [(&'static str /*url*/, ModelFile)] }`: `extra` son archivos sueltos (el VAD).
  - `pub const PARAKEET_V3: ModelSpec` (id `parakeet-tdt-0.6b-v3-int8`, `archive_root` `sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8`).
  - `pub fn models_root() -> Option<PathBuf>`: `dirs::data_dir()/gitdeck/models`.
  - `pub fn installed_dir(spec: &ModelSpec, root: &Path) -> Option<PathBuf>`: devuelve `Some` solo si existe `root/<id>/.verified`.
  - `pub enum DownloadProgress { Bytes { done: u64, total: u64 }, Verifying, Done(PathBuf), Failed(String) }`
  - `pub fn download(spec: &ModelSpec, root: &Path, progress: &dyn Fn(DownloadProgress)) -> Result<PathBuf, String>`

- [ ] **Step 1: Fijar el sha256 del VAD.** Bajar `silero_vad.onnx`, correr `sha256sum` y poner ese valor en `PARAKEET_V3.extra`. Medir también el tamaño exacto del tar para `archive_bytes`. *(La descarga ya está autorizada por Cesar para este fin.)*
- [ ] **Step 2: Tests que fallan.** El helper `fixture_spec(dir)` arma un `tar.bz2` chico con `tar cjf` (dos archivos de texto) y un spec con URLs `file://…`, que `curl` acepta.

```rust
#[test]
fn download_installs_and_marks_verified() {
    let (spec, root) = fixture_spec(/* hashes correctos */);
    let dir = download(&spec, &root, &|_| {}).unwrap();
    assert_eq!(installed_dir(&spec, &root), Some(dir.clone()));
    assert!(dir.join("a.txt").exists() && dir.join("vad.onnx").exists());
}

#[test]
fn hash_mismatch_is_rejected() {
    let (spec, root) = fixture_spec(/* un hash cambiado */);
    assert!(download(&spec, &root, &|_| {}).unwrap_err().contains("a.txt"));
    assert_eq!(installed_dir(&spec, &root), None);
}

#[test]
fn failed_download_leaves_no_model() {
    let (spec, root) = fixture_spec_with_url("file:///no/existe.tar.bz2");
    assert!(download(&spec, &root, &|_| {}).is_err());
    assert_eq!(installed_dir(&spec, &root), None);
    assert!(!root.join(format!("{}.partial", spec.id)).exists());
}
```

- [ ] **Step 3: Correr y ver que fallan.** `cargo test --lib dictation::model` → no compila.
- [ ] **Step 4: Implementar `download`.** Usa `root/<id>.partial/`: borrarlo si existe; correr `curl -fsSL -o <partial>/archive.tar.bz2 <url>` en un hilo mientras el hilo principal informa `Bytes` según el tamaño del archivo, cada 250 ms; `tar xjf` dentro de `.partial`; bajar los `extra` con `curl`; con `Verifying`, correr `sha256sum` sobre cada archivo y comparar; mover `<partial>/<archive_root>` y los `extra` a `root/<id>`; escribir `.verified`; borrar `.partial`. Ante cualquier error, borrar `.partial` y devolver `Err` nombrando el archivo o comando que falló. Si `curl`, `tar` o `sha256sum` no están en el sistema, el error lo dice.
- [ ] **Step 5: Correr y ver que pasan.** `cargo test --lib dictation::model` → PASS.
- [ ] **Step 6: Commit.** `feat(dictation): download and verify the speech model`

---

### Task 3: Proceso hijo `--dictate` (audio, VAD, Parakeet)

**Files:**
- Modify: `Cargo.toml` (agregar `sherpa-onnx = "2.0.4"` y `cpal = "0.18"`), `src/main.rs`, `src/dictation/mod.rs`, `README.md` (sección Build: `libasound2-dev`)
- Create: `src/dictation/engine.rs`, `src/dictation/audio.rs`, `src/dictation/child.rs`
- Test: `tests/dictation_child.rs`

**Interfaces:**
- Consumes: `ChildEvent`/`ChildCommand` (Task 1), `PARAKEET_V3` (Task 2, para los nombres de archivo).
- Produces:
  - `pub trait Transcriber { fn transcribe(&self, samples_16k: &[f32]) -> String; }` y `pub struct ParakeetEngine` con `pub fn load(dir: &Path, threads: i32) -> Result<Self, String>`: ese trait es la salida si hay que cambiar a whisper small.
  - `pub struct Segmenter` (VAD Silero, `max_speech_duration = 20.0`) con `pub fn load(vad_path: &Path) -> Result<Self, String>`, `pub fn push(&mut self, samples_16k: &[f32]) -> Vec<Vec<f32>>` (segmentos cerrados) y `pub fn flush(&mut self) -> Vec<Vec<f32>>`.
  - `pub fn open_input(device: Option<&str>, tx: mpsc::Sender<Vec<f32>>) -> Result<cpal::Stream, String>`: `None` = dispositivo por defecto. Entrega audio mono a 16 kHz, remuestreado con `sherpa_onnx::LinearResampler`.
  - `pub fn run_child(model_dir: &Path, input: impl BufRead + Send + 'static, out: impl Write) -> i32`
  - `pub const IDLE_EXIT: Duration = Duration::from_secs(60)`
  - Binario: `gitdeck --dictate <dir>` → `std::process::exit(run_child(dir, stdin().lock(), stdout()))`.

- [ ] **Step 1: Prerrequisito de build.** `pkg-config --exists alsa`. Si falla, **Cesar** corre `sudo apt install libasound2-dev`: es un comando con sudo y no lo corre el agente. Agregar las dos dependencias y correr `cargo build`. Si `sherpa-onnx-sys` baja binarios precompilados durante el build, anotar de dónde en `README.md`.
- [ ] **Step 2: Tests que fallan en `tests/dictation_child.rs`.** Los que necesitan el modelo se saltean solos si no está `GITDECK_TEST_MODEL_DIR`, que apunta a un modelo instalado.

```rust
#[test]
fn missing_model_emits_error_and_exits() {
    let mut child = spawn_child("/no/existe");
    let status = wait_timeout(&mut child, Duration::from_secs(5)).expect("el hijo no terminó");
    assert!(!status.success());
    assert!(first_line(&mut child).contains(r#""ev":"error""#));
}

#[test]
fn child_exits_on_stdin_eof() {
    let Some(dir) = model_dir_from_env() else { return };
    let mut child = spawn_child(dir);
    assert!(first_line(&mut child).contains(r#""ev":"ready""#));
    drop(child.stdin.take());
    let status = wait_timeout(&mut child, Duration::from_secs(5)).expect("el hijo no terminó al cerrar stdin");
    assert!(status.success());
}

#[test]
fn spanish_wav_becomes_text_through_vad_and_engine() {
    let Some(dir) = model_dir_from_env() else { return };
    let mut seg = Segmenter::load(&dir.join("silero_vad.onnx")).unwrap();
    let engine = ParakeetEngine::load(&dir, 2).unwrap();
    let samples = read_wav_16k(&dir.join("test_wavs/es.wav"));
    let mut text = String::new();
    for chunk in samples.chunks(1600) { for s in seg.push(chunk) { text += &engine.transcribe(&s); } }
    for s in seg.flush() { text += &engine.transcribe(&s); }
    assert!(text.split_whitespace().count() >= 3, "texto: {text}");
}

#[test]
fn start_without_device_emits_error() {
    let (tx, _rx) = mpsc::channel();
    assert!(open_input(Some("dispositivo-que-no-existe"), tx).is_err());
}
```

- [ ] **Step 3: Correr y ver que fallan.** `cargo test --test dictation_child` → no compila.
- [ ] **Step 4: Implementar `engine.rs`.** `OfflineRecognizer` con `OfflineTransducerModelConfig` (los cuatro archivos de `PARAKEET_V3`), `model_type = "nemo_transducer"` y `num_threads = threads`. Es el mismo setup que `parakeet_worker.py` del benchmark. Un `OfflineStream` por segmento.
- [ ] **Step 5: Implementar `audio.rs`.** Abrir el dispositivo con cpal (por defecto o por nombre), pasar a mono promediando canales, aceptar `f32` o `i16`, remuestrear a 16 kHz y mandar por `tx`.
- [ ] **Step 6: Implementar `child.rs`.**
  - **Arranque:** carga el modelo y el VAD; si falla, emite `Error` y devuelve 1. Si carga bien, emite `Ready`.
  - **Hilo de stdin:** reenvía cada `ChildCommand` a un canal. Ante EOF manda una señal de salida.
  - **Bucle principal:** `recv_timeout(100 ms)` sobre comandos y audio.
    - `Start`: abre el stream y emite `Listening`; si falla, emite `Error`.
    - Audio: `push`, y cada segmento cerrado se transcribe y sale como `Text`, si no viene vacío.
    - `Stop`: cierra el stream, hace `flush`, transcribe lo que quedaba, emite `Idle` y anota la hora del `stop`.
    - Sale con 0 si pasaron `IDLE_EXIT` desde el último `stop` sin un `Start` nuevo, o si llegó EOF.
  - **stdout:** se hace flush después de cada línea.
- [ ] **Step 7: Modo hijo en `main.rs`.** Revisar `--dictate` antes de `parse_cli_workspace` y antes de cualquier código de eframe.
- [ ] **Step 8: Correr y ver que pasan.** Primero chequear la carga del sistema. `cargo test --test dictation_child` → PASS. Después `GITDECK_TEST_MODEL_DIR=<dir> cargo test --test dictation_child` → PASS, incluyendo el wav en español.
- [ ] **Step 9: Prueba manual con micrófono.** `printf 'start\n' | (cat; sleep 15; printf 'stop\n') | ./target/debug/gitdeck --dictate <dir>`: hablar, ver llegar las líneas `text` y anotar el RSS pico con `/usr/bin/time -v`.
- [ ] **Step 10: Commit.** `feat(dictation): headless --dictate child with VAD and Parakeet`

---

### Task 4: Servicio de dictado en GitDeck

**Files:**
- Create: `src/dictation_service.rs`
- Modify: `src/main.rs` (`mod dictation_service;`)

**Interfaces:**
- Consumes: `ChildEvent`, `ChildCommand` (Task 1).
- Produces:
  - `pub enum ServiceEvent { Child(ChildEvent), Exited }`: `Exited` se emite cuando el hijo cierra stdout.
  - `pub struct DictationService` con:
    - `pub fn new(program: PathBuf, model_dir: PathBuf) -> Self`. En la app, `program` es `std::env::current_exe()`.
    - `pub fn start(&mut self) -> Result<(), String>`: lanza el hijo si no hay uno vivo y escribe `start`.
    - `pub fn stop(&mut self)`: escribe `stop` y no hace nada si no hay hijo.
    - `pub fn poll(&mut self) -> Vec<ServiceEvent>`
    - `pub fn is_running(&self) -> bool`
  - `Drop` cierra stdin; no mata al hijo, que termina solo al ver EOF.
  - Un hilo lector por hijo, `mpsc` hacia la UI y un `ctx.request_repaint()` por evento, igual que `herdr_service.rs`. El servicio guarda un `egui::Context` opcional con `set_repaint(ctx)`.

- [ ] **Step 1: Tests que fallan.** Usan como `program` un script `sh` de fixture escrito en un directorio temporal, que imprime líneas JSON. El servicio lo lanza como `program --dictate <dir>`.

```rust
#[test]
fn events_from_child_reach_poll() {
    let svc = service_with_script(r#"read l; echo '{"ev":"ready"}'; echo '{"ev":"text","text":"hola"}'; read l"#);
    // tras start(): Ready, Text("hola")
}

#[test]
fn unexpected_exit_reports_error_and_allows_restart() {
    let mut svc = service_with_script(r#"read l; echo '{"ev":"listening"}'; exit 3"#);
    svc.start().unwrap();
    let evs = poll_until(&mut svc, |e| matches!(e, ServiceEvent::Exited));
    assert!(evs.contains(&ServiceEvent::Exited));
    assert!(!svc.is_running());
    svc.start().unwrap();               // lanza un hijo nuevo
    assert!(svc.is_running());
}
```

- [ ] **Step 2: Correr y ver que fallan.** `cargo test --bin gitdeck dictation_service` → no compila.
- [ ] **Step 3: Implementar.** `Command::new(program).args(["--dictate", model_dir])` con stdin y stdout piped y stderr a `Stdio::null()`. `is_running` mira `try_wait`. `start` sobre un hijo muerto lo recolecta y lanza uno nuevo.
- [ ] **Step 4: Correr y ver que pasan.** `cargo test --bin gitdeck dictation_service` → PASS.
- [ ] **Step 5: Commit.** `feat(dictation): service that spawns and talks to the dictation child`

---

### Task 5: UI — botón, atajo, pegado, regla de pestaña, descarga

**Files:**
- Modify:
  - `src/ui/mod.rs`: `UiCommand::ToggleDictation(String)`, `UiCommand::DownloadDictationModel` y `ModalState::DictationModel { progress: Option<DownloadProgress>, error: Option<String> }`.
  - `src/ui/agent_term.rs`: `show_terminal` devuelve `bool`, que es `true` si se apretó `Ctrl+Shift+Space`. `forward_input` no reenvía esa tecla.
  - `src/ui/agent_view.rs`: botón y estado en el header; `show_agent_tab` recibe `dictation: Option<DictationBadge>`.
  - `src/ui/modals.rs`: modal de descarga.
  - `src/app.rs`: estado, comandos, `poll`, pegado, regla de pestaña y la barra de estado.
- Create: `src/dictation_ui.rs` (lógica pura del lado de la app)

**Interfaces:**
- Consumes: `DictationService`, `ServiceEvent` (Task 4); `download`, `installed_dir`, `models_root`, `PARAKEET_V3`, `DownloadProgress` (Task 2); `effective_replacements`, `apply_replacements` (Task 1); `TermState::paste`.
- Produces, en `src/dictation_ui.rs`:
  - `pub enum DictationPhase { Loading, Listening, Flushing, Error(String) }`
  - `pub struct DictationSession { pub target: String, pub phase: DictationPhase, pub pasted_any: bool }`
  - `pub fn phrase_to_paste(text: &str, pasted_any: bool) -> String`: agrega un espacio al principio si ya se pegó algo, y aplica `trim`.
  - `pub fn should_stop(target: &str, active_agent: Option<&str>) -> bool`: `true` si la pestaña activa no es el agente destino.
  - `pub fn route_text(session: &DictationSession) -> &str`: siempre `session.target`.
  - `pub enum DictationBadge { Loading, Listening, Flushing }`, para el header y la barra de estado.

- [ ] **Step 1: Tests que fallan en `src/dictation_ui.rs`.**

```rust
#[test]
fn phrases_are_joined_with_one_space_and_no_newline() {
    assert_eq!(phrase_to_paste(" hola ", false), "hola");
    assert_eq!(phrase_to_paste("mundo", true), " mundo");
}

#[test]
fn switching_or_closing_the_tab_stops() {
    assert!(!should_stop("w1:t2", Some("w1:t2")));
    assert!(should_stop("w1:t2", Some("w1:t3")));
    assert!(should_stop("w1:t2", None));
}

#[test]
fn late_phrase_goes_to_original_tab() {
    // Sesión con target "A" que ya se paró (phase Flushing) y pestaña activa "B":
    // la frase que llega se pega en A.
    let session = DictationSession { target: "A".into(), phase: DictationPhase::Flushing, pasted_any: true };
    assert_eq!(route_text(&session), "A");
}
```

- [ ] **Step 2: Correr y ver que fallan.** `cargo test --bin gitdeck dictation_ui` → no compila.
- [ ] **Step 3: Implementar `dictation_ui.rs`** con las funciones de arriba.
- [ ] **Step 4: Cablear `app.rs`.**
  - **Campos nuevos:** `dictation: Option<DictationService>`, `dictation_session: Option<DictationSession>` y `dictation_download: Option<mpsc::Receiver<DownloadProgress>>`.
  - **`ToggleDictation(addr)`:**
    - Si ya hay sesión, se para.
    - Si no, `installed_dir` decide: si no hay modelo, abre `ModalState::DictationModel`; si lo hay, crea el servicio si falta, llama a `start()` y arma la sesión en `Loading`.
    - El dictado se habilita solo si la pestaña tiene `term.session` viva. Si no, va un toast.
  - **Cada frame:**
    - `poll()` del servicio y de la descarga.
    - `Listening` → fase `Listening`.
    - `Text` → `apply_replacements` → `phrase_to_paste` → `paste` en la pestaña `route_text`. Si esa pestaña ya no existe, va un toast y la frase se descarta.
    - `Idle` → termina la sesión.
    - `Error` / `Exited` → la fase pasa a `Error` y sale un toast.
    - Después, `should_stop` con la pestaña activa: si da `true`, `stop()` y fase `Flushing`.
    - Si la pestaña destino perdió su `term.session` (se desconectó), también `stop()`, más un toast.
  - **Al cerrar la app:** se suelta el servicio, y su `Drop` cierra stdin.
- [ ] **Step 5: Atajo.**
  - En `forward_input`, el evento `Key { key: Key::Space, pressed: true, repeat: false, modifiers }` con `modifiers.matches_exact(COMMAND | SHIFT)` no se reenvía al PTY y deja la marca para que `show_terminal` devuelva `true`. Entonces `show_agent_tab` empuja `ToggleDictation(address)`.
  - En `handle_shortcuts`, el mismo atajo, sin terminal enfocado, alterna el dictado del agente de la pestaña activa.
- [ ] **Step 6: Header, barra de estado y modal.**
  - **Header:** botón `🎤 Dictar` o `■ Parar`, deshabilitado si `agent.finished`. Al lado, el estado: "cargando modelo…", "● escuchando" o "transcribiendo…".
  - **Barra de estado:** la misma etiqueta mientras haya sesión.
  - **Modal:** "Bajar modelo de voz (~640 MB, una sola vez, desde github.com/k2-fsa/sherpa-onnx). Se guarda en `<ruta>`. Después funciona sin internet." Botones Bajar y Cancelar. Mientras baja, muestra el progreso en MB. Si falla, muestra el error y un botón Reintentar. Al terminar, el modal se cierra y el dictado arranca en la pestaña que lo pidió. `download` corre en un hilo aparte.
- [ ] **Step 7: Correr y verificar.** Primero chequear la carga. `cargo test` → PASS completo. `cargo clippy --all-targets` → sin warnings nuevos.
- [ ] **Step 8: Verificación manual en esta máquina,** con un agente abierto:
  1. La primera vez aparece el modal y la descarga funciona.
  2. Las frases aparecen mientras se habla.
  3. Nunca se envía un Enter.
  4. Cambiar de pestaña apaga el dictado y lo pendiente cae en la pestaña original.
  5. `Esc` llega al agente.
  6. El RSS de GitDeck en reposo es igual que antes; mirar `ps -o rss` antes y después de dictar, y 70 s después de parar el hijo ya no existe.
- [ ] **Step 9: Commit.** `feat(dictation): dictate into the open agent tab`

---

### Task 6: Documentación y verificación en la PC del trabajo

**Files:**
- Modify: `README.md` (bullet "Voice dictation" en Features y `libasound2-dev` en Build)

- [ ] **Step 1: README.** En Features: qué hace, que es 100 % local, que el modelo de ~640 MB se baja una vez y dónde queda, el atajo `Ctrl+Shift+Space` y que nunca envía Enter.
- [ ] **Step 2: Commit.** `docs(dictation): document voice dictation`
- [ ] **Step 3: Pasarle a Cesar la checklist de la PC del trabajo,** a correr con sus servidores levantados:
  - RSS pico del hijo de **1,5 GB o menos**, medido con `ps -o rss -C gitdeck` mientras dicta.
  - Cada frase aparece **3 s o menos** después de terminar de decirla.
  - GitDeck en reposo igual que antes.
  - Si algo no se cumple, el siguiente paso es un `ModelSpec` de whisper small detrás del mismo `Transcriber`. Eso es un plan aparte.
