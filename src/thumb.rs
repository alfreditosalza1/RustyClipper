use crate::probe::{ffmpeg_path, missing_ffmpeg_help, sin_ventana};
use anyhow::{anyhow, bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Modo de extracción de un frame de preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameMode {
    /// Rápido y aproximado: saltea frames que no son keyframes y baja a
    /// `max_width`. Ideal mientras se está arrastrando el playhead: el frame
    /// puede quedar hasta un GOP alejado del tiempo exacto, pero llega al instante.
    Fast,
    /// Exacto en el tiempo pedido, hasta `max_width` px de ancho.
    /// Se usa cuando el playhead queda quieto.
    Accurate,
}

/// Extrae UN frame en `at` segundos y lo devuelve ya decodificado como imagen,
/// sin tocar disco (JPEG por stdout). Pensado para correr en un hilo worker:
/// nunca debe llamarse desde el hilo de la interfaz.
pub fn extract_frame_image(
    input: &Path,
    at: f64,
    mode: FrameMode,
    max_width: u32,
    hwaccel: bool,
) -> Result<egui::ColorImage> {
    let ffmpeg = ffmpeg_path().ok_or_else(|| anyhow!("{}", missing_ffmpeg_help()))?;
    let mut cmd = Command::new(&ffmpeg);
    sin_ventana(&mut cmd);
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"]);
    if mode == FrameMode::Fast {
        // Input option: el decoder solo decodifica keyframes (seek ya hecho).
        cmd.args(["-skip_frame", "nokey"]);
    }
    // Ojo: `-hwaccel auto` suma ~300 ms de probing/init por proceso; medido,
    // empeora al modo Fast y al Accurate en h264 <=1080p. Solo conviene en
    // 4K o codecs pesados (HEVC/AV1/VP9), que decide quien llama.
    if hwaccel {
        cmd.args(["-hwaccel", "auto"]);
    }
    cmd.arg("-ss").arg(format!("{at:.3}"));
    cmd.arg("-i").arg(input);
    cmd.args(["-map", "0:v:0", "-an", "-frames:v", "1"]);
    // Escalar a lo sumo max_width (la previsualización no necesita el 4K original:
    // decodificar/subir texturas enormes era gran parte de la lentitud).
    cmd.arg("-vf")
        .arg(format!("scale='min({max_width},iw)':-2"));
    cmd.args(["-f", "image2pipe", "-vcodec", "mjpeg", "-q:v", "6", "-"]);
    let output = cmd
        .output()
        .context("no se pudo ejecutar ffmpeg para extraer el frame")?;
    if !output.status.success() || output.stdout.is_empty() {
        bail!(
            "ffmpeg no pudo extraer el frame: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let img = image::load_from_memory(&output.stdout)
        .context("ffmpeg devolvio un frame ilegible")?
        .to_rgba8();
    let (w, h) = img.dimensions();
    Ok(egui::ColorImage::from_rgba_unmultiplied(
        [w as usize, h as usize],
        img.as_raw(),
    ))
}

/// Extrae un frame a disco (compatibilidad; el preview usa `extract_frame_image`).
pub fn extract_frame(input: &Path, at: f64, dest: &Path) -> Result<()> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    let ffmpeg = ffmpeg_path().ok_or_else(|| anyhow!("{}", missing_ffmpeg_help()))?;
    let mut cmd = Command::new(&ffmpeg);
    sin_ventana(&mut cmd);
    let output = cmd
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
        .arg("-ss")
        .arg(format!("{at:.3}"))
        .arg("-i")
        .arg(input)
        .args(["-map", "0:v:0", "-an", "-frames:v", "1", "-q:v", "4"])
        .arg(dest)
        .output()
        .context("no se pudo ejecutar ffmpeg para extraer el frame")?;
    if !output.status.success() {
        bail!(
            "ffmpeg no pudo extraer el frame: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

pub fn thumb_path(clip_id: u64, at_ms: u64) -> PathBuf {
    std::env::temp_dir()
        .join("rustyclipper-thumbs")
        .join(format!("clip{clip_id}_{at_ms}.jpg"))
}

/// Carga un JPEG/PNG del disco como imagen de egui.
pub fn load_color_image(path: &Path) -> Result<egui::ColorImage> {
    let img = image::open(path)
        .with_context(|| format!("no se pudo abrir la imagen '{}'", path.display()))?
        .to_rgba8();
    let (w, h) = img.dimensions();
    Ok(egui::ColorImage::from_rgba_unmultiplied(
        [w as usize, h as usize],
        img.as_raw(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::{ffmpeg_available, ffprobe_available};
    use std::time::Instant;

    #[test]
    fn extrae_frame_redimensionado_por_pipe() {
        if !ffmpeg_available() || !ffprobe_available() {
            eprintln!("ffmpeg/ffprobe ausentes: test omitido");
            return;
        }
        let dir = std::env::temp_dir().join(format!("rustyclipper-thumb-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let video = dir.join("t.mp4");
        let ffmpeg = ffmpeg_path().unwrap();
        let st = Command::new(&ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y"])
            .args(["-f", "lavfi", "-i", "testsrc2=size=1920x1080:rate=30:duration=10"])
            .args(["-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p", "-g", "250"])
            .arg(&video)
            .status()
            .unwrap();
        assert!(st.success());

        let t0 = Instant::now();
        let fast = extract_frame_image(&video, 3.7, FrameMode::Fast, 640, false).unwrap();
        eprintln!("fast 640px: {:?}", t0.elapsed());
        assert!(fast.size[0] <= 640, "fast no redimensiono: {:?}", fast.size);

        let t1 = Instant::now();
        let exact = extract_frame_image(&video, 3.7, FrameMode::Accurate, 960, false).unwrap();
        eprintln!("accurate 960px: {:?}", t1.elapsed());
        assert!(exact.size[0] <= 960, "accurate no redimensiono: {:?}", exact.size);
        assert_eq!(exact.size[0] % 2, 0);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
