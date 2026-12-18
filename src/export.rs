use crate::i18n::Language;
use crate::probe::{ffmpeg_path, missing_ffmpeg_help, probe, sin_ventana};
use crate::project::Project;
use anyhow::{anyhow, bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone)]
pub struct ExportReport {
    pub output: PathBuf,
    pub segments: usize,
    /// Aviso para mostrar al usuario tras exportar (ej. subtítulos omitidos).
    pub warning: Option<String>,
}

/// Nota si hay subtítulos que el contenedor destino no admite en modo copy
/// y por lo tanto se van a omitir (en vez de hacer fallar la exportación).
fn dropped_subtitles_note(project: &Project, ext: &str, include_subtitles: bool, lang: Language) -> Option<String> {
    if include_subtitles {
        return None;
    }
    let mut dropped: Vec<String> = Vec::new();
    for clip in &project.clips {
        for codec in &clip.subtitle_codecs {
            if !dropped.contains(codec) {
                dropped.push(codec.clone());
            }
        }
    }
    if dropped.is_empty() {
        None
    } else {
        Some(match lang {
            Language::Es => format!(
                "Nota: se omitieron los subtitulos ({}) porque .{} no los admite en modo copy; exporta a .mkv para conservarlos.",
                dropped.join(", "),
                ext
            ),
            Language::En => format!(
                "Note: subtitles ({}) were omitted because .{} does not support them in copy mode; export to .mkv to keep them.",
                dropped.join(", "),
                ext
            ),
        })
    }
}

/// Convierte a ruta absoluta (necesario porque el concat corre con cwd=carpeta temporal).
fn absolutize(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    }
}

fn run_ffmpeg(args: &[String], cwd: Option<&Path>, what: &str) -> Result<()> {
    let ffmpeg = ffmpeg_path().ok_or_else(|| anyhow!("{}", missing_ffmpeg_help()))?;
    let mut cmd = Command::new(&ffmpeg);
    sin_ventana(&mut cmd);
    cmd.args(["-hide_banner", "-loglevel", "error", "-y"]);
    cmd.args(args);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let output = cmd
        .output()
        .with_context(|| format!("no se pudo ejecutar ffmpeg ('{}')", ffmpeg.display()))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let mut tail: Vec<&str> = stderr.lines().rev().take(8).collect();
        tail.reverse();
        bail!("ffmpeg fallo al {what}:\n{}", tail.join("\n"));
    }
    Ok(())
}

/// Contenedores cuyo subtítulo puede copiarse tal cual (ASS/SRT/etc.).
/// MP4/MOV solo admiten mov_text: un ASS con `-c copy` hace fallar la
/// exportación ("Could not find tag for codec ass ... in container"), así
/// que en esos formatos los subtítulos se omiten en vez de romper todo.
fn container_supports_subtitles(ext: &str) -> bool {
    matches!(ext, "mkv")
}

fn extension_of(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .filter(|e| !e.is_empty())
        .unwrap_or("mp4")
        .to_ascii_lowercase()
}

/// Argumentos para cortar un rango con stream-copy (passthrough, sin re-encodear).
///
/// `-ss` va ANTES de `-i` (seek rapido al keyframe anterior) porque es el modo
/// passthrough real: no decodifica nada. La contrapartida es que el inicio del
/// corte se ajusta al keyframe previo al tiempo pedido, igual que en Avidemux.
///
/// Se mapean SOLO video (+ audio si hay) (+ subtítulos si el contenedor los
/// admite) (+ adjuntos/fuentes si van con los subtítulos en MKV): nunca
/// `-map 0`, porque arrastraría subtítulos ASS a un MP4 (falla) y streams
/// de datos que el contenedor destino no acepta. Las fuentes adjuntas son
/// justamente lo que hace que el ASS se vea igual que en el original: sin
/// ellas el reproductor sustituye la tipografía por otra del sistema.
fn cut_args(
    input: &Path,
    in_point: f64,
    duration: f64,
    output: &Path,
    audio_streams: usize,
    include_subtitles: bool,
    include_attachments: bool,
) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-ss".into(),
        format!("{in_point:.3}"),
        "-i".into(),
        input.display().to_string(),
        "-t".into(),
        format!("{duration:.3}"),
        "-map".into(),
        "0:v:0".into(),
    ];
    if audio_streams > 0 {
        args.push("-map".into());
        args.push("0:a".into());
    }
    if include_subtitles {
        args.push("-map".into());
        args.push("0:s".into());
    }
    if include_attachments {
        args.push("-map".into());
        args.push("0:t".into());
    }
    args.extend([
        "-c".into(),
        "copy".into(),
        // Evita timestamps negativos/desfasados al concatenar segmentos:
        // cada segmento arranca cerca de cero.
        "-avoid_negative_ts".into(),
        "make_zero".into(),
        output.display().to_string(),
    ]);
    args
}

fn check_compatible(
    project: &Project,
    include_subtitles: bool,
    include_attachments: bool,
) -> Result<()> {
    if project.clips.is_empty() {
        return Ok(());
    }
    let first = &project.clips[0];
    for clip in &project.clips[1..] {
        if clip.video_codec != first.video_codec || clip.width != first.width || clip.height != first.height {
            bail!(
                "los clips tienen parametros de video distintos ('{}' es {} {}x{}, '{}' es {} {}x{}): \
                 el passthrough con concat exige los mismos codecs y tamaño; \
                 re-exporta las fuentes con los mismos parametros o separa la exportacion",
                first.file_name(), first.video_codec, first.width, first.height,
                clip.file_name(), clip.video_codec, clip.width, clip.height,
            );
        }
        if clip.audio_codec != first.audio_codec || clip.audio_streams != first.audio_streams {
            bail!(
                "audio incompatible entre '{}' ({:?}, {} stream(s)) y '{}' ({:?}, {} stream(s)): \
                 el passthrough exige los mismos codecs de audio en todos los clips",
                first.file_name(), first.audio_codec, first.audio_streams,
                clip.file_name(), clip.audio_codec, clip.audio_streams,
            );
        }
        if include_subtitles && clip.subtitle_codecs != first.subtitle_codecs {
            bail!(
                "subtitulos incompatibles entre '{}' ({:?}) y '{}' ({:?}): \
                 el passthrough exige las mismas pistas de subtitulos en todos los clips",
                first.file_name(), first.subtitle_codecs, clip.file_name(), clip.subtitle_codecs,
            );
        }
        if include_attachments && clip.attachment_names != first.attachment_names {
            bail!(
                "adjuntos incompatibles entre '{}' ({:?}) y '{}' ({:?}): \
                 el passthrough exige los mismos adjuntos (fuentes) en todos los clips",
                first.file_name(), first.attachment_names, clip.file_name(), clip.attachment_names,
            );
        }
    }
    Ok(())
}

/// Relee los streams de cada clip (codecs, audio, subtítulos, adjuntos) para
/// no depender de metadatos guardados viejos en el JSON (ej. proyectos
/// guardados antes de registrar adjuntos perderían la fuente de los subs).
fn refresh_stream_info(project: &mut Project) {
    for clip in &mut project.clips {
        if let Ok(info) = probe(&clip.path) {
            clip.video_codec = info.video_codec;
            clip.width = info.width;
            clip.height = info.height;
            clip.audio_codec = info.audio_codec;
            clip.audio_streams = info.audio_streams;
            clip.subtitle_codecs = info.subtitle_codecs;
            clip.attachment_names = info.attachment_names;
            clip.video_bitrate = info.video_bitrate;
            clip.audio_bitrate = info.audio_bitrate;
            clip.subtitle_bitrate = info.subtitle_bitrate;
            clip.format_bitrate = info.format_bitrate;
        }
    }
}

/// Exporta el proyecto a `output` copiando los streams (`-c copy`), sin re-encodear.
/// Atajo en español (lo usan el CLI y los tests).
///
/// `progress` recibe (fraccion 0..1, mensaje) para barras de progreso / logs.
pub fn export_passthrough(
    project: &Project,
    output: &Path,
    progress: impl FnMut(f32, String),
) -> Result<ExportReport> {
    export_passthrough_lang(project, output, Language::Es, progress)
}

/// Como `export_passthrough`, pero con los mensajes de progreso/aviso en `lang`.
pub fn export_passthrough_lang(
    project: &Project,
    output: &Path,
    lang: Language,
    mut progress: impl FnMut(f32, String),
) -> Result<ExportReport> {
    project.validate()?;
    // Trabajar sobre una copia con la info de streams recién leída.
    let mut owned = project.clone();
    refresh_stream_info(&mut owned);
    let project = &owned;
    let output_abs = absolutize(output);
    let ext = extension_of(output);
    let include_subtitles = container_supports_subtitles(&ext)
        && project
            .clips
            .first()
            .map(|c| !c.subtitle_codecs.is_empty())
            .unwrap_or(false);
    // Las fuentes adjuntas viajan con los subtítulos en MKV: sin ellas el
    // ASS se renderiza con otra tipografía (más fina/distinta).
    let include_attachments = include_subtitles
        && project
            .clips
            .first()
            .map(|c| !c.attachment_names.is_empty())
            .unwrap_or(false);
    check_compatible(project, include_subtitles, include_attachments)?;

    // Aviso (no error) si hay subtítulos que el contenedor destino no admite:
    // se omiten en vez de hacer fallar toda la exportación.
    let warning = dropped_subtitles_note(project, &ext, include_subtitles, lang);
    if let Some(note) = &warning {
        progress(0.02, note.clone());
    }

    let total = project.clips.len() as f32;

    // Un solo clip: cortar directo al destino, sin pasos intermedios.
    if project.clips.len() == 1 {
        let clip = &project.clips[0];
        progress(0.1, match lang {
            Language::Es => format!("Cortando {} (passthrough)...", clip.file_name()),
            Language::En => format!("Cutting {} (passthrough)...", clip.file_name()),
        });
        run_ffmpeg(
            &cut_args(
                &clip.path,
                clip.in_point,
                clip.visible_duration(),
                &output_abs,
                clip.audio_streams,
                include_subtitles,
                include_attachments,
            ),
            None,
            "cortar el clip",
        )?;
        progress(1.0, lang.tr("Listo.", "Done.").to_string());
        return Ok(ExportReport {
            output: output.to_path_buf(),
            segments: 1,
            warning,
        });
    }

    // Varios clips: cortar cada rango a un segmento temporal y concatenar
    // los segmentos con el demuxer `concat` + `-c copy`.
    let tmp = std::env::temp_dir().join(format!(
        "rustyclipper-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&tmp)
        .with_context(|| format!("no se pudo crear la carpeta temporal '{}'", tmp.display()))?;

    let result = (|| -> Result<()> {
        let mut names: Vec<String> = Vec::new();
        for (i, clip) in project.clips.iter().enumerate() {
            let name = format!("seg_{i:03}.{ext}");
            progress(
                (i as f32) / total * 0.8,
                match lang {
                    Language::Es => format!("Cortando {} ({}/{})...", clip.file_name(), i + 1, project.clips.len()),
                    Language::En => format!("Cutting {} ({}/{})...", clip.file_name(), i + 1, project.clips.len()),
                },
            );
            let seg_path = tmp.join(&name);
            run_ffmpeg(
                &cut_args(
                    &clip.path,
                    clip.in_point,
                    clip.visible_duration(),
                    &seg_path,
                    clip.audio_streams,
                    include_subtitles,
                    include_attachments,
                ),
                None,
                &format!("cortar '{}'", clip.file_name()),
            )?;
            names.push(name);
        }

        progress(0.85, lang.tr("Concatenando segmentos (passthrough)...", "Concatenating segments (passthrough)...").to_string());
        // Lista del demuxer concat. Los nombres son simples (sin espacios ni
        // comillas) y el comando corre con cwd = carpeta temporal.
        let list_contents: String = names
            .iter()
            .map(|n| format!("file '{n}'\n"))
            .collect();
        let list_path = tmp.join("concat.txt");
        std::fs::write(&list_path, list_contents)
            .with_context(|| "no se pudo escribir la lista de concatenacion")?;

        // Mismo mapeo explícito que en el corte de segmentos (el demuxer
        // concat presenta una sola copia de los adjuntos repetidos).
        let first = &project.clips[0];
        let mut args: Vec<String> = vec![
            "-f".into(),
            "concat".into(),
            "-safe".into(),
            "0".into(),
            "-i".into(),
            "concat.txt".into(),
            "-map".into(),
            "0:v:0".into(),
        ];
        if first.audio_streams > 0 {
            args.push("-map".into());
            args.push("0:a".into());
        }
        if include_subtitles {
            args.push("-map".into());
            args.push("0:s".into());
        }
        if include_attachments {
            args.push("-map".into());
            args.push("0:t".into());
        }
        args.extend([
            "-c".into(),
            "copy".into(),
            "-avoid_negative_ts".into(),
            "make_zero".into(),
            output_abs.display().to_string(),
        ]);
        run_ffmpeg(&args, Some(&tmp), "concatenar los segmentos")?;
        Ok(())
    })();

    let _ = std::fs::remove_dir_all(&tmp);
    result?;

    progress(1.0, "Listo.".to_string());
    Ok(ExportReport {
        output: output.to_path_buf(),
        segments: project.clips.len(),
        warning,
    })
}

/// Atajo para cortar un solo archivo (lo usa el modo CLI `cut`).
pub fn cut_single(input: &Path, start: f64, end: f64, output: &Path) -> Result<()> {
    if end <= start {
        bail!("el fin ({end:.3}) debe ser mayor que el inicio ({start:.3})");
    }
    if !input.exists() {
        bail!("no se encuentra '{}'", input.display());
    }
    let info = probe(input)?;
    let include_subtitles = container_supports_subtitles(&extension_of(output))
        && !info.subtitle_codecs.is_empty();
    if !include_subtitles && !info.subtitle_codecs.is_empty() {
        eprintln!(
            "Nota: se omiten los subtitulos ({}) porque el contenedor destino no los admite en modo copy; usa salida .mkv para conservarlos.",
            info.subtitle_codecs.join(", ")
        );
    }
    let include_attachments = include_subtitles && !info.attachment_names.is_empty();
    run_ffmpeg(
        &cut_args(
            input,
            start,
            end - start,
            output,
            info.audio_streams,
            include_subtitles,
            include_attachments,
        ),
        None,
        "cortar el archivo",
    )
}

/// Verifica que `output` sea escribible creando un archivo vacio temporal a su lado
/// (evita descubrir al final de una exportacion larga que el destino es invalido).
pub fn check_output_writable(output: &Path) -> Result<()> {
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    if !parent.exists() {
        bail!("la carpeta de destino '{}' no existe", parent.display());
    }
    let probe_file = parent.join(format!(".rustyclipper-write-test-{}", std::process::id()));
    std::fs::write(&probe_file, b"")
        .with_context(|| format!("no se puede escribir en '{}'", parent.display()))?;
    let _ = std::fs::remove_file(&probe_file);
    // Comprobar que el destino no sea el mismo archivo que la fuente: ffmpeg
    // sobrescribe y perderiamos el original. Comparamos rutas absolutas crudas.
    Ok(())
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    canon(a) == canon(b)
}

pub fn ensure_not_same_input(project: &Project, output: &Path) -> Result<()> {
    for clip in &project.clips {
        if same_path(&clip.path, output) {
            return Err(anyhow!(
                "el destino '{}' es el mismo archivo que una fuente ('{}'); elegi otro nombre",
                output.display(),
                clip.path.display()
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::Clip;

    fn clip(path: &str, codec: &str, w: u32, h: u32) -> Clip {
        Clip {
            id: 0,
            path: PathBuf::from(path),
            duration: 10.0,
            width: w,
            height: h,
            video_codec: codec.into(),
            audio_codec: Some("aac".into()),
            audio_streams: 1,
            subtitle_codecs: vec![],
            attachment_names: vec![],
            video_bitrate: 0,
            audio_bitrate: 0,
            subtitle_bitrate: 0,
            format_bitrate: 0,
            in_point: 0.0,
            out_point: 10.0,
        }
    }

    #[test]
    fn rechaza_codecs_distintos() {
        let mut p = Project::new();
        p.clips.push(clip("a.mp4", "h264", 640, 360));
        p.clips.push(clip("b.mp4", "vp9", 640, 360));
        assert!(check_compatible(&p, false, false).is_err());
    }

    #[test]
    fn rechaza_resoluciones_distintas() {
        let mut p = Project::new();
        p.clips.push(clip("a.mp4", "h264", 640, 360));
        p.clips.push(clip("b.mp4", "h264", 1280, 720));
        assert!(check_compatible(&p, false, false).is_err());
    }

    #[test]
    fn subtitulos_distintos_solo_importan_si_se_incluyen() {
        let mut p = Project::new();
        let mut a = clip("a.mkv", "h264", 640, 360);
        a.subtitle_codecs = vec!["ass".into()];
        let mut b = clip("b.mkv", "h264", 640, 360);
        b.subtitle_codecs = vec![];
        p.clips.push(a);
        p.clips.push(b);
        // A MKV se intenta conservarlos: ahí sí deben coincidir.
        assert!(check_compatible(&p, true, false).is_err());
        // A MP4 se omiten: no molestan.
        assert!(check_compatible(&p, false, false).is_ok());
    }

    #[test]
    fn absolutiza_rutas_relativas() {
        let abs = absolutize(Path::new("demo/salida.mp4"));
        assert!(abs.is_absolute());
        assert!(abs.ends_with("salida.mp4"));
    }

    #[test]
    fn acepta_mismos_parametros() {
        let mut p = Project::new();
        p.clips.push(clip("a.mp4", "h264", 640, 360));
        p.clips.push(clip("b.mkv", "h264", 640, 360));
        assert!(check_compatible(&p, false, false).is_ok());
    }
}
