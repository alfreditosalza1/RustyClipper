use crate::probe::{probe, ProbeInfo};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Un clip de la linea de tiempo: un rango [in_point, out_point] de un archivo.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Clip {
    pub id: u64,
    pub path: PathBuf,
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub video_codec: String,
    pub audio_codec: Option<String>,
    #[serde(default)]
    pub audio_streams: usize,
    #[serde(default)]
    pub subtitle_codecs: Vec<String>,
    #[serde(default)]
    pub attachment_names: Vec<String>,
    #[serde(default)]
    pub video_bitrate: u64,
    #[serde(default)]
    pub audio_bitrate: u64,
    #[serde(default)]
    pub subtitle_bitrate: u64,
    #[serde(default)]
    pub format_bitrate: u64,
    /// Inicio del rango visible, en segundos del archivo original.
    pub in_point: f64,
    /// Fin del rango visible, en segundos del archivo original.
    pub out_point: f64,
}

impl Clip {
    pub fn from_path(id: u64, path: PathBuf) -> Result<Self> {
        let info = probe(&path).with_context(|| format!("{path:?}"))?;
        Ok(Self::from_probe(id, path, &info))
    }

    pub fn from_probe(id: u64, path: PathBuf, info: &ProbeInfo) -> Self {
        Self {
            id,
            path,
            duration: info.duration,
            width: info.width,
            height: info.height,
            video_codec: info.video_codec.clone(),
            audio_codec: info.audio_codec.clone(),
            audio_streams: info.audio_streams,
            subtitle_codecs: info.subtitle_codecs.clone(),
            attachment_names: info.attachment_names.clone(),
            video_bitrate: info.video_bitrate,
            audio_bitrate: info.audio_bitrate,
            subtitle_bitrate: info.subtitle_bitrate,
            format_bitrate: info.format_bitrate,
            in_point: 0.0,
            out_point: info.duration,
        }
    }

    pub fn visible_duration(&self) -> f64 {
        (self.out_point - self.in_point).max(0.0)
    }

    /// Mantiene los puntos dentro de [0, duration] y con in < out.
    pub fn clamp_points(&mut self) {
        self.in_point = self.in_point.clamp(0.0, self.duration.max(0.0));
        self.out_point = self.out_point.clamp(0.0, self.duration.max(0.0));
        if self.out_point <= self.in_point {
            self.out_point = self.in_point;
        }
    }

    pub fn file_name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.display().to_string())
    }
}

/// Proyecto: lista ordenada de clips. Se guarda como JSON.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Project {
    pub clips: Vec<Clip>,
    #[serde(default)]
    pub next_id: u64,
    /// Última salida elegida por el usuario (se guarda con el proyecto).
    #[serde(default)]
    pub output: Option<PathBuf>,
}

/// Extensiones de salida que el passthrough maneja bien como destino.
const SUPPORTED_OUTPUT_EXTS: [&str; 6] = ["mp4", "mkv", "mov", "webm", "m4v", "avi"];

impl Project {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_clip(&mut self, path: PathBuf) -> Result<usize> {
        let id = self.next_id;
        self.next_id += 1;
        let clip = Clip::from_path(id, path.clone())
            .with_context(|| format!("no se pudo agregar '{}'", path.display()))?;
        self.clips.push(clip);
        Ok(self.clips.len() - 1)
    }

    pub fn add_clip_with_probe(&mut self, path: PathBuf, info: &ProbeInfo) {
        let id = self.next_id;
        self.next_id += 1;
        self.clips.push(Clip::from_probe(id, path, info));
    }

    pub fn total_duration(&self) -> f64 {
        self.clips.iter().map(|c| c.visible_duration()).sum()
    }

    /// Tamaño estimado del archivo a exportar en bytes:
    /// suma de `bitrate × duración_visible` de los streams que van a la
    /// salida (video+audio siempre; subtítulos solo si `include_subtitles`).
    /// Es una estimación: el passthrough arranca en el keyframe anterior
    /// (ocupa un poco más) y el VBR varía por tramo. Las fuentes adjuntas
    /// se ignoran (decenas de KB). Si un clip no trae bitrates de streams,
    /// se usa el del contenedor como respaldo.
    pub fn estimated_output_bytes(&self, include_subtitles: bool) -> u64 {
        let mut total = 0.0f64;
        for clip in &self.clips {
            let mut bps = clip.video_bitrate + clip.audio_bitrate;
            if include_subtitles {
                bps += clip.subtitle_bitrate;
            }
            if bps == 0 {
                bps = clip.format_bitrate;
            }
            total += bps as f64 * clip.visible_duration() / 8.0;
        }
        total.round() as u64
    }

    /// Extensión sugerida para la salida: la del primer clip si es un formato
    /// de destino razonable (MKV de anime -> MKV, MP4 -> MP4); si no, MP4.
    /// Así, exportar un `.mkv` ya sugiere `.mkv` (conserva subtítulos ASS)
    /// en vez de forzar MP4.
    pub fn suggested_extension(&self) -> String {
        let ext = self
            .clips
            .first()
            .and_then(|c| c.path.extension())
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        if SUPPORTED_OUTPUT_EXTS.contains(&ext.as_str()) {
            ext
        } else {
            "mp4".to_string()
        }
    }

    /// Ruta de salida sugerida: `<carpeta del primer clip>/<nombre>_edit.<ext>`.
    pub fn suggested_output_path(&self) -> Option<PathBuf> {
        let first = self.clips.first()?;
        let ext = self.suggested_extension();
        let stem = first
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "resultado".to_string());
        let file_name = format!("{stem}_edit.{ext}");
        Some(match first.path.parent() {
            Some(dir) if !dir.as_os_str().is_empty() => dir.join(file_name),
            _ => PathBuf::from(file_name),
        })
    }

    /// Divide el clip `index` en dos en el instante `at` (segundos del archivo).
    /// Devuelve el indice de la segunda mitad, o None si `at` no corta nada.
    pub fn split_clip(&mut self, index: usize, at: f64) -> Option<usize> {
        let clip = self.clips.get(index)?;
        if at <= clip.in_point + 0.05 || at >= clip.out_point - 0.05 {
            return None;
        }
        let mut second = clip.clone();
        second.id = self.next_id;
        self.next_id += 1;
        second.in_point = at;
        self.clips[index].out_point = at;
        self.clips.insert(index + 1, second);
        Some(index + 1)
    }

    /// Posicion global -> (indice de clip, tiempo local en el archivo).
    pub fn locate(&self, global: f64) -> Option<(usize, f64)> {
        let mut acc = 0.0;
        for (i, clip) in self.clips.iter().enumerate() {
            let len = clip.visible_duration();
            if global < acc + len || i == self.clips.len() - 1 {
                let local = clip.in_point + (global - acc).clamp(0.0, len);
                return Some((i, local));
            }
            acc += len;
        }
        None
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let text = serde_json::to_string_pretty(self)?;
        std::fs::write(path, text)
            .with_context(|| format!("no se pudo guardar el proyecto en '{}'", path.display()))
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("no se pudo leer '{}'", path.display()))?;
        // Tolerar un BOM UTF-8 (algunos editores de Windows lo anteponen).
        let text = text.trim_start_matches('\u{feff}');
        let mut project: Project = serde_json::from_str(text)
            .with_context(|| format!("'{}' no es un proyecto valido", path.display()))?;
        if project.next_id == 0 {
            project.next_id = project
                .clips
                .iter()
                .map(|c| c.id + 1)
                .max()
                .unwrap_or(1);
        }
        for clip in &mut project.clips {
            clip.clamp_points();
        }
        Ok(project)
    }

    pub fn validate(&self) -> Result<()> {
        if self.clips.is_empty() {
            bail!("el proyecto no tiene clips");
        }
        for clip in &self.clips {
            if clip.visible_duration() <= 0.0 {
                bail!("el clip '{}' tiene un rango vacio (in >= out)", clip.file_name());
            }
            if !clip.path.exists() {
                bail!("no se encuentra el archivo '{}'", clip.path.display());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_project() -> Project {
        let info = ProbeInfo {
            duration: 10.0,
            width: 640,
            height: 360,
            video_codec: "h264".into(),
            audio_codec: Some("aac".into()),
            audio_streams: 1,
            subtitle_codecs: vec![],
            attachment_names: vec![],
            video_bitrate: 8_000_000,
            audio_bitrate: 128_000,
            subtitle_bitrate: 0,
            format_bitrate: 8_128_000,
            fps: Some(30.0),
        };
        let mut p = Project::new();
        p.add_clip_with_probe(PathBuf::from("a.mp4"), &info);
        p
    }

    #[test]
    fn split_creates_two_clips() {
        let mut p = test_project();
        let at = p.split_clip(0, 4.0).unwrap();
        assert_eq!(p.clips.len(), 2);
        assert_eq!(at, 1);
        assert!((p.clips[0].out_point - 4.0).abs() < 1e-9);
        assert!((p.clips[1].in_point - 4.0).abs() < 1e-9);
        assert!((p.total_duration() - 10.0).abs() < 1e-9);
    }

    #[test]
    fn split_at_edges_does_nothing() {
        let mut p = test_project();
        assert!(p.split_clip(0, 0.0).is_none());
        assert!(p.split_clip(0, 10.0).is_none());
        assert_eq!(p.clips.len(), 1);
    }

    #[test]
    fn sugiere_extension_del_primer_clip() {
        let mut p = test_project(); // a.mp4
        assert_eq!(p.suggested_extension(), "mp4");

        p.clips[0].path = PathBuf::from(r"C:\Videos\anime [Subs].mkv");
        assert_eq!(p.suggested_extension(), "mkv");

        p.clips[0].path = PathBuf::from("video.WEBM");
        assert_eq!(p.suggested_extension(), "webm");

        // Formatos raros como salida: MP4 por defecto.
        p.clips[0].path = PathBuf::from("captura.ts");
        assert_eq!(p.suggested_extension(), "mp4");

        assert_eq!(Project::new().suggested_extension(), "mp4");
    }

    #[test]
    fn sugiere_ruta_junto_a_la_fuente() {
        let mut p = test_project();
        p.clips[0].path = PathBuf::from(r"C:\Users\Ryzen\Downloads\[SubsPlease] Dark Summoner - 08.mkv");
        let suggested = p.suggested_output_path().unwrap();
        assert_eq!(suggested.extension().unwrap(), "mkv");
        assert!(
            suggested.to_string_lossy().ends_with("_edit.mkv"),
            "{suggested:?}"
        );
        assert!(
            suggested.to_string_lossy().contains("Downloads"),
            "{suggested:?}"
        );
        assert!(Project::new().suggested_output_path().is_none());
    }

    #[test]
    fn estima_tamano_por_bitrates_y_duracion_visible() {
        let mut p = test_project(); // video 8 Mbps, audio 128 kbps
        p.clips[0].in_point = 2.0;
        p.clips[0].out_point = 6.0; // visible: 4 s
        // (8_000_000 + 128_000) bps * 4 s / 8 = 4_064_000 bytes
        assert_eq!(p.estimated_output_bytes(false), 4_064_000);
        p.clips[0].subtitle_bitrate = 16_000;
        assert_eq!(p.estimated_output_bytes(true), 4_072_000);
        // Sin bitrates de streams: respaldo al del contenedor (8_128_000).
        p.clips[0].video_bitrate = 0;
        p.clips[0].audio_bitrate = 0;
        p.clips[0].subtitle_bitrate = 0;
        assert_eq!(p.estimated_output_bytes(false), 4_064_000);
    }

    #[test]
    fn locate_maps_global_to_local() {
        let mut p = test_project();
        p.clips[0].in_point = 2.0;
        p.clips[0].out_point = 8.0; // visible: 6 s (del 2 al 8 del archivo)
        let (idx, local) = p.locate(1.5).unwrap();
        assert_eq!(idx, 0);
        assert!((local - 3.5).abs() < 1e-9);
    }
}
