use anyhow::{anyhow, Context, Result};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

/// Información útil de un archivo de video, obtenida con `ffprobe`.
#[derive(Debug, Clone, PartialEq)]
pub struct ProbeInfo {
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub video_codec: String,
    pub audio_codec: Option<String>,
    /// Cantidad de streams de audio (0 = video mudo).
    pub audio_streams: usize,
    /// Codecs de subtítulos presentes, ej. `["ass"]` (vacío = sin subtítulos).
    pub subtitle_codecs: Vec<String>,
    /// Adjuntos embebidos (típicamente fuentes TTF de los subtítulos), por nombre.
    pub attachment_names: Vec<String>,
    /// Bitrates en bits/segundo por tipo de stream (0 = ffprobe no lo reportó).
    pub video_bitrate: u64,
    pub audio_bitrate: u64,
    pub subtitle_bitrate: u64,
    /// Bitrate del contenedor completo según formato (respaldo si los de
    /// arriba vienen en 0).
    pub format_bitrate: u64,
    pub fps: Option<f64>,
}

/// Marca un proceso hijo de consola para que Windows NO le cree ventana.
/// Sin esto, cada ffmpeg/ffprobe/reg.exe lanzado desde la GUI sin consola
/// propia abre una ventanita negra fugaz (los "flashes" al abrir el programa).
#[cfg(windows)]
pub fn sin_ventana(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
pub fn sin_ventana(_cmd: &mut Command) {}

/// ¿Un ejecutable responde OK a `-version`?
fn tool_runnable(path: &Path) -> bool {
    let mut cmd = Command::new(path);
    sin_ventana(&mut cmd);
    cmd.arg("-version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn exe_name(name: &str) -> String {
    if cfg!(windows) && !name.ends_with(".exe") {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

/// Candidatos donde puede estar la herramienta, en orden de prioridad.
///
/// Importante: NO alcanza con el PATH. Si el usuario abre el .exe desde el
/// Explorador de Windows, el proceso hereda el PATH de la sesión gráfica,
/// que puede ser anterior a la instalación de FFmpeg (winget actualiza el
/// PATH de usuario, pero las apps ya abiertas no se enteran hasta reiniciar
/// sesión). Por eso también se busca:
///  1. variables RUSTYCLIPPER_FFMPEG / RUSTYCLIPPER_FFPROBE (override manual;
///     se aceptan también los nombres viejos CLIPCUT_* por compatibilidad),
///  2. junto al ejecutable de RustyClipper y en una subcarpeta `bin\` (modo portable),
///  3. en el PATH,
///  4. en las rutas conocidas de WinGet / instalaciones típicas de Windows.
fn tool_candidates(name: &str) -> Vec<PathBuf> {
    let exe = exe_name(name);
    let mut out: Vec<PathBuf> = Vec::new();
    let mut push = |p: PathBuf| {
        if !out.contains(&p) {
            out.push(p);
        }
    };

    // 1) Override manual por variable de entorno (nueva primero, vieja como
    // compatibilidad para quien ya la tenía configurada).
    let vars: [&str; 2] = if name == "ffmpeg" {
        ["RUSTYCLIPPER_FFMPEG", "CLIPCUT_FFMPEG"]
    } else {
        ["RUSTYCLIPPER_FFPROBE", "CLIPCUT_FFPROBE"]
    };
    for var in vars {
        if let Ok(p) = std::env::var(var) {
            if !p.trim().is_empty() {
                push(PathBuf::from(p));
                break;
            }
        }
    }

    // 2) Junto a RustyClipper.exe (permite distribuir portable con ffmpeg.exe al lado).
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(dir) = exe_path.parent() {
            push(dir.join(&exe));
            push(dir.join("bin").join(&exe));
        }
    }

    // 3) PATH del proceso.
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            push(dir.join(&exe));
        }
    }

    // 3b) PATH guardado en el registro (HKCU/HKLM). Clave cuando el proceso se
    // abrió desde el Explorador con una sesión anterior a instalar FFmpeg:
    // el entorno heredado puede estar viejo, pero el registro ya es el nuevo
    // (winget escribe ahí la ruta exacta de su carpeta bin).
    for dir in registry_path_dirs() {
        push(dir.join(&exe));
    }

    // 4) Rutas típicas de Windows (WinGet, Chocolatey, Scoop, instalaciones manuales).
    #[cfg(windows)]
    {
        let profile = std::env::var_os("USERPROFILE").map(PathBuf::from);
        // Si LOCALAPPDATA no vino en el entorno, derivarlo del perfil.
        let local = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .or_else(|| profile.as_ref().map(|p| p.join("AppData").join("Local")));
        if let Some(local) = &local {
            push(local.join("Microsoft/WinGet/Links").join(&exe));
            // Paquete WinGet: ...\Packages\Gyan.FFmpeg_*\...\bin\ffmpeg.exe
            let packages = local.join("Microsoft/WinGet/Packages");
            if let Ok(entries) = std::fs::read_dir(&packages) {
                for entry in entries.flatten() {
                    let name_os = entry.file_name();
                    if name_os.to_string_lossy().starts_with("Gyan.FFmpeg") {
                        for p in collect_tool_files(&entry.path(), &exe, 6) {
                            push(p);
                        }
                    }
                }
            }
            push(local.join("Programs/ffmpeg/bin").join(&exe));
            // Destino de la descarga «Códecs Extra» cuando el .exe está en
            // una carpeta no escribible (ver start_ffmpeg_download en app.rs).
            push(local.join("RustyClipper/bin").join(&exe));
        }
        if let Some(profile) = &profile {
            push(profile.join("scoop/apps/ffmpeg/current/bin").join(&exe));
            push(profile.join("scoop/shims").join(&exe));
        }
        push(PathBuf::from("C:/ffmpeg/bin").join(&exe));
        push(PathBuf::from("C:/Program Files/ffmpeg/bin").join(&exe));
        if let Some(pf) = std::env::var_os("ProgramFiles") {
            push(PathBuf::from(pf).join("ffmpeg/bin").join(&exe));
        }
        push(PathBuf::from("C:/ProgramData/chocolatey/bin").join(&exe));
    }

    out
}

/// Busca recursivamente (acotado en profundidad) archivos llamados `file`.
fn collect_tool_files(dir: &Path, file: &str, depth: usize) -> Vec<PathBuf> {
    let mut found = Vec::new();
    if depth == 0 {
        return found;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() && path.file_name().map(|n| n == file).unwrap_or(false) {
            if !found.contains(&path) {
                found.push(path);
            }
        } else if path.is_dir() {
            found.extend(collect_tool_files(&path, file, depth - 1));
        }
    }
    found
}

/// Directorios del PATH registrados en Windows (HKCU + HKLM), ya expandidos.
fn registry_path_dirs() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    #[cfg(windows)]
    {
        for key in [
            r"HKCU\Environment",
            r"HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
        ] {
            let mut reg_cmd = Command::new("reg.exe");
            sin_ventana(&mut reg_cmd);
            let Ok(output) = reg_cmd.args(["query", key, "/v", "Path"]).output() else {
                continue;
            };
            let text = String::from_utf8_lossy(&output.stdout);
            for line in text.lines() {
                let Some(rest) = line
                    .split_once("REG_EXPAND_SZ")
                    .map(|(_, v)| v)
                    .or_else(|| line.split_once("REG_SZ").map(|(_, v)| v))
                else {
                    continue;
                };
                if !line.trim_start().to_ascii_lowercase().starts_with("path") {
                    continue;
                }
                for dir in rest.trim().split(';') {
                    let dir = expand_env_vars(dir.trim());
                    if !dir.is_empty() {
                        let p = PathBuf::from(dir);
                        if !out.contains(&p) {
                            out.push(p);
                        }
                    }
                }
            }
        }
    }
    out
}

fn expand_env_vars(s: &str) -> String {
    let mut result = s.to_string();
    for (k, v) in std::env::vars() {
        result = result.replace(&format!("%{k}%"), &v);
        result = result.replace(&format!("%{}%", k.to_ascii_lowercase()), &v);
        result = result.replace(&format!("%{}%", k.to_ascii_uppercase()), &v);
    }
    result
}

/// Busca una herramienta (`ffmpeg`/`ffprobe`) verificando que realmente ejecute;
/// si ningún candidato responde a `-version` (p. ej. spawn bloqueado), acepta
/// el primero que exista: un `ffmpeg.exe` en el PATH/WinGet casi seguro lo es,
/// y declararlo "no encontrado" sería peor.
pub fn find_tool(name: &str) -> Option<PathBuf> {
    let candidates = tool_candidates(name);
    if let Some(p) = candidates
        .iter()
        .find(|p| p.is_file() && tool_runnable(p))
    {
        return Some(p.clone());
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// Informe de diagnóstico del resolver (para el comando `doctor` y soporte).
pub fn doctor_report() -> String {
    let mut report = String::new();
    report.push_str("Diagnóstico de búsqueda de FFmpeg:\n");
    report.push_str(&format!(
        "  LOCALAPPDATA = {}\n",
        std::env::var("LOCALAPPDATA").unwrap_or_else(|_| "(sin definir)".into())
    ));
    report.push_str(&format!(
        "  USERPROFILE  = {}\n",
        std::env::var("USERPROFILE").unwrap_or_else(|_| "(sin definir)".into())
    ));
    for name in ["ffmpeg", "ffprobe"] {
        let resolved = if name == "ffmpeg" {
            ffmpeg_path()
        } else {
            ffprobe_path()
        };
        match &resolved {
            Some(p) => report.push_str(&format!("{name}: OK -> {}\n", p.display())),
            None => {
                report.push_str(&format!("{name}: NO ENCONTRADO. Candidatos existentes:\n"));
                let mut any = false;
                for cand in tool_candidates(name) {
                    if cand.is_file() {
                        any = true;
                        report.push_str(&format!(
                            "    {} (responde -version: {})\n",
                            cand.display(),
                            tool_runnable(&cand)
                        ));
                    }
                }
                if !any {
                    report.push_str("    (ninguno de los candidatos existe en disco)\n");
                }
            }
        }
    }
    report
}

static FFMPEG_PATH: Mutex<Option<PathBuf>> = Mutex::new(None);
static FFPROBE_PATH: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Ruta resuelta de ffmpeg. Se cachea solo el éxito: si no se encontró, se
/// reintenta en llamadas siguientes (así, tras descargar el FFmpeg completo
/// con «Códecs Extra», se lo encuentra sin reiniciar el programa).
pub fn ffmpeg_path() -> Option<PathBuf> {
    cached_tool(&FFMPEG_PATH, "ffmpeg")
}

/// Ruta resuelta de ffprobe (misma política de caché que `ffmpeg_path`).
pub fn ffprobe_path() -> Option<PathBuf> {
    cached_tool(&FFPROBE_PATH, "ffprobe")
}

/// Vacía la caché de rutas resueltas (tras descargar el FFmpeg completo
/// con «Códecs Extra», la próxima búsqueda encuentra la copia nueva).
pub fn clear_tool_cache() {
    if let Ok(mut guard) = FFMPEG_PATH.lock() {
        *guard = None;
    }
    if let Ok(mut guard) = FFPROBE_PATH.lock() {
        *guard = None;
    }
}

fn cached_tool(cache: &Mutex<Option<PathBuf>>, name: &str) -> Option<PathBuf> {
    if let Ok(guard) = cache.lock() {
        if let Some(p) = &*guard {
            return Some(p.clone());
        }
    }
    let found = find_tool(name);
    if let Some(p) = &found {
        if let Ok(mut guard) = cache.lock() {
            *guard = Some(p.clone());
        }
    }
    found
}

/// ¿`ffmpeg` está disponible (PATH, junto al exe o rutas conocidas)?
pub fn ffmpeg_available() -> bool {
    ffmpeg_path().is_some()
}

/// ¿`ffprobe` está disponible (PATH, junto al exe o rutas conocidas)?
pub fn ffprobe_available() -> bool {
    ffprobe_path().is_some()
}

/// Mensaje de ayuda reutilizable cuando no se encuentra FFmpeg.
pub fn missing_ffmpeg_help() -> String {
    "FFmpeg no encontrado. Instálalo con: winget install Gyan.FFmpeg (luego cerrá y abrí una terminal nueva), \
     o copiá ffmpeg.exe y ffprobe.exe junto a RustyClipper.exe (o en una subcarpeta bin\\ junto a él). \
     Diagnóstico: `RustyClipper doctor`."
        .to_string()
}

fn parse_fps(rate: &str) -> Option<f64> {
    let (num, den) = rate.split_once('/')?;
    let num: f64 = num.parse().ok()?;
    let den: f64 = den.parse().ok()?;
    if den == 0.0 || num == 0.0 {
        None
    } else {
        Some(num / den)
    }
}

/// Ejecuta ffprobe y parsea su JSON.
pub fn probe(path: &Path) -> Result<ProbeInfo> {
    let ffprobe = ffprobe_path().ok_or_else(|| anyhow!("{}", missing_ffmpeg_help()))?;
    let mut probe_cmd = Command::new(&ffprobe);
    sin_ventana(&mut probe_cmd);
    let output = probe_cmd
        .args(["-v", "error", "-show_format", "-show_streams", "-of", "json"])
        .arg(path)
        .output()
        .with_context(|| format!("no se pudo ejecutar ffprobe ('{}')", ffprobe.display()))?;
    if !output.status.success() {
        return Err(anyhow!(
            "ffprobe fallo sobre '{}': {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let json: Value = serde_json::from_slice(&output.stdout)
        .with_context(|| format!("salida invalida de ffprobe para '{}'", path.display()))?;

    let streams = json
        .get("streams")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let video = streams
        .iter()
        .find(|s| s.get("codec_type").and_then(Value::as_str) == Some("video"))
        .ok_or_else(|| anyhow!("'{}' no tiene stream de video", path.display()))?;

    let audio_codec = streams
        .iter()
        .find(|s| s.get("codec_type").and_then(Value::as_str) == Some("audio"))
        .and_then(|s| s.get("codec_name").and_then(Value::as_str))
        .map(str::to_string);
    let audio_streams = streams
        .iter()
        .filter(|s| s.get("codec_type").and_then(Value::as_str) == Some("audio"))
        .count();
    let subtitle_codecs: Vec<String> = streams
        .iter()
        .filter(|s| s.get("codec_type").and_then(Value::as_str) == Some("subtitle"))
        .filter_map(|s| s.get("codec_name").and_then(Value::as_str))
        .map(str::to_string)
        .collect();
    let stream_bitrate = |s: &Value| -> u64 {
        s.get("bit_rate")
            .and_then(Value::as_str)
            .and_then(|b| b.parse::<u64>().ok())
            .unwrap_or(0)
    };
    let video_bitrate = stream_bitrate(video);
    let audio_bitrate: u64 = streams
        .iter()
        .filter(|s| s.get("codec_type").and_then(Value::as_str) == Some("audio"))
        .map(&stream_bitrate)
        .sum();
    let subtitle_bitrate: u64 = streams
        .iter()
        .filter(|s| s.get("codec_type").and_then(Value::as_str) == Some("subtitle"))
        .map(&stream_bitrate)
        .sum();
    let format_bitrate = json
        .get("format")
        .and_then(|f| f.get("bit_rate"))
        .and_then(Value::as_str)
        .and_then(|b| b.parse::<u64>().ok())
        .unwrap_or(0);
    let attachment_names: Vec<String> = streams
        .iter()
        .filter(|s| s.get("codec_type").and_then(Value::as_str) == Some("attachment"))
        .map(|s| {
            s.get("tags")
                .and_then(|t| t.get("filename"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| {
                    s.get("codec_name")
                        .and_then(Value::as_str)
                        .unwrap_or("attachment")
                        .to_string()
                })
        })
        .collect();

    let duration = json
        .get("format")
        .and_then(|f| f.get("duration"))
        .and_then(Value::as_str)
        .and_then(|d| d.parse::<f64>().ok())
        .or_else(|| {
            video
                .get("duration")
                .and_then(Value::as_str)
                .and_then(|d| d.parse::<f64>().ok())
        })
        .ok_or_else(|| anyhow!("ffprobe no reporto duracion para '{}'", path.display()))?;

    Ok(ProbeInfo {
        duration,
        width: video.get("width").and_then(Value::as_u64).unwrap_or(0) as u32,
        height: video.get("height").and_then(Value::as_u64).unwrap_or(0) as u32,
        video_codec: video
            .get("codec_name")
            .and_then(Value::as_str)
            .unwrap_or("?")
            .to_string(),
        audio_codec,
        audio_streams,
        subtitle_codecs,
        attachment_names,
        video_bitrate,
        audio_bitrate,
        subtitle_bitrate,
        format_bitrate,
        fps: video
            .get("avg_frame_rate")
            .and_then(Value::as_str)
            .and_then(parse_fps),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn localiza_herramientas_cuando_existen() {
        // Si hay ffmpeg en la maquina (PATH, WinGet o junto al exe), el
        // resolver debe encontrarlo aunque el PATH del proceso este desactualizado.
        if let Some(p) = ffmpeg_path() {
            assert!(p.is_file());
            assert!(p.to_string_lossy().to_ascii_lowercase().ends_with("ffmpeg.exe")
                || p.to_string_lossy().to_ascii_lowercase().ends_with("ffmpeg"));
        }
        if let Some(p) = ffprobe_path() {
            assert!(p.is_file());
        }
    }

    #[test]
    fn parses_fps() {
        assert_eq!(parse_fps("30/1"), Some(30.0));
        assert_eq!(parse_fps("30000/1001"), Some(30000.0 / 1001.0));
        assert_eq!(parse_fps("0/0"), None);
    }
}
