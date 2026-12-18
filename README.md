# RustyClipper — editor de video simple en Rust (passthrough)

Editor mínimo con línea de tiempo y exportación passthrough.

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

## Uso en la GUI

1. **Agregar clips**: botón «Agregar clips…» o arrastrar archivos a la ventana.
2. **Cortar**: click en la línea de tiempo para ubicar el corte, y en la lista
   de clips usar **Dividir acá** (parte ese clip en el punto del click) y
   **Quitar** para descartar los tramos que no van.
3. **Exportar**: usar botón «Exportar». El resultado es solo usando passthrough, sin re-encodear. Corre en segundo
   plano con barra de progreso.
4. Incluye opción de idioma entre inglés y español, además de opción de modo oscuro o modo claro.   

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
