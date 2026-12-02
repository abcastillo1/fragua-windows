# Grabador de reuniones en Fragua

Notas de reuniones al nivel de Read.ai o Gemini en Meet, pero locales: Fragua graba la reunión
desde el propio equipo (video liviano de la pantalla, audio del sistema y del micrófono),
transcribe mientras ocurre, separa a los hablantes y al terminar deja un Markdown con resumen,
capítulos, decisiones y tareas. No es un bot que entra a la llamada: graba lo que tú ves y
escuchas. Audio, video y transcripción nunca salen del equipo; solo el resumen pasa por Claude
(opcional).

Primera versión: **Windows**. macOS después (ScreenCaptureKit da pantalla y audio del sistema
sin drivers extra).

## Alcance

Durante la reunión:
- Empieza con un clic: al comenzar una reunión de la agenda (plugin de Google) aparece
  "¿Grabar?"; también desde la tarjeta de la reunión, el launcher (`grabar`) o la paleta.
- Aviso al empezar: en muchos lugares hay que informar a los participantes que se graba.
- Indicador visible (punto rojo + tiempo) y **transcripción en vivo** en un panel: se
  transcribe por tramos de ~15 s mientras se graba, así al colgar ya está casi lista.
- Video de **la pantalla donde está la reunión**: la llamada y lo que compartas en ese monitor
  (al presentar, Meet no muestra lo compartido en su propia ventana).
- Formato liviano y legible: H.265 (HEVC), 10 fps, hasta 1080p, calidad constante pensada para
  texto (~100–200 MB/hora). Encoder por hardware cuando exista, si no x265.
- Audio en dos pistas: **sistema** (los demás) y **micrófono** (tú). El video lleva la mezcla.

Al terminar:
- **Quién dijo qué**: la pista del micrófono lleva tu nombre; la del sistema se separa por voces con
  diarización local (sherpa-onnx) en "Hablante 1, 2…". En la nota se asigna un nombre a cada
  voz (sugeridos de los invitados del calendario) y el `.md` se reescribe con los nombres.
- Transcripción local con whisper.cpp, con marcas de tiempo.
- Con Claude (`claude -p`): resumen breve, capítulos con tiempos, decisiones, tareas (responsable
  y fecha si se dijeron), preguntas abiertas y próximos pasos.
- Métricas: duración, tiempo de habla por persona.
- Borrador de correo de seguimiento con el resumen (plugin de Gmail): solo borrador, nunca se
  envía solo.
- Buscar en reuniones pasadas: los `.md` quedan en una carpeta indexada por la búsqueda de
  Fragua, y una herramienta MCP (`meetings_search`) deja a Claude consultarlas.

Archivos por reunión: `Documentos/Fragua/Reuniones/<AAAA-MM-DD HH.MM> <título>/` con
`reunion.mp4`, `reunion.md` y `speakers.json` (nombres asignados). Los WAV temporales se borran
al terminar.

Excluido (por ahora): nombres automáticos sin confirmar (el audio no los trae), subtítulos en el
video, varias pantallas, macOS.

## Formato de `reunion.md`

La transcripción usa el formato de las transcripciones de Meet: una línea por intervención
(`Nombre: texto`, uniendo lo seguido de la misma persona), sin hora en cada línea, y una marca
de tiempo sola en su línea cada ~75 s. La voz del micrófono lleva el nombre del usuario
(ajuste del plugin, por defecto el de la cuenta de Google), no "Tú".

```markdown
# Planificación Q3 — 2026-12-02 10:00 (47 min)
Participantes: Ariel Castillo, María, Pedro · Tiempo de habla: Ariel 38 %, María 41 %, Pedro 21 %

## Resumen
…
## Decisiones
- …
## Tareas
- [ ] María: enviar el presupuesto (viernes)
## Preguntas abiertas
- …
## Capítulos
- [00:00] Contexto · [07:30] Presupuesto · [31:10] Próximos pasos

## Transcripción
Roy: Ariel,
Ariel Castillo: Ecco, buen día.
Paul Ledesma: Hola, Ariel, ¿cómo estás? Buen día.


00:07:33

Paul Ledesma: ¿no? A ver si de alguna manera se podía verificar…
```

## Arquitectura

```
crates/recorder/              (nuevo, sin UI, con tests)
  audio.rs       WASAPI: loopback de la salida + micrófono → dos WAV, por tramos
  screen.rs      proceso ffmpeg (ddagrab del monitor) → video HEVC sin audio
  mux.rs         ffmpeg: video + mezcla de pistas → reunion.mp4
  transcript.rs  whisper-cli por tramo y pista → segmentos con tiempos
  diarize.rs     sherpa-onnx: segmentos de la pista del sistema → hablante
  note.rs        segmentos + hablantes + resumen → reunion.md (re-render al renombrar)
  tools.rs       dónde están ffmpeg / whisper-cli / sherpa-onnx / modelos
crates/app/src/plugins/recorder/
  mod.rs         manifest, ABOUT, ajustes (resumen sí/no, carpeta, calidad, preguntar al empezar)
  ui.rs          Grabar / Detener, indicador, panel en vivo, renombrar hablantes, progreso
```

- `whatsapp::transcribe` pasa a usar `recorder::tools` (una sola búsqueda de whisper/ffmpeg).
- Audio en Rust (WASAPI con `windows-sys`, ya es dependencia): ffmpeg en Windows no captura el
  *loopback* del sistema sin drivers virtuales.
- Sin polling: WASAPI por eventos; ffmpeg como proceso hijo que se detiene con `q` por stdin.
- Si la app se cierra o el disco se llena, se detiene y los archivos quedan válidos.

## Dependencias externas (las instala el usuario; la página del plugin dice qué falta)

- `ffmpeg` (`winget install Gyan.FFmpeg`).
- `whisper-cli` (whisper.cpp) + modelo ggml (`ggml-small.bin`, ~470 MB) en `~/.cache/whisper`.
- `sherpa-onnx` (binario de diarización) + sus modelos de segmentación y voz (~40 MB).

## Fases

1. `recorder::audio` — sistema + micrófono a WAV por tramos.
2. `screen` + `mux` — video del monitor y unión con el audio.
3. `transcript` — whisper por tramo y pista; panel de transcripción en vivo.
4. `diarize` + `note` — hablantes, renombrar, Markdown.
5. Resumen, capítulos y tareas con Claude; métricas.
6. Plugin: "¿Grabar?" al empezar la reunión, indicador, aviso de consentimiento.
7. Búsqueda (`meetings_search`) y borrador de correo de seguimiento.
8. DECISIONS.md (captura, formato, privacidad) y README.
