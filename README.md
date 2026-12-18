# RustyClipper — editor de video simple en Rust (passthrough)

Editor mínimo estilo **Avidemux**: agregás clips, marcás cortes (entrada/salida),
los dividís y los concatenás en una línea de tiempo. La exportación es
**passthrough**: copia los streams con `ffmpeg -c copy`, **sin re-encodear**
(rápido y sin pérdida de calidad, porque no se vuelve a codificar nada).

Ironía honesta: Rust acá no es lo que hace rápida la exportación — eso es
mérito de FFmpeg copiando paquetes. Rust aporta el binario único, la GUI
(`egui`) y toda la lógica de cortes/concatenación/validaciones.

## Requisitos

- **FFmpeg + ffprobe** (imprescindible, hacen todo el trabajo de video).
  En Windows: `winget install Gyan.FFmpeg`. RustyClipper los busca en el PATH, en las
  rutas de WinGet y junto a su propio ejecutable, así que abrir el `.exe` desde
  el Explorador funciona aunque la sesión de Windows tenga un PATH anterior a
  la instalación. Sin instalar nada, también podés copiar `ffmpeg.exe` y
  `ffprobe.exe` junto a `RustyClipper.exe` (o en una subcarpeta `bin\` junto a él)
  y repartir la carpeta como portable. Override manual: variables
  `RUSTYCLIPPER_FFMPEG` / `RUSTYCLIPPER_FFPROBE` con la ruta completa.
- **Rust** para compilar: `winget install Rustlang.Rustup`.
  En esta máquina sin Visual Studio, se usó el toolchain GNU + MinGW-w64
  (`winget install BrechtSanders.WinLibs.POSIX.UCRT`), que trae su propio linker.

## Cómo ejecutar

```powershell
cargo run            # abre la interfaz gráfica
cargo run --release  # versión optimizada
```

O el CLI sin GUI (útil para scripts y para probar el passthrough):

```powershell
# Cortar un archivo: del segundo 5 al 12 (también acepta cortes 00:00:05.500)
cargo run -- cut -i video.mp4 -o corte.mp4 -s 00:00:05 -e 12

# Diagnóstico: dónde busca RustyClipper a ffmpeg/ffprobe y qué encuentra
cargo run -- doctor

# Ver info de un archivo (codec, duración, resolución, fps, audio)
cargo run -- probe video.mp4

# Exportar un proyecto guardado desde la GUI
cargo run -- export -p proyecto.rustyclipper.json -o resultado.mp4
```

## Uso en la GUI

1. **Agregar clips**: botón «Agregar clips…» o arrastrar archivos a la ventana.
2. **Cortar**: click en la línea de tiempo para ubicar el corte, y en la lista
   de clips usar **Dividir acá** (parte ese clip en el punto del click) y
   **Quitar** para descartar los tramos que no van. El click derecho en la
   línea de tiempo mueve el playhead y abre el mismo menú (Dividir acá /
   Quitar) en ese punto, y también funciona sobre las filas de la lista; si
   el clip clickeado no estaba seleccionado y ya hay una selección, el menú
   suma **Añadir selección** (equivale al Ctrl+click).
   Con **Ctrl+click** (en la línea de tiempo o en la lista) se suman varios
   clips a la selección y **Quitar**/**Supr** borra todos a la vez. Los atajos
   de teclado **I**/**O** (marcar entrada/salida del clip) siguen activos
   aunque no tengan botón visible. **Ctrl+Z** deshace la última acción
   (agregar, quitar, dividir, marcar entrada/salida) y
   **Ctrl+Y / Ctrl+Shift+Z** la rehace; hay hasta 50 pasos de historial.
3. **Exportar**: la salida se sugiere sola según el primer clip
   (`<nombre>_edit` en la misma carpeta y con su misma extensión: un `.mkv`
   sugiere `.mkv`, un `.mp4` sugiere `.mp4`); escribila a mano o usá
   «Examinar…» —el diálogo abre con ese formato preseleccionado— para otra
   ruta. Después, «Exportar (passthrough, sin re-encodear)». Corre en segundo
   plano con barra de progreso; la ventana no se congela.

La vista previa muestra **frames extraídos** al mover el playhead con click
en la línea de tiempo. No reproduce el audio en la previsualización: para
eso está el archivo exportado.

La extracción corre en un hilo separado (la ventana nunca se congela) y pide
solo el frame exacto (960 px) en el instante clickeado, que además queda en
caché — volver a una posición ya vista es instantáneo. Mientras llega el
frame nuevo se sigue mostrando el anterior, sin avisos en pantalla.

## Limitación clave del passthrough (leela)

Al copiar streams sin decodificar, `ffmpeg` solo puede empezar el corte en un
**keyframe** (frame completo). Por eso el inicio real puede adelantarse hasta
el keyframe anterior al tiempo pedido (en videos típicos, hasta ~2–5 s) y la
duración final puede diferir un poco de la pedida. Es el mismo comportamiento
que Avidemux en modo *copy*. Si necesitás corte exacto al frame, hace falta
re-encodear (no implementado; ver «Roadmap»).

Además, la concatenación passthrough exige que **todos los clips tengan los
mismos codecs y la misma resolución**; el programa lo valida antes de exportar
y avisa si no se cumple (alternativa: re-exportar las fuentes con los mismos
parámetros, y recién ahí unir).

Los **subtítulos** solo se copian si la salida es `.mkv` (el MP4 no admite ASS
en modo copy y antes hacía fallar la exportación); al exportar a MP4 se omiten
con un aviso, no con un error. En `.mkv` las fuentes adjuntas (ttf) también
se copian tal cual: sin ellas el reproductor sustituye la tipografía y el
subtítulo se ve distinto (más fino) al original.

## Estructura

```
src/
  main.rs      entrada: CLI (cut/export/probe) o GUI si no hay subcomando
  app.rs       interfaz egui: ventana, timeline, preview, exportación en hilo
  project.rs   modelo: clips, rangos in/out, dividir, guardar/cargar JSON
  probe.rs     lectura de metadatos con ffprobe
  export.rs    corte y concatenación passthrough con ffmpeg -c copy
  thumb.rs     extracción de frames para la vista previa
  timefmt.rs   formato/parseo de tiempos (HH:MM:SS.mmm, segundos, M:SS)
tests/
  export_passthrough.rs   integración con ffmpeg real (se salta si no está)
```

## Tests

```powershell
cargo test
```

Incluye tests unitarios (tiempos, dividir clips, validación de compatibilidad)
y de integración que generan videos de prueba con `lavfi`, cortan dos rangos y
verifican por `ffprobe` la duración/codec del resultado concatenado.

## Roadmap posible

- Corte exacto al frame con re-encode opcional (calidad/bitrate elegibles).
- Vista previa con reproducción real (p. ej. `mpv`/backend de video) y audio.
- Formas de onda de audio en la timeline y thumbnails por clip.
- Empaquetado: publicar el `.exe` de release + FFmpeg junto al programa.
