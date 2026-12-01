# Grabador de reuniones en Fragua

Graba una reunión (Meet u otra) desde el propio equipo: video liviano de la pantalla, audio del
sistema y del micrófono, y al terminar una transcripción local en Markdown con resumen. No es un
bot que entra a la llamada: graba lo que tú ves y escuchas.

Primera versión: **Windows**. macOS después (captura con ScreenCaptureKit, que también da el
audio del sistema sin drivers extra).

## Alcance

Incluido:
- Iniciar / detener desde la tarjeta de la reunión del plugin de Google ("Grabar"), desde el
  launcher (`grabar`) o la paleta de comandos. Indicador visible mientras graba (punto rojo +
  tiempo) en la barra lateral.
- Aviso al empezar: en muchos lugares hay que informar a los participantes que se graba.
- Video de **la pantalla donde está la reunión**: se ve la llamada y, si compartes pantalla o
  una ventana en ese monitor, lo que compartes (al presentar, Meet no muestra lo compartido en
  su propia ventana, así que grabar solo la ventana del navegador lo perdería).
- Formato liviano pero legible: H.265 (HEVC), 10 fps, hasta 1080p, calidad constante pensada
  para texto. Orden de magnitud: 100–200 MB por hora. Encoder por hardware cuando exista
  (Media Foundation / NVENC / Quick Sync / AMF), si no x265.
- Audio en dos pistas separadas: **sistema** (los demás participantes) y **micrófono** (tú).
  El video lleva la mezcla; la transcripción usa las pistas por separado, así sabe quién habla:
  "Tú" o "Participantes" (sin identificar a cada persona).
- Transcripción **local** con whisper.cpp (lo mismo que ya usan las notas de voz de WhatsApp):
  nada sale del equipo. Con marcas de tiempo cada pocos segundos.
- Resumen con Claude (`claude -p`, el Claude Code del usuario): resumen, decisiones y tareas
  pendientes al inicio del `.md`. Opcional en la página del plugin (el texto va a Anthropic).
- Carpeta por reunión: `Documentos/Fragua/Reuniones/<AAAA-MM-DD HH.MM> <título>/` con
  `reunion.mp4`, `transcripcion.md` y, mientras se procesa, los WAV temporales (se borran al
  terminar).

Excluido (por ahora): identificar a cada participante por nombre, subtítulos dentro del video,
grabar varias pantallas, macOS.

## Arquitectura

```
crates/recorder/            (nuevo, sin UI, con tests)
  audio.rs     WASAPI: loopback del dispositivo de salida + micrófono → dos WAV 16-bit
  screen.rs    proceso ffmpeg (ddagrab / gdigrab del monitor) → video HEVC sin audio
  mux.rs       ffmpeg: video + mezcla de las dos pistas → reunion.mp4
  transcript.rs whisper-cli por pista (JSON con tiempos) → segmentos → Markdown
  tools.rs     dónde están ffmpeg / whisper-cli / el modelo (Windows y macOS)
crates/app/src/plugins/recorder/
  mod.rs       manifest, ABOUT, ajustes (resumen sí/no, carpeta, calidad)
  ui.rs        botón Grabar / Detener, indicador, avisos, progreso del procesado
```

- `whatsapp::transcribe` y `recorder::transcript` comparten la búsqueda de whisper/ffmpeg: se
  mueve a `recorder::tools` y WhatsApp la usa desde ahí (sin duplicar).
- El audio se captura en Rust (WASAPI con `windows-sys`, ya es dependencia): ffmpeg en Windows no
  tiene captura de *loopback* del sistema sin instalar drivers virtuales.
- Sin polling: la captura de audio usa eventos de WASAPI; ffmpeg corre como proceso hijo y se
  detiene enviándole `q` por stdin (cierra el archivo bien).
- Se detiene solo si la app se cierra (los archivos quedan válidos) y si el disco tiene poco
  espacio.

## Dependencias externas (las instala el usuario)

- `ffmpeg` (Windows: `winget install Gyan.FFmpeg`).
- `whisper-cli` de whisper.cpp + un modelo ggml (`ggml-small.bin` va bien en español) en
  `~/.cache/whisper`. La página del plugin dice qué falta y cómo instalarlo.

## Fases

1. `recorder::audio` — capturar sistema + micrófono a WAV (tests con audio real del sistema).
2. `recorder::screen` + `mux` — video del monitor con ffmpeg y unión con el audio.
3. `recorder::transcript` — whisper por pista, fusión por tiempo, Markdown "Tú / Participantes".
4. Resumen con Claude al inicio del `.md`.
5. Plugin: botones, indicador, aviso de consentimiento, integración con la reunión de Google.
6. Documentar en DECISIONS.md (captura, formato, privacidad) y README.
