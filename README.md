# RustyClipper — editor de video simple en Rust (passthrough)

Editor mínimo con línea de tiempo y exportación passthrough.

## Uso en la GUI

1. **Agregar clips**: botón «Agregar clips…» o arrastrar archivos a la ventana.
2. **Cortar**: click en la línea de tiempo para ubicar el corte, y en la lista
   de clips usar **Dividir acá** (parte ese clip en el punto del click) y
   **Quitar** para descartar los tramos que no van.
3. **Exportar**: usar botón «Exportar». El resultado es solo usando passthrough, sin re-encodear. Corre en segundo
   plano con barra de progreso.
4. Incluye opción de idioma entre inglés y español, además de opción de modo oscuro o modo claro.
5. Disponible botón para agregar códecs extra de FFmpeg si se requiere.   

## Advertencia Windows Defender

Es posible que Windows Defender muestre una advertencia al abrir el .exe y se debe usar el botón "Ejecutar de todas formas" para usar el programa.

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
