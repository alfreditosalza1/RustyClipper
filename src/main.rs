// Subsistema GUI de Windows: sin esta línea el .exe nace como aplicación de
// consola y al abrirlo desde el Explorador se ve una ventana negra fugaz.
// Con esto no hay consola nunca en modo GUI; para el modo CLI nos adjuntamos
// a la consola del padre (ver adjuntar_consola_padre en main).
#![windows_subsystem = "windows"]

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use rustyclipper::app::{ensure_embedded_ffmpeg, EditorApp};
use rustyclipper::export::{check_output_writable, cut_single, ensure_not_same_input, export_passthrough};
use rustyclipper::probe::{doctor_report, probe};
use rustyclipper::project::Project;
use rustyclipper::timefmt::{format_hms, parse_hms};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "RustyClipper",
    version,
    about = "RustyClipper: editor simple tipo Avidemux. Corta y concatena clips exportando en passthrough (sin re-encodear, ffmpeg -c copy). Sin subcomandos abre la interfaz grafica."
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Cortar un solo archivo en passthrough: RustyClipper cut -i in.mp4 -o out.mp4 -s 00:00:05 -e 00:00:12
    Cut {
        #[arg(short, long, value_name = "INPUT")]
        input: PathBuf,
        #[arg(short, long, value_name = "OUTPUT")]
        output: PathBuf,
        /// Inicio del corte: segundos o HH:MM:SS.mmm
        #[arg(short, long, value_name = "START")]
        start: String,
        /// Fin del corte (exclusivo): segundos o HH:MM:SS.mmm
        #[arg(short, long, value_name = "END")]
        end: String,
    },
    /// Exportar un proyecto (.rustyclipper.json guardado desde la GUI) en passthrough.
    Export {
        #[arg(short, long, value_name = "PROJECT")]
        project: PathBuf,
        #[arg(short, long, value_name = "OUTPUT")]
        output: PathBuf,
    },
    /// Diagnostico: donde busca RustyClipper a ffmpeg/ffprobe y que encuentra.
    Doctor,
    /// Mostrar codec/duracion/resolucion de un archivo (salida de ffprobe).
    Probe {
        #[arg(value_name = "FILE")]
        path: PathBuf,
    },
}

fn run_gui() -> Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            // Sin with_inner_size: fijar un tamaño inicial hace que winit
            // lo aplique por encima del maximizado y la ventana no cubra
            // la pantalla. Solo mínimo + maximizado.
            .with_min_inner_size([760.0, 520.0])
            .with_maximized(true)
            // Arranca oculta y se muestra en el primer frame (ver update en
            // app.rs): así no se ven flashes de ventana chica/negra al abrir.
            .with_visible(false)
            .with_title("RustyClipper - editor passthrough"),
        ..Default::default()
    };
    eframe::run_native(
        "RustyClipper",
        options,
        Box::new(|cc| Ok(Box::new(EditorApp::new(cc)))),
    )
    .map_err(|e| anyhow::anyhow!("error en la interfaz grafica: {e}"))
}

/// El binario es subsistema GUI (sin consola propia). Cuando se lo lanza
/// desde una terminal CON argumentos (CLI), nos adjuntamos a la consola del
/// proceso padre para que println!/clap puedan escribir ahí. Debe llamarse
/// ANTES de Cli::parse(), porque el parseo mismo puede imprimir ayuda o
/// errores. Sin argumentos (doble click) no se adjunta nada: no hay consola.
#[cfg(windows)]
fn adjuntar_consola_padre() {
    unsafe {
        windows_sys::Win32::System::Console::AttachConsole(
            windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS,
        );
    }
}

#[cfg(not(windows))]
fn adjuntar_consola_padre() {}

/// Declara el proceso como Per-Monitor DPI Aware V2 ANTES de crear ventana
/// alguna. Sin esto, en pantallas 1600p/4K con escala >100% Windows
/// virtualiza el tamaño (la app cree que la pantalla es más chica) y ni el
/// maximizado cubre el monitor real: queda una franja de escritorio visible.
/// Debe llamarse antes de que winit/egui cree la ventana.
#[cfg(windows)]
fn activar_dpi_por_monitor() {
    unsafe {
        windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
    }
}

#[cfg(not(windows))]
fn activar_dpi_por_monitor() {}

fn main() -> Result<()> {
    // Cualquier argumento implica modo CLI: adjuntar la consola del padre
    // antes de parsear para que ayuda/errores/salida se vean en la terminal.
    if std::env::args_os().len() > 1 {
        adjuntar_consola_padre();
    }
    let cli = Cli::parse();
    // Sin FFmpeg del sistema, usar la build reducida embebida en el .exe.
    ensure_embedded_ffmpeg();
    match cli.command {
        None => {
            activar_dpi_por_monitor();
            run_gui()
        }
        Some(Command::Cut {
            input,
            output,
            start,
            end,
        }) => {
            let start_s = parse_hms(&start).with_context(|| format!("inicio invalido: '{start}'"))?;
            let end_s = parse_hms(&end).with_context(|| format!("fin invalido: '{end}'"))?;
            check_output_writable(&output)?;
            if input.canonicalize().ok().as_ref() == output.canonicalize().ok().as_ref() {
                anyhow::bail!("la salida no puede ser el mismo archivo que la entrada");
            }
            println!(
                "Cortando {} -> {} ({} a {}, passthrough)...",
                input.display(),
                output.display(),
                format_hms(start_s),
                format_hms(end_s)
            );
            cut_single(&input, start_s, end_s, &output)?;
            println!("Listo: {}", output.display());
            Ok(())
        }
        Some(Command::Export { project, output }) => {
            let project = Project::load(&project)?;
            project.validate()?;
            ensure_not_same_input(&project, &output)?;
            check_output_writable(&output)?;
            let report = export_passthrough(&project, &output, |frac, msg| {
                println!("[{:>3.0}%] {msg}", frac * 100.0);
            })?;
            println!(
                "Exportado a {} ({} segmento(s), passthrough sin re-encodear).",
                report.output.display(),
                report.segments
            );
            if let Some(warning) = &report.warning {
                println!("{warning}");
            }
            Ok(())
        }
        Some(Command::Doctor) => {
            print!("{}", doctor_report());
            Ok(())
        }
        Some(Command::Probe { path }) => {
            let info = probe(&path)?;
            println!("archivo:     {}", path.display());
            println!("duracion:    {:.3}s ({})", info.duration, format_hms(info.duration));
            println!("video:       {} {}x{}", info.video_codec, info.width, info.height);
            if let Some(fps) = info.fps {
                println!("fps:         {fps:.3}");
            }
            match &info.audio_codec {
                Some(a) => println!("audio:       {a}"),
                None => println!("audio:       (sin audio)"),
            }
            Ok(())
        }
    }
}
