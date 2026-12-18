use std::path::Path;

/// Idioma de la interfaz. Liviano a propósito: solo una tabla de textos
/// estáticos y helpers para los mensajes dinámicos, sin crates de i18n.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Es,
    En,
}

/// Todos los textos fijos de la GUI en un idioma.
#[derive(Debug, Clone, Copy)]
pub struct Texts {
    pub add_clips: &'static str,
    pub remove_clip: &'static str,
    pub output: &'static str,
    pub output_hint: &'static str,
    pub browse: &'static str,
    pub export: &'static str,
    pub status_prefix: &'static str,
    pub total_time_prefix: &'static str,
    pub est_size_prefix: &'static str,
    pub clips_header: &'static str,
    pub split_here: &'static str,
    pub remove: &'static str,
    pub add_selection: &'static str,
    pub no_clips_msg: &'static str,
    pub no_frame_msg: &'static str,
    pub empty_timeline: &'static str,
    pub missing_ffmpeg: &'static str,
    pub initial_ready: &'static str,
    pub extra_codex: &'static str,
    pub codecs_confirm_msg: &'static str,
    pub accept: &'static str,
    pub cancel: &'static str,
    pub extracting_ffmpeg: &'static str,
    pub nothing_undo: &'static str,
    pub nothing_redo: &'static str,
    pub undone: &'static str,
    pub redone: &'static str,
}

impl Language {
    pub fn texts(self) -> Texts {
        match self {
            Language::Es => Texts {
                add_clips: "Agregar clips...",
                remove_clip: "Quitar clip",
                output: "Salida:",
                output_hint: "ej: C:\\Videos\\resultado.mp4",
                browse: "Examinar...",
                export: "Exportar",
                status_prefix: "Estado:",
                total_time_prefix: "Tiempo total del proyecto:",
                est_size_prefix: "Tamaño de archivo estimado:",
                clips_header: "Clips de la linea de tiempo:",
                split_here: "Dividir aca",
                remove: "Quitar",
                add_selection: "Añadir selección",
                no_clips_msg: "Agrega videos o arrastra",
                no_frame_msg: "Sin frame para mostrar aca.",
                empty_timeline: "Linea de tiempo vacia",
                missing_ffmpeg: "FFmpeg no encontrado. Instálalo con: winget install Gyan.FFmpeg (luego cerrá y abrí una terminal nueva), o copiá ffmpeg.exe y ffprobe.exe junto a RustyClipper.exe (o en una subcarpeta bin\\ junto a él). Diagnóstico: `RustyClipper doctor`.",
                initial_ready: "Listo. Agrega clips con el boton superior o arrastrando archivos a la ventana.",
                extra_codex: "Códecs Extra",
                codecs_confirm_msg: "Se va a descargar e instalar el paquete completo de códecs de FFmpeg (72 MB) para trabajar con más formatos de video. ¿Quiere hacerlo?",
                accept: "Aceptar",
                cancel: "Cancelar",
                extracting_ffmpeg: "Extrayendo FFmpeg completo...",
                nothing_undo: "Nada que deshacer.",
                nothing_redo: "Nada que rehacer.",
                undone: "Accion deshecha.",
                redone: "Accion rehecha.",
            },
            Language::En => Texts {
                add_clips: "Add clips...",
                remove_clip: "Remove clip",
                output: "Output:",
                output_hint: "e.g.: C:\\Videos\\result.mp4",
                browse: "Browse...",
                export: "Export",
                status_prefix: "Status:",
                total_time_prefix: "Total project time:",
                est_size_prefix: "Estimated file size:",
                clips_header: "Timeline clips:",
                split_here: "Split here",
                remove: "Remove",
                add_selection: "Add to selection",
                no_clips_msg: "Add videos or drag",
                no_frame_msg: "No frame to show here.",
                empty_timeline: "Empty timeline",
                missing_ffmpeg: "FFmpeg not found. Install it with: winget install Gyan.FFmpeg (then close and open a new terminal), or copy ffmpeg.exe and ffprobe.exe next to RustyClipper.exe (or in a bin\\ subfolder next to it). Diagnostics: `RustyClipper doctor`.",
                initial_ready: "Ready. Add clips with the top button or by dragging files onto the window.",
                extra_codex: "Extra Codecs",
                codecs_confirm_msg: "The full FFmpeg codec pack (72 MB) will be downloaded and installed so you can work with more video formats. Do you want to continue?",
                accept: "Accept",
                cancel: "Cancel",
                extracting_ffmpeg: "Extracting full FFmpeg...",
                nothing_undo: "Nothing to undo.",
                nothing_redo: "Nothing to redo.",
                undone: "Action undone.",
                redone: "Action redone.",
            },
        }
    }

    /// Elige el string según idioma (para textos sueltos fuera de `Texts`).
    pub fn tr(self, es: &'static str, en: &'static str) -> &'static str {
        match self {
            Language::Es => es,
            Language::En => en,
        }
    }
}

pub fn added(lang: Language, path: &Path) -> String {
    match lang {
        Language::Es => format!("Agregado '{}'.", path.display()),
        Language::En => format!("Added '{}'.", path.display()),
    }
}

pub fn could_not_add(lang: Language, path: &Path, error: &str) -> String {
    match lang {
        Language::Es => format!("No se pudo agregar '{}': {error}.", path.display()),
        Language::En => format!("Could not add '{}': {error}.", path.display()),
    }
}

pub fn entry_marked(lang: Language, time: &str) -> String {
    match lang {
        Language::Es => format!("Entrada marcada en {time}."),
        Language::En => format!("Entry point marked at {time}."),
    }
}

pub fn exit_marked(lang: Language, time: &str) -> String {
    match lang {
        Language::Es => format!("Salida marcada en {time}."),
        Language::En => format!("Exit point marked at {time}."),
    }
}

pub fn split_done(lang: Language) -> String {
    lang.tr("Clip dividido.", "Clip split.").to_string()
}

pub fn split_edge(lang: Language) -> String {
    lang.tr(
        "El playhead esta en un borde del clip: nada que dividir.",
        "The playhead is at a clip edge: nothing to split.",
    )
    .to_string()
}

pub fn split_half(lang: Language) -> String {
    lang.tr("Clip dividido por la mitad.", "Clip split in half.").to_string()
}

pub fn removed(lang: Language, count: usize) -> String {
    match (lang, count) {
        (Language::Es, 1) => "Clip quitado.".to_string(),
        (Language::Es, n) => format!("{n} clips quitados."),
        (Language::En, 1) => "Clip removed.".to_string(),
        (Language::En, n) => format!("{n} clips removed."),
    }
}

pub fn choose_output(lang: Language) -> String {
    lang.tr(
        "Elegi un archivo de salida antes de exportar.",
        "Choose an output file before exporting.",
    )
    .to_string()
}

pub fn invalid_project(lang: Language, error: &str) -> String {
    match lang {
        Language::Es => format!("Proyecto invalido: {error}."),
        Language::En => format!("Invalid project: {error}."),
    }
}

pub fn exporting_background(lang: Language) -> String {
    lang.tr("Exportando en segundo plano...", "Exporting in the background...").to_string()
}

pub fn export_failed(lang: Language, error: &str) -> String {
    match lang {
        Language::Es => format!("La exportacion fallo: {error}."),
        Language::En => format!("Export failed: {error}."),
    }
}

pub fn exported_done(
    lang: Language,
    output: &Path,
    segments: usize,
    warning: Option<&str>,
) -> String {
    let mut msg = match lang {
        Language::Es => format!(
            "Exportado a '{}' ({segments} segmento(s), passthrough sin re-encodear).",
            output.display()
        ),
        Language::En => format!(
            "Exported to '{}' ({segments} segment(s), passthrough without re-encoding).",
            output.display()
        ),
    };
    if let Some(warning) = warning {
        msg.push(' ');
        msg.push_str(warning);
    }
    msg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn textos_en_ambos_idiomas() {
        assert_eq!(Language::Es.texts().add_clips, "Agregar clips...");
        assert_eq!(Language::En.texts().add_clips, "Add clips...");
        assert_eq!(Language::Es.tr("hola", "hello"), "hola");
        assert_eq!(Language::En.tr("hola", "hello"), "hello");
    }

    #[test]
    fn mensajes_dinamicos() {
        assert_eq!(removed(Language::Es, 1), "Clip quitado.");
        assert_eq!(removed(Language::Es, 3), "3 clips quitados.");
        assert_eq!(removed(Language::En, 2), "2 clips removed.");
        assert_eq!(split_done(Language::En), "Clip split.");
        assert!(entry_marked(Language::En, "00:01:00.000").starts_with("Entry point marked at "));
    }
}

pub fn downloading_ffmpeg(lang: Language, downloaded_mb: f64, total_mb: Option<f64>) -> String {
    match (lang, total_mb) {
        (Language::Es, Some(total)) => {
            format!("Descargando FFmpeg completo... {downloaded_mb:.1} / {total:.0} MB")
        }
        (Language::Es, None) => format!("Descargando FFmpeg completo... {downloaded_mb:.1} MB"),
        (Language::En, Some(total)) => {
            format!("Downloading full FFmpeg... {downloaded_mb:.1} / {total:.0} MB")
        }
        (Language::En, None) => format!("Downloading full FFmpeg... {downloaded_mb:.1} MB"),
    }
}

pub fn ffmpeg_downloaded(lang: Language, dir: &Path) -> String {
    match lang {
        Language::Es => format!("FFmpeg completo descargado en '{}'.", dir.display()),
        Language::En => format!("Full FFmpeg downloaded to '{}'.", dir.display()),
    }
}

pub fn ffmpeg_download_failed(lang: Language, error: &str) -> String {
    match lang {
        Language::Es => format!("No se pudo descargar FFmpeg completo: {error}."),
        Language::En => format!("Could not download full FFmpeg: {error}."),
    }
}

pub fn language_changed(lang: Language) -> String {
    match lang {
        Language::Es => "Idioma cambiado a español.".to_string(),
        Language::En => "Language changed to English.".to_string(),
    }
}
