use crate::export::{check_output_writable, ensure_not_same_input, export_passthrough_lang};
use crate::i18n::{self, Language};
use crate::probe::{clear_tool_cache, ffmpeg_available, ffprobe_available, sin_ventana};
use crate::project::Project;
use crate::thumb::{extract_frame_image, FrameMode};
use crate::timefmt::{format_bytes, format_hms, format_hms_short};
use egui::{Color32, Context, Pos2, Rect, Sense, Stroke, Vec2};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

type PreviewKey = (u64, u64); // (clip id, bucket de 250 ms)

/// Foto del estado editable para deshacer/rehacer (Ctrl+Z / Ctrl+Y).
/// No incluye el texto de salida: si el usuario escribió una ruta propia,
/// deshacer un corte no se la pisa.
#[derive(Clone)]
struct EditorSnapshot {
    project: Project,
    selected: Option<usize>,
    playhead: f64,
}

/// Agrega a una pila de deshacer/rehacer con tope de 50 entradas.
fn push_capped<T>(stack: &mut Vec<T>, item: T) {
    stack.push(item);
    if stack.len() > 50 {
        stack.remove(0);
    }
}

struct PreviewRequest {
    key: PreviewKey,
    path: PathBuf,
    at: f64,
    mode: FrameMode,
    hwaccel: bool,
}

struct PreviewResult {
    key: PreviewKey,
    mode: FrameMode,
    image: Option<egui::ColorImage>,
}

/// Hilo worker dedicado a extraer frames: la interfaz nunca espera a FFmpeg.
/// Si mientras extrae llegan pedidos nuevos, descarta todos menos el último
/// (al arrastrar el playhead solo importa la posición más reciente).
fn spawn_preview_worker() -> (Sender<PreviewRequest>, Receiver<PreviewResult>) {
    let (req_tx, req_rx) = channel::<PreviewRequest>();
    let (res_tx, res_rx) = channel::<PreviewResult>();
    std::thread::spawn(move || {
        while let Ok(mut req) = req_rx.recv() {
            while let Ok(newer) = req_rx.try_recv() {
                req = newer;
            }
            let max_width = match req.mode {
                FrameMode::Fast => 640,
                FrameMode::Accurate => 960,
            };
            let image =
                extract_frame_image(&req.path, req.at, req.mode, max_width, req.hwaccel).ok();
            if res_tx
                .send(PreviewResult {
                    key: req.key,
                    mode: req.mode,
                    image,
                })
                .is_err()
            {
                break;
            }
        }
    });
    (req_tx, res_rx)
}

enum ExportEvent {
    Progress(f32, String),
    Done(String, PathBuf),
    Failed(String),
}

/// Abre en el explorador de archivos la carpeta que contiene `ruta`, con
/// el archivo pre-seleccionado (al terminar bien una exportación).
fn abrir_carpeta_contenedora(ruta: &Path) {
    let abs = if ruta.is_absolute() {
        ruta.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|c| c.join(ruta))
            .unwrap_or_else(|_| ruta.to_path_buf())
    };
    if !abs.parent().map(|p| p.is_dir()).unwrap_or(false) {
        return;
    }
    #[cfg(windows)]
    {
        // ShellExecuteW con /select,"<ruta>": abre la carpeta con el archivo
        // ya seleccionado/enfocado, como click del usuario. OJO: pasar
        // `/select,<ruta>` como argumento de Command rompe con rutas con
        // espacios (Explorer la trunca y abre Mis Documentos); por eso la
        // ruta va entrecomillada dentro de los parámetros de ShellExecute.
        use std::os::windows::ffi::OsStrExt;
        let params = format!("/select,\"{}\"", abs.display());
        let params_w: Vec<u16> = std::ffi::OsString::from(params)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let file_w: Vec<u16> = std::ffi::OsString::from("explorer.exe")
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            windows_sys::Win32::UI::Shell::ShellExecuteW(
                0, // HWND nulo (en windows-sys 0.52 los handles son isize)
                std::ptr::null(),
                file_w.as_ptr(),
                params_w.as_ptr(),
                std::ptr::null(),
                windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
            );
        }
    }
    #[cfg(target_os = "macos")]
    {
        // open -R revela el archivo seleccionado en Finder.
        let _ = std::process::Command::new("open").arg("-R").arg(&abs).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        // xdg-open no tiene "seleccionar archivo" portable: abre la carpeta.
        if let Some(carpeta) = abs.parent() {
            let _ = std::process::Command::new("xdg-open").arg(carpeta).spawn();
        }
    }
}

/// Busca un archivo por nombre dentro de un árbol, prefiriendo rutas que
/// contengan una carpeta `bin` (estructura típica de las builds de FFmpeg).
fn find_file_recursive(dir: &Path, file_name: &str) -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.file_name().map(|n| n == file_name).unwrap_or(false) {
                found.push(p);
            }
        }
    }
    found.sort_by_key(|p| {
        let in_bin = p
            .parent()
            .and_then(|parent| parent.file_name())
            .map(|n| n == "bin")
            .unwrap_or(false);
        (!in_bin, p.components().count())
    });
    found.into_iter().next()
}

/// ZIP con la build reducida de FFmpeg (ffmpeg+ffprobe) embebida en el
/// ejecutable: un solo `.exe` que funciona sin instalar nada.
const EMBEDDED_FFMPEG_ZIP: &[u8] = include_bytes!("../assets/ffmpeg-min.zip");

/// Si no hay FFmpeg del sistema, extrae la build reducida embebida a
/// `%LOCALAPPDATA%\RustyClipper\ffmpeg-min-<hash>\bin\` (solo la primera
/// vez) y la deja como override del proceso vía variables RUSTYCLIPPER_*.
/// La copia completa descargada con «Códecs Extra» tiene prioridad sobre
/// esta (al terminar esa descarga se quitan estos overrides: ver
/// poll_download).
pub fn ensure_embedded_ffmpeg() {
    if crate::probe::ffmpeg_path().is_some() && crate::probe::ffprobe_path().is_some() {
        return;
    }
    // Hash FNV-1a del ZIP embebido: si cambia la build, cambia la carpeta.
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in EMBEDDED_FFMPEG_ZIP {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    let base_dir = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(|p| PathBuf::from(p).join("AppData").join("Local"))
        })
        .map(|local| local.join("RustyClipper").join(format!("ffmpeg-min-{hash:016x}")));
    let Some(base) = base_dir else {
        return;
    };
    let bin = base.join("bin");
    let ffmpeg_exe = bin.join("ffmpeg.exe");
    let ffprobe_exe = bin.join("ffprobe.exe");
    if !(ffmpeg_exe.is_file() && ffprobe_exe.is_file()) {
        if std::fs::create_dir_all(&base).is_err() {
            return;
        }
        let zip_tmp = base.with_extension(format!("zip-{}", std::process::id()));
        if std::fs::write(&zip_tmp, EMBEDDED_FFMPEG_ZIP).is_err() {
            return;
        }
        let mut tar = std::process::Command::new("tar.exe");
        sin_ventana(&mut tar);
        let ok = tar
            .arg("-xf")
            .arg(&zip_tmp)
            .arg("-C")
            .arg(&base)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        let _ = std::fs::remove_file(&zip_tmp);
        if !ok || !(ffmpeg_exe.is_file() && ffprobe_exe.is_file()) {
            return;
        }
    }
    std::env::set_var("RUSTYCLIPPER_FFMPEG", &ffmpeg_exe);
    std::env::set_var("RUSTYCLIPPER_FFPROBE", &ffprobe_exe);
}

/// Tamaño total a descargar (HEAD), para la barra de progreso. None si falla.
fn remote_content_length(url: &str) -> Option<u64> {
    let mut cmd = std::process::Command::new("curl.exe");
    sin_ventana(&mut cmd);
    let output = cmd.args(["-sIL", url]).output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .rev()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            if name.trim().eq_ignore_ascii_case("content-length") {
                value.trim().parse::<u64>().ok()
            } else {
                None
            }
        })
}

/// Carpeta destino de la FFmpeg completa: `bin\` junto al ejecutable si es
/// escribible; si no, `%LOCALAPPDATA%\RustyClipper\bin\`.
fn writable_bin_dir() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("bin"));
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(PathBuf::from(local).join("RustyClipper").join("bin"));
    }
    for bin in candidates {
        if std::fs::create_dir_all(&bin).is_ok() {
            let probe_file = bin.join(".rustyclipper-write-test");
            if std::fs::write(&probe_file, b"").is_ok() {
                let _ = std::fs::remove_file(&probe_file);
                return Some(bin);
            }
        }
    }
    None
}

/// Descarga la build completa de FFmpeg (Gyan), extrae ffmpeg/ffprobe y los
/// deja en la carpeta destino. Corre en el hilo de descarga; reporta
/// progreso por el canal. Devuelve la carpeta destino.
fn download_full_ffmpeg(
    lang: Language,
    tx: &Sender<DownloadEvent>,
) -> Result<PathBuf, String> {
    // Gyan ya no publica la build full en ZIP: va en .7z (tar.exe lo abre).
    const URL: &str = "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-full.7z";
    let tmp_root = std::env::temp_dir().join(format!(
        "rustyclipper-ffmpeg-dl-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_root);
    std::fs::create_dir_all(&tmp_root).map_err(|e| format!("{e}"))?;
    let zip_path = tmp_root.join("ffmpeg-full.7z");
    let extract_dir = tmp_root.join("extract");
    std::fs::create_dir_all(&extract_dir).map_err(|e| format!("{e}"))?;

    let total = remote_content_length(URL);
    let total_mb = total.map(|t| t as f64 / 1_048_576.0);

    let mut curl = std::process::Command::new("curl.exe");
    sin_ventana(&mut curl);
    curl.args(["-L", "--fail", "--silent", "--show-error", "-o"])
        .arg(&zip_path)
        .arg(URL)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut child = curl
        .spawn()
        .map_err(|e| format!("no se pudo ejecutar curl.exe: {e}"))?;
    let mut last_mb = -1i64;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {
                let size = std::fs::metadata(&zip_path).map(|m| m.len()).unwrap_or(0);
                let mb = (size / 1_048_576) as i64;
                if mb != last_mb {
                    last_mb = mb;
                    let frac = match total {
                        Some(t) if t > 0 => (size as f32 / t as f32).min(0.99),
                        _ => 0.0,
                    };
                    let _ = tx.send(DownloadEvent::Progress(
                        frac,
                        i18n::downloading_ffmpeg(lang, size as f64 / 1_048_576.0, total_mb),
                    ));
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            Err(e) => return Err(format!("curl: {e}")),
        }
    };
    if !status.success() {
        let _ = std::fs::remove_dir_all(&tmp_root);
        return Err(format!("curl termino con estado {status}"));
    }

    let _ = tx.send(DownloadEvent::Progress(
        0.99,
        lang.texts().extracting_ffmpeg.to_string(),
    ));
    let mut tar = std::process::Command::new("tar.exe");
    sin_ventana(&mut tar);
    let tar_status = tar
        .arg("-xf")
        .arg(&zip_path)
        .arg("-C")
        .arg(&extract_dir)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|e| format!("no se pudo ejecutar tar.exe: {e}"))?;
    if !tar_status.success() {
        let _ = std::fs::remove_dir_all(&tmp_root);
        return Err(format!("tar.exe termino con estado {tar_status}"));
    }

    let ffmpeg_src = find_file_recursive(&extract_dir, "ffmpeg.exe")
        .ok_or_else(|| "no se encontro ffmpeg.exe en el ZIP descargado".to_string())?;
    let ffprobe_src = find_file_recursive(&extract_dir, "ffprobe.exe")
        .ok_or_else(|| "no se encontro ffprobe.exe en el ZIP descargado".to_string())?;
    let bin_dir = writable_bin_dir().ok_or_else(|| {
        "no hay carpeta escribible para instalar FFmpeg (junto al programa ni en LocalAppData)".to_string()
    })?;
    std::fs::copy(&ffmpeg_src, bin_dir.join("ffmpeg.exe"))
        .map_err(|e| format!("no se pudo copiar ffmpeg.exe: {e}"))?;
    std::fs::copy(&ffprobe_src, bin_dir.join("ffprobe.exe"))
        .map_err(|e| format!("no se pudo copiar ffprobe.exe: {e}"))?;
    let _ = std::fs::remove_dir_all(&tmp_root);
    Ok(bin_dir)
}

enum DownloadEvent {
    Progress(f32, String),
    Done(PathBuf),
    Failed(String),
}

enum DownloadState {
    Idle,
    Running {
        rx: Receiver<DownloadEvent>,
        progress: f32,
        message: String,
    },
}

enum ExportState {
    Idle,
    Running {
        rx: Receiver<ExportEvent>,
        progress: f32,
        message: String,
    },
    Done(String),
    Failed(String),
}

pub struct EditorApp {
    project: Project,
    selected: Option<usize>,
    /// Selección múltiple por id de clip (Ctrl+click en timeline/lista).
    /// `selected` es el primario (ancla para dividir/marcar); la selección
    /// efectiva es {primario} ∪ estos ids. Por id y no por índice para que
    /// sobreviva a corrimientos al dividir o quitar otros clips.
    multi_selected: HashSet<u64>,
    /// Posicion global del playhead (suma de duraciones visibles).
    playhead: f64,
    playing: bool,
    last_tick: Instant,
    ffmpeg_ok: bool,
    ffprobe_ok: bool,
    status: String,
    /// Idioma de la interfaz (ES por defecto; botones ES/En en la barra).
    language: Language,
    /// true = modo oscuro (por defecto), false = modo claro.
    dark_mode: bool,
    /// Últimos 4 mensajes de estado (bitácora visible abajo, el último es `status`).
    log: VecDeque<String>,
    output_text: String,
    /// true mientras la salida sea la sugerida automáticamente (según el
    /// primer clip); el usuario la vuelve manual al escribirla/elegirla.
    output_auto: bool,
    /// Hover del frame anterior del botón Exportar (para sus colores).
    export_btn_hovered: bool,
    export_state: ExportState,
    download_state: DownloadState,
    /// Ventana de confirmación de «Códecs Extra» abierta (modal).
    confirm_codecs_open: bool,
    preview: Option<egui::TextureHandle>,
    /// Textura que se está mostrando actualmente.
    preview_key: Option<PreviewKey>,
    /// Posición que el playhead pide ahora mismo (puede ir por delante de la preview).
    demand_key: Option<PreviewKey>,
    accurate_key: Option<PreviewKey>,
    requested_accurate_key: Option<PreviewKey>,
    preview_busy: bool,
    preview_seq: u64,
    preview_tx: Sender<PreviewRequest>,
    preview_rx: Receiver<PreviewResult>,
    preview_cache: HashMap<PreviewKey, egui::TextureHandle>,
    preview_cache_order: VecDeque<PreviewKey>,
    undo_stack: Vec<EditorSnapshot>,
    redo_stack: Vec<EditorSnapshot>,
    /// La ventana arranca oculta (with_visible(false)) y se muestra en el
    /// primer frame, ya maximizada: evita flashes al abrir.
    shown_once: bool,
}

impl EditorApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        // Maximizar por comando además del with_maximized(true) del builder:
        // refuerza el estado maximizado tras aplicar el tamaño inicial (en
        // eframe/winit ese orden a veces deja la ventana sin maximizar),
        // así abre siempre cubriendo la pantalla, cualquiera sea su tamaño.
        cc.egui_ctx
            .send_viewport_cmd(egui::ViewportCommand::Maximized(true));
        // Modo oscuro por defecto (explícito, no seguir el del sistema).
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        let ffmpeg_ok = ffmpeg_available();
        let ffprobe_ok = ffprobe_available();
        let language = Language::Es;
        let texts = language.texts();
        let status = if ffmpeg_ok && ffprobe_ok {
            texts.initial_ready.to_string()
        } else {
            texts.missing_ffmpeg.to_string()
        };
        let (preview_tx, preview_rx) = spawn_preview_worker();
        Self {
            project: Project::new(),
            selected: None,
            multi_selected: HashSet::new(),
            playhead: 0.0,
            playing: false,
            last_tick: Instant::now(),
            ffmpeg_ok,
            ffprobe_ok,
            log: VecDeque::from([status.clone()]),
            status,
            language,
            dark_mode: true,
            output_text: String::new(),
            output_auto: true,
            export_btn_hovered: false,
            export_state: ExportState::Idle,
            download_state: DownloadState::Idle,
            confirm_codecs_open: false,
            preview: None,
            preview_key: None,
            demand_key: None,
            accurate_key: None,
            requested_accurate_key: None,
            preview_busy: false,
            preview_seq: 0,
            preview_tx,
            preview_rx,
            preview_cache: HashMap::new(),
            preview_cache_order: VecDeque::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            shown_once: false,
        }
    }

    /// Registra un mensaje de estado en la bitácora visible (últimos 4,
    /// sin repetir el mismo mensaje dos veces seguidas).
    fn set_dark_mode(&mut self, ctx: &Context, dark: bool) {
        self.dark_mode = dark;
        ctx.set_visuals(if dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        });
    }

    fn set_language(&mut self, lang: Language) {
        if self.language == lang {
            return;
        }
        self.language = lang;
        self.set_status(i18n::language_changed(lang));
    }

    fn set_status(&mut self, msg: String) {
        push_log(&mut self.log, msg.clone());
        self.status = msg;
    }

    fn snapshot(&self) -> EditorSnapshot {
        EditorSnapshot {
            project: self.project.clone(),
            selected: self.selected,
            playhead: self.playhead,
        }
    }

    /// Guarda el estado actual como punto de deshacer (solo para acciones
    /// nuevas: agregar, quitar, dividir, marcar entrada/salida). Una acción
    /// nueva invalida lo que se había deshecho (pila de rehacer vacía).
    fn push_undo(&mut self, snap: EditorSnapshot) {
        push_capped(&mut self.undo_stack, snap);
        self.redo_stack.clear();
    }

    fn restore_snapshot(&mut self, snap: EditorSnapshot) {
        self.project = snap.project;
        self.selected = snap
            .selected
            .filter(|i| *i < self.project.clips.len());
        self.playhead = snap.playhead.clamp(0.0, self.project.total_duration());
        self.multi_selected.clear();
        // Los ids de clip pueden reutilizarse tras deshacer y volver a
        // agregar/dividir: la caché podría mostrar un frame de otro tiempo.
        // Vaciarla cuesta solo re-extraer frames.
        self.preview_cache.clear();
        self.preview_cache_order.clear();
        self.invalidate_preview();
        if self.output_auto {
            self.refresh_suggested_output();
        }
    }

    fn undo(&mut self) {
        let Some(prev) = self.undo_stack.pop() else {
            self.set_status(self.language.texts().nothing_undo.to_string());
            return;
        };
        let current = self.snapshot();
        push_capped(&mut self.redo_stack, current);
        self.restore_snapshot(prev);
        self.set_status(self.language.texts().undone.to_string());
    }

    fn redo(&mut self) {
        let Some(next) = self.redo_stack.pop() else {
            self.set_status(self.language.texts().nothing_redo.to_string());
            return;
        };
        let current = self.snapshot();
        push_capped(&mut self.undo_stack, current);
        self.restore_snapshot(next);
        self.set_status(self.language.texts().redone.to_string());
    }

    /// Si la salida sigue siendo automática, la re-apunta a la sugerida
    /// según el primer clip actual (ej. importar un .mkv -> salida .mkv).
    /// Si el usuario ya escribió/eligió una ruta, no se toca.
    fn refresh_suggested_output(&mut self) {
        if !self.output_auto {
            return;
        }
        self.output_text = self
            .project
            .suggested_output_path()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
    }

    fn add_files(&mut self, paths: Vec<PathBuf>) {
        // El lote completo es una sola acción deshacible.
        let before = self.snapshot();
        let mut added_any = false;
        for path in paths {
            match self.project.add_clip(path.clone()) {
                Ok(idx) => {
                    added_any = true;
                    self.selected = Some(idx);
                    self.set_status(i18n::added(self.language, &path));
                }
                Err(e) => {
                    self.set_status(i18n::could_not_add(self.language, &path, &format!("{e:#}")));
                }
            }
        }
        if added_any {
            self.multi_selected.clear();
            self.push_undo(before);
        }
        self.refresh_suggested_output();
    }

    /// Abre el selector de archivos y agrega lo elegido (lo usan el botón
    /// «Agregar clips...» y el texto-botón «Sin clips: agrega videos...»).
    /// El diálogo va con la ventana principal como padre (`set_parent`):
    /// queda modal, Windows deshabilita la GUI mientras está abierto y no
    /// se puede maximizar/minimizar por encima de él (antes eso dejaba la
    /// interfaz deformada al volver).
    fn pick_and_add_files(&mut self, frame: &eframe::Frame) {
        if let Some(paths) = rfd::FileDialog::new()
            .set_parent(frame)
            .add_filter("Video", &["mp4", "mkv", "mov", "avi", "webm", "m4v", "ts"])
            .pick_files()
        {
            self.add_files(paths);
        }
    }

    fn selected_clip_index(&self) -> Option<usize> {
        self.selected.filter(|i| *i < self.project.clips.len())
    }

    /// Selecciona un clip. Sin Ctrl: reemplaza la selección. Con Ctrl:
    /// suma/quita ese clip conservando los demás (el clickeado pasa a ser
    /// el primario para dividir/marcar).
    fn select_clip(&mut self, idx: usize, toggle: bool) {
        let Some(clip) = self.project.clips.get(idx) else {
            return;
        };
        let id = clip.id;
        let prev_primary_id = self
            .selected
            .and_then(|i| self.project.clips.get(i))
            .map(|c| c.id);
        apply_selection(&mut self.multi_selected, prev_primary_id, id, toggle);
        self.selected = Some(idx);
    }

    /// ¿El clip está en la selección efectiva? Con selección múltiple
    /// cargada manda el conjunto; si está vacío, el primario solo.
    fn is_selected(&self, idx: usize, id: u64) -> bool {
        if self.multi_selected.is_empty() {
            self.selected == Some(idx)
        } else {
            self.multi_selected.contains(&id)
        }
    }

    fn mark_in(&mut self) {
        if let Some(idx) = self.selected_clip_index() {
            if let Some((loc_idx, local)) = self.project.locate(self.playhead) {
                if loc_idx == idx {
                    let before = self.snapshot();
                    let clip = &mut self.project.clips[idx];
                    clip.in_point = local.min(clip.out_point - 0.05).max(0.0);
                    let marked = clip.in_point;
                    self.push_undo(before);
                    self.set_status(i18n::entry_marked(self.language, &format_hms(marked)));
                }
            }
        }
    }

    fn mark_out(&mut self) {
        if let Some(idx) = self.selected_clip_index() {
            if let Some((loc_idx, local)) = self.project.locate(self.playhead) {
                if loc_idx == idx {
                    let before = self.snapshot();
                    let clip = &mut self.project.clips[idx];
                    clip.out_point = local.max(clip.in_point + 0.05).min(clip.duration);
                    let marked = clip.out_point;
                    self.push_undo(before);
                    self.set_status(i18n::exit_marked(self.language, &format_hms(marked)));
                }
            }
        }
    }

    fn split_at_playhead(&mut self) {
        if let Some((idx, local)) = self.project.locate(self.playhead) {
            let before = self.snapshot();
            match self.project.split_clip(idx, local) {
                Some(new_idx) => {
                    self.push_undo(before);
                    self.selected = Some(new_idx);
                    self.set_status(i18n::split_done(self.language));
                }
                None => {
                    self.set_status(i18n::split_edge(self.language));
                }
            }
        }
    }

    /// Quita el primario y todo lo Ctrl-seleccionado, en una sola acción
    /// deshacible.
    fn remove_selected(&mut self) {
        let primary_idx = self.selected_clip_index();
        let primary_id = primary_idx.map(|i| self.project.clips[i].id);
        // Selección efectiva: el conjunto múltiple si hay, o el primario solo.
        let mut targets: HashSet<u64> = self.multi_selected.clone();
        if targets.is_empty() {
            if let Some(id) = primary_id {
                targets.insert(id);
            }
        }
        if targets.is_empty() {
            return;
        }
        let before = self.snapshot();
        self.push_undo(before);
        let count_before = self.project.clips.len();
        self.project.clips.retain(|c| !targets.contains(&c.id));
        let removed = count_before - self.project.clips.len();
        self.multi_selected.clear();
        self.selected = if self.project.clips.is_empty() {
            None
        } else if let Some(pid) = primary_id {
            // Si el primario sobrevivió, mantenerlo (buscado por id); si no,
            // el clip en su misma posición (acotado) pasa a ser el nuevo.
            match self.project.clips.iter().position(|c| c.id == pid) {
                Some(pos) => Some(pos),
                None => Some(primary_idx.unwrap_or(0).min(self.project.clips.len() - 1)),
            }
        } else {
            None
        };
        self.preview_cache.retain(|k, _| !targets.contains(&k.0));
        self.preview_cache_order.retain(|k| !targets.contains(&k.0));
        self.invalidate_preview();
        self.refresh_suggested_output();
        self.set_status(i18n::removed(self.language, removed));
    }

    /// Olvida qué frame se está mostrando/pidiendo (no la caché de texturas).
    fn invalidate_preview(&mut self) {
        self.preview = None;
        self.preview_key = None;
        self.demand_key = None;
        self.accurate_key = None;
        self.requested_accurate_key = None;
    }

    fn clamp_playhead(&mut self) {
        let total = self.project.total_duration();
        self.playhead = self.playhead.clamp(0.0, total);
    }

    fn current_local_time(&self) -> Option<(usize, f64)> {
        self.project.locate(self.playhead)
    }

    fn poll_preview_results(&mut self, ctx: &Context) {
        while let Ok(res) = self.preview_rx.try_recv() {
            self.preview_busy = false;
            // Resultado de una posición que ya no es la pedida: descartar.
            if Some(res.key) != self.demand_key {
                continue;
            }
            if let Some(img) = res.image {
                self.preview_seq += 1;
                let tex = ctx.load_texture(
                    format!("frame-{}-{:?}-{}", res.key.0, res.mode, self.preview_seq),
                    img,
                    egui::TextureOptions::LINEAR,
                );
                self.preview_key = Some(res.key);
                match res.mode {
                    // La GUI ya no pide Fast (solo exacto); se mantiene la
                    // rama por completitud de la API de extracción.
                    FrameMode::Fast => {
                        self.preview = Some(tex);
                    }
                    FrameMode::Accurate => {
                        self.accurate_key = Some(res.key);
                        self.cache_preview_texture(res.key, tex.clone());
                        self.preview = Some(tex);
                    }
                }
                ctx.request_repaint();
            }
            // Si falló, requested_* queda marcado: no reintentar hasta que cambie la posición.
        }
    }

    fn cache_preview_texture(&mut self, key: PreviewKey, tex: egui::TextureHandle) {
        if !self.preview_cache.contains_key(&key) {
            self.preview_cache_order.push_back(key);
            // Tope de caché (~48 texturas 960px) con expulsión de lo más viejo.
            while self.preview_cache_order.len() > 48 {
                if let Some(old) = self.preview_cache_order.pop_front() {
                    self.preview_cache.remove(&old);
                } else {
                    break;
                }
            }
        }
        self.preview_cache.insert(key, tex);
    }

    fn send_preview_request(
        &mut self,
        key: PreviewKey,
        path: PathBuf,
        at: f64,
        mode: FrameMode,
        hwaccel: bool,
    ) {
        self.preview_busy = true;
        let _ = self.preview_tx.send(PreviewRequest {
            key,
            path,
            at,
            mode,
            hwaccel,
        });
    }

    /// Preview asíncrono SOLO exacto: al moverse el playhead se pide
    /// directamente el frame Accurate (960px, instante exacto) al worker y
    /// se cachea. Sin paso intermedio aproximado: la imagen cambia una
    /// sola vez por click. La interfaz nunca espera a FFmpeg.
    fn update_preview(&mut self, ctx: &Context) {
        self.poll_preview_results(ctx);
        let Some((idx, local)) = self.current_local_time() else {
            self.preview = None;
            self.preview_key = None;
            self.demand_key = None;
            return;
        };
        let clip = &self.project.clips[idx];
        // Bucket de 250 ms: no extraer un frame por cada píxel de arrastre.
        let bucket_ms = ((local * 1000.0) / 250.0) as u64 * 250;
        let key = (clip.id, bucket_ms);
        if self.demand_key != Some(key) {
            self.demand_key = Some(key);
            self.requested_accurate_key = None;
        }
        // Hit de caché: instantáneo, sin FFmpeg.
        if let Some(tex) = self.preview_cache.get(&key) {
            self.preview = Some(tex.clone());
            self.preview_key = Some(key);
            self.accurate_key = Some(key);
            return;
        }
        if self.accurate_key != Some(key) && self.requested_accurate_key != Some(key) {
            // La aceleración por hardware solo compensa su costo de init en
            // 4K o codecs pesados decodificando hasta el frame exacto.
            let hwaccel = clip.width >= 2560
                || (clip.width >= 1920
                    && matches!(clip.video_codec.as_str(), "hevc" | "av1" | "vp9"));
            self.send_preview_request(key, clip.path.clone(), local, FrameMode::Accurate, hwaccel);
            self.requested_accurate_key = Some(key);
        }
        if self.preview_busy {
            // Despertar seguido para aplicar el resultado apenas llegue.
            ctx.request_repaint_after(Duration::from_millis(30));
        }
    }

    fn start_export(&mut self) {
        let output = PathBuf::from(self.output_text.trim());
        if self.output_text.trim().is_empty() {
            self.set_status(i18n::choose_output(self.language));
            return;
        }
        if let Err(e) = self.project.validate() {
            self.set_status(i18n::invalid_project(self.language, &format!("{e:#}")));
            return;
        }
        if let Err(e) = ensure_not_same_input(&self.project, &output) {
            self.set_status(format!("{e:#}."));
            return;
        }
        if let Err(e) = check_output_writable(&output) {
            self.set_status(format!("{e:#}."));
            return;
        }
        let (tx, rx) = channel::<ExportEvent>();
        let project = self.project.clone();
        let lang = self.language;
        std::thread::spawn(move || {
            let tx_progress = tx.clone();
            let result = export_passthrough_lang(&project, &output, lang, move |f, m| {
                let _ = tx_progress.send(ExportEvent::Progress(f, m));
            });
            match result {
                Ok(report) => {
                    let msg = i18n::exported_done(
                        lang,
                        &report.output,
                        report.segments,
                        report.warning.as_deref(),
                    );
                    let _ = tx.send(ExportEvent::Done(msg, report.output.clone()));
                }
                Err(e) => {
                    let _ = tx.send(ExportEvent::Failed(format!("{e:#}")));
                }
            }
        });
        self.export_state = ExportState::Running {
            rx,
            progress: 0.0,
            message: self.language.tr("Iniciando...", "Starting...").to_string(),
        };
        self.set_status(i18n::exporting_background(self.language));
    }

    fn poll_export(&mut self) {
        let mut finished: Option<ExportState> = None;
        let mut done_output: Option<PathBuf> = None;
        let mut progress_msgs: Vec<String> = Vec::new();
        {
            if let ExportState::Running {
                rx,
                progress,
                message,
            } = &mut self.export_state
            {
                loop {
                    match rx.try_recv() {
                        Ok(ExportEvent::Progress(f, m)) => {
                            *progress = f;
                            *message = m.clone();
                            progress_msgs.push(m);
                        }
                        Ok(ExportEvent::Done(m, output)) => {
                            finished = Some(ExportState::Done(m));
                            done_output = Some(output);
                            break;
                        }
                        Ok(ExportEvent::Failed(m)) => {
                            finished = Some(ExportState::Failed(m));
                            break;
                        }
                        Err(_) => break,
                    }
                }
            }
        }
        // Recién con el borrow del canal liberado, volcar a la bitácora.
        for m in progress_msgs {
            self.set_status(m);
        }
        if let Some(state) = finished {
            match &state {
                ExportState::Done(m) => self.set_status(m.clone()),
                ExportState::Failed(m) => {
                    self.set_status(i18n::export_failed(self.language, &m))
                }
                _ => {}
            }
            self.export_state = state;
        }
        // Exportación exitosa: abrir la carpeta del resultado.
        if let Some(output) = done_output {
            abrir_carpeta_contenedora(&output);
        }
    }

    /// Botón «Códecs Extra»: descarga la build completa de FFmpeg en segundo
    /// plano y la deja donde el buscador la encuentra sin reiniciar.
    fn start_ffmpeg_download(&mut self) {
        if matches!(self.download_state, DownloadState::Running { .. }) {
            return;
        }
        let lang = self.language;
        let (tx, rx) = channel::<DownloadEvent>();
        std::thread::spawn(move || {
            let result = download_full_ffmpeg(lang, &tx);
            match result {
                Ok(dir) => {
                    let _ = tx.send(DownloadEvent::Done(dir));
                }
                Err(e) => {
                    let _ = tx.send(DownloadEvent::Failed(e));
                }
            }
        });
        self.download_state = DownloadState::Running {
            rx,
            progress: 0.0,
            message: i18n::downloading_ffmpeg(lang, 0.0, None),
        };
        self.set_status(i18n::downloading_ffmpeg(lang, 0.0, None));
    }

    fn poll_download(&mut self) {
        let mut finished: Option<DownloadEvent> = None;
        {
            if let DownloadState::Running {
                rx,
                progress,
                message,
            } = &mut self.download_state
            {
                loop {
                    match rx.try_recv() {
                        Ok(DownloadEvent::Progress(f, m)) => {
                            *progress = f;
                            *message = m;
                        }
                        Ok(done @ DownloadEvent::Done(_)) => {
                            finished = Some(done);
                            break;
                        }
                        Ok(failed @ DownloadEvent::Failed(_)) => {
                            finished = Some(failed);
                            break;
                        }
                        Err(_) => break,
                    }
                }
            }
        }
        if let Some(event) = finished {
            self.download_state = DownloadState::Idle;
            match event {
                DownloadEvent::Done(dir) => {
                    // La completa recién descargada manda sobre la reducida
                    // embebida: quitar el override a la embebida y re-resolver.
                    for var in ["RUSTYCLIPPER_FFMPEG", "RUSTYCLIPPER_FFPROBE"] {
                        let is_embedded = std::env::var_os(var)
                            .map(|v| v.to_string_lossy().contains("ffmpeg-min-"))
                            .unwrap_or(false);
                        if is_embedded {
                            std::env::remove_var(var);
                        }
                    }
                    clear_tool_cache();
                    self.set_status(i18n::ffmpeg_downloaded(self.language, &dir));
                }
                DownloadEvent::Failed(e) => {
                    self.set_status(i18n::ffmpeg_download_failed(self.language, &e));
                }
                DownloadEvent::Progress(_, _) => {}
            }
        }
    }
}

impl eframe::App for EditorApp {
    fn update(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        // Referencia compartible a la ventana para los diálogos nativos
        // (van anclados a ella como padre modal).
        let frame_ref: &eframe::Frame = frame;
        let ctrl_held = ctx.input(|i| i.modifiers.ctrl);

        // Primera aparición: la ventana nació oculta y maximizada; mostrarla
        // recién ahora evita verla chica/negra un instante al abrir.
        if !self.shown_once {
            self.shown_once = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.request_repaint();
        }

        // Con la confirmación de Códecs Extra abierta, los paneles de abajo
        // se deshabilitan (efecto modal); la ventana de confirmación se
        // dibuja al final del update, en una capa superior.

        // --- Archivos arrastrados a la ventana ---
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        if !dropped.is_empty() && !self.confirm_codecs_open {
            self.add_files(dropped);
        }

        // --- Reproduccion (preview por frames: avanza el playhead) ---
        if self.playing {
            let dt = self.last_tick.elapsed().as_secs_f64();
            self.last_tick = Instant::now();
            self.playhead += dt;
            let total = self.project.total_duration();
            if self.playhead >= total {
                self.playhead = total;
                self.playing = false;
            }
            ctx.request_repaint();
        } else {
            self.last_tick = Instant::now();
        }

        // --- Atajos de teclado (no mientras se escribe ni con el modal abierto) ---
        if !ctx.wants_keyboard_input() && !self.confirm_codecs_open {
            // Rehacer primero: Ctrl+Shift+Z también cumple la condición de Ctrl+Z.
            if ctx.input(|i| {
                (i.modifiers.ctrl && i.key_pressed(egui::Key::Y))
                    || (i.modifiers.ctrl && i.modifiers.shift && i.key_pressed(egui::Key::Z))
            }) {
                self.redo();
            } else if ctx.input(|i| i.modifiers.ctrl && i.key_pressed(egui::Key::Z)) {
                self.undo();
            }
            if ctx.input(|i| i.key_pressed(egui::Key::I)) {
                self.mark_in();
            }
            if ctx.input(|i| i.key_pressed(egui::Key::O)) {
                self.mark_out();
            }
            if ctx.input(|i| i.key_pressed(egui::Key::Delete)) {
                self.remove_selected();
            }
        }

        self.poll_export();
        self.poll_download();
        let export_running = matches!(self.export_state, ExportState::Running { .. });
        if export_running {
            ctx.request_repaint_after(Duration::from_millis(100));
        }

        self.clamp_playhead();
        self.update_preview(ctx);
        let texts = self.language.texts();

        // --- Barra superior ---
        egui::TopBottomPanel::top("toolbar").show(ctx, |ui| {
            if self.confirm_codecs_open {
                ui.disable();
            }
            // Fila horizontal común (sin wrap): los botones de idioma van
            // pegados al extremo derecho de la MISMA fila, sin bajar renglón.
            ui.horizontal(|ui| {
                if ui.button(texts.add_clips).clicked() {
                    self.pick_and_add_files(frame_ref);
                }
                if ui.button(texts.remove_clip).clicked() {
                    self.remove_selected();
                }
                // «Códecs Extra»: descarga e instala la build completa de
                // FFmpeg (queda en bin\ junto al programa o en LocalAppData).
                let downloading = matches!(self.download_state, DownloadState::Running { .. });
                if ui
                    .add_enabled(!downloading, egui::Button::new(texts.extra_codex))
                    .clicked()
                {
                    // Primero confirmación: la descarga arranca solo al aceptar.
                    self.confirm_codecs_open = true;
                }
                let lang_btn = |label: &str, active: bool| {
                    if active {
                        egui::Button::new(egui::RichText::new(label).color(Color32::from_gray(205)))
                            .fill(Color32::from_rgb(54, 56, 64))
                            .stroke(Stroke::new(1.0_f32, Color32::from_gray(130)))
                    } else {
                        egui::Button::new(label)
                    }
                };
                // Grupo alineado a la derecha ocupando el resto de la fila.
                // En right-to-left el primer botón queda más a la derecha,
                // así que se agrega En primero y ES después (visual: ES | En).
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // Tema: en oscuro muestra el sol (tocar para pasar a
                    // claro); en claro muestra la luna (tocar para volver).
                    let theme_icon = if self.dark_mode { "☀" } else { "🌙" };
                    let theme_btn =
                        egui::Button::new(egui::RichText::new(theme_icon).size(16.0));
                    if ui.add(theme_btn).clicked() {
                        let next = !self.dark_mode;
                        self.set_dark_mode(ctx, next);
                    }
                    if ui.add(lang_btn("EN", self.language == Language::En)).clicked() {
                        self.set_language(Language::En);
                    }
                    if ui.add(lang_btn("ES", self.language == Language::Es)).clicked() {
                        self.set_language(Language::Es);
                    }
                });
                // Sin botones de proyecto: el uso pensado es corte rápido
                // en la sesión, sin guardar/abrir proyectos desde la GUI.
            });
            if !self.ffmpeg_ok || !self.ffprobe_ok {
                ui.colored_label(
                    if self.dark_mode {
                        Color32::from_rgb(255, 90, 90)
                    } else {
                        Color32::from_rgb(198, 40, 40)
                    },
                    texts.missing_ffmpeg,
                );
            }
        });

        // --- Panel inferior: exportacion + estado ---
        egui::TopBottomPanel::bottom("export_panel").show(ctx, |ui| {
            if self.confirm_codecs_open {
                ui.disable();
            }
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.label(texts.output);
                let edit_resp = ui.add(
                    egui::TextEdit::singleline(&mut self.output_text)
                        .desired_width(720.0)
                        .hint_text(texts.output_hint),
                );
                if edit_resp.changed() {
                    // El usuario escribió algo: deja de ser sugerencia automática.
                    self.output_auto = false;
                }
                if ui.button(texts.browse).clicked() {
                    // El diálogo abre con el formato del primer clip como
                    // filtro elegido (y nombre/carpeta sugeridos si aplica):
                    // importar un .mkv ofrece .mkv por defecto, no .mp4.
                    let ext = self.project.suggested_extension();
                    let mut dialog = rfd::FileDialog::new().set_parent(frame_ref);
                    match ext.as_str() {
                        "mkv" => {
                            dialog = dialog
                                .add_filter("Video MKV", &["mkv"])
                                .add_filter("Video MP4", &["mp4"]);
                        }
                        "mov" => {
                            dialog = dialog
                                .add_filter("Video MOV", &["mov"])
                                .add_filter("Video MP4", &["mp4"])
                                .add_filter("Video MKV", &["mkv"]);
                        }
                        "webm" => {
                            dialog = dialog
                                .add_filter("Video WebM", &["webm"])
                                .add_filter("Video MP4", &["mp4"])
                                .add_filter("Video MKV", &["mkv"]);
                        }
                        _ => {
                            dialog = dialog
                                .add_filter("Video MP4", &["mp4"])
                                .add_filter("Video MKV", &["mkv"]);
                        }
                    }
                    let current = PathBuf::from(self.output_text.trim());
                    if let (Some(dir), Some(file_name)) = (
                        current.parent().filter(|p| !p.as_os_str().is_empty()),
                        current.file_name(),
                    ) {
                        dialog = dialog
                            .set_directory(dir)
                            .set_file_name(file_name.to_string_lossy().into_owned());
                    } else if let Some(suggested) = self.project.suggested_output_path() {
                        if let (Some(dir), Some(file_name)) = (suggested.parent(), suggested.file_name()) {
                            dialog = dialog
                                .set_directory(dir)
                                .set_file_name(file_name.to_string_lossy().into_owned());
                        }
                    } else {
                        dialog = dialog.set_file_name(format!("resultado.{ext}"));
                    }
                    if let Some(path) = dialog.save_file() {
                        self.output_text = path.display().to_string();
                        self.output_auto = false;
                    }
                }
                let can_export = !export_running
                    && !self.output_text.trim().is_empty()
                    && !self.project.clips.is_empty();
                // Sin clips: botón por defecto de egui (desactivado, como estaba).
                // Con al menos 1 clip: destacado según el tema — gris claro
                // sobre oscuro, y azul primario con texto blanco sobre claro
                // (el mismo azul de la selección de clips) — con escalón más
                // brillante al pasar el mouse en ambos casos.
                let export_btn = if self.project.clips.is_empty() {
                    self.export_btn_hovered = false;
                    egui::Button::new(texts.export)
                } else if self.dark_mode && self.export_btn_hovered {
                    egui::Button::new(
                        egui::RichText::new(texts.export).color(Color32::from_gray(235)),
                    )
                    .fill(Color32::from_rgb(74, 76, 84))
                    .stroke(Stroke::new(1.0_f32, Color32::from_gray(205)))
                } else if self.dark_mode {
                    egui::Button::new(
                        egui::RichText::new(texts.export).color(Color32::from_gray(205)),
                    )
                    .fill(Color32::from_rgb(54, 56, 64))
                    .stroke(Stroke::new(1.0_f32, Color32::from_gray(130)))
                } else if self.export_btn_hovered {
                    egui::Button::new(
                        egui::RichText::new(texts.export).color(Color32::WHITE),
                    )
                    .fill(Color32::from_rgb(52, 108, 188))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(30, 78, 140)))
                } else {
                    egui::Button::new(
                        egui::RichText::new(texts.export).color(Color32::WHITE),
                    )
                    .fill(Color32::from_rgb(36, 90, 160))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(24, 64, 120)))
                };
                let export_resp = ui.add_enabled(can_export, export_btn);
                self.export_btn_hovered = export_resp.hovered();
                if export_resp.clicked() {
                    self.start_export();
                }
            });
            match &self.export_state {
                ExportState::Running {
                    progress, message, ..
                } => {
                    let _ = progress;
                    ui.add(egui::ProgressBar::new(*progress).text(message.as_str()));
                }
                ExportState::Done(msg) => {
                    ui.colored_label(
                        if self.dark_mode {
                            Color32::from_rgb(120, 220, 120)
                        } else {
                            Color32::from_rgb(26, 130, 55)
                        },
                        msg,
                    );
                }
                ExportState::Failed(msg) => {
                    ui.colored_label(
                        if self.dark_mode {
                            Color32::from_rgb(255, 100, 100)
                        } else {
                            Color32::from_rgb(205, 45, 45)
                        },
                        msg,
                    );
                }
                ExportState::Idle => {
                    // Sin aviso fijo: abajo se ve la bitácora de actividad.
                }
            }
            if let DownloadState::Running {
                progress, message, ..
            } = &self.download_state
            {
                ui.add(egui::ProgressBar::new(*progress).text(message.as_str()));
            }
            // Últimos 4 mensajes de actividad (el más reciente es el Estado).
            let log_len = self.log.len();
            for (i, msg) in self.log.iter().enumerate() {
                if i + 1 == log_len {
                    ui.label(format!("{} {msg}", texts.status_prefix));
                } else {
                    ui.label(msg);
                }
            }
        });

        // --- Area central ---
        egui::CentralPanel::default().show(ctx, |ui| {
            if self.confirm_codecs_open {
                ui.disable();
            }
            // Vista previa
            let avail_w = ui.available_width();
            let preview_h = 300.0f32;
            let (rect, _) = ui.allocate_exact_size(Vec2::new(avail_w, preview_h), Sense::hover());
            // Sin clips, el texto «Sin clips: agrega videos...» ES el botón
            // «Agregar clips...»: misma frase, clickeable (fondo al hoverar).
            let mut sin_clips_clicked = false;
            let mut sin_clips_rect: Option<Rect> = None;
            let mut sin_clips_hovered = false;
            if self.project.clips.is_empty() {
                let btn_rect =
                    Rect::from_center_size(rect.center(), Vec2::new(620.0, 48.0));
                let resp = ui.interact(
                    btn_rect,
                    ui.id().with("sin-clips-agregar"),
                    Sense::click(),
                );
                sin_clips_clicked = resp.clicked();
                sin_clips_hovered = resp.hovered();
                sin_clips_rect = Some(btn_rect);
                if resp.hovered() {
                    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                }
            }
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 4.0, Color32::from_rgb(18, 18, 22));
            // Botón «Sin clips» más vistoso dentro de la paleta oscura:
            // gris medio sobre el casi-negro de la preview, borde siempre
            // visible y un escalón más claro al pasar el mouse.
            let sin_clips_text_color = if sin_clips_hovered {
                Color32::from_gray(235)
            } else {
                Color32::from_gray(205)
            };
            if let Some(btn_rect) = sin_clips_rect {
                let (bg, border) = if sin_clips_hovered {
                    (Color32::from_rgb(74, 76, 84), Color32::from_gray(205))
                } else {
                    (Color32::from_rgb(54, 56, 64), Color32::from_gray(130))
                };
                painter.rect_filled(btn_rect, 6.0, bg);
                painter.rect_stroke(btn_rect, 6.0, Stroke::new(1.0_f32, border));
            }
            match &self.preview {
                Some(tex) => {
                    let size = tex.size_vec2();
                    let scale = (rect.width() / size.x).min(rect.height() / size.y).min(1.0f32).max(0.01);
                    let draw_size = size * scale;
                    let img_rect = Rect::from_center_size(rect.center(), draw_size);
                    painter.image(
                        tex.id(),
                        img_rect,
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }
                None => {
                    let msg = if self.project.clips.is_empty() {
                        texts.no_clips_msg
                    } else {
                        texts.no_frame_msg
                    };
                    let msg_color = if self.project.clips.is_empty() {
                        sin_clips_text_color
                    } else {
                        Color32::from_gray(150)
                    };
                    if self.project.clips.is_empty() {
                        // Botón «+ Agrega videos o arrastra.»: el «+» se dibuja
                        // como dos trazos centrados en el centro vertical del
                        // texto (con fuente grande quedaba corrido hacia arriba
                        // por la alineación de línea base del LayoutJob).
                        let galley = ui.ctx().fonts(|fonts| {
                            fonts.layout_no_wrap(
                                msg.to_string(),
                                egui::FontId::proportional(16.0),
                                msg_color,
                            )
                        });
                        let pos = rect.center() - galley.rect.size() / 2.0;
                        painter.galley(pos, galley, msg_color);
                        let plus_center = Pos2::new(pos.x - 17.0, rect.center().y);
                        let half = 10.0;
                        let plus_stroke = Stroke::new(3.0_f32, msg_color);
                        painter.line_segment(
                            [
                                Pos2::new(plus_center.x - half, plus_center.y),
                                Pos2::new(plus_center.x + half, plus_center.y),
                            ],
                            plus_stroke,
                        );
                        painter.line_segment(
                            [
                                Pos2::new(plus_center.x, plus_center.y - half),
                                Pos2::new(plus_center.x, plus_center.y + half),
                            ],
                            plus_stroke,
                        );
                    } else {
                        painter.text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            msg,
                            egui::FontId::proportional(16.0),
                            msg_color,
                        );
                    }
                }
            }
            if sin_clips_clicked {
                self.pick_and_add_files(frame_ref);
            }

            // (Actualización silenciosa: el frame anterior se sigue mostrando
            // hasta que el worker trae el nuevo, sin ningún aviso en pantalla.)

            // Sin transportes ni editores numéricos a la vista (pedido del
            // usuario): el playhead se mueve haciendo click/arrastrando sobre
            // la línea de tiempo de abajo, y los cortes se hacen con los
            // botones Dividir acá / Quitar de la lista de clips. Los atajos
            // I/O y Supr siguen funcionando aunque no tengan botón visible.

            ui.separator();

            // Linea de tiempo
            self.draw_timeline(ui);

            // Duración total de lo que se va a exportar (visible siempre).
            ui.label(format!(
                "{} {}",
                texts.total_time_prefix,
                format_hms_short(self.project.total_duration())
            ));
            // Tamaño estimado del resultado (bitrates x duraciones visibles).
            let include_subs = Path::new(self.output_text.trim())
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .unwrap_or_else(|| self.project.suggested_extension())
                == "mkv";
            let estimated = self.project.estimated_output_bytes(include_subs);
            ui.label(format!(
                "{} ~{}",
                texts.est_size_prefix,
                format_bytes(estimated)
            ));

            ui.separator();

            // Lista de clips
            ui.label(texts.clips_header);
            egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                let mut clicked: Option<usize> = None;
                let mut remove_idx: Option<usize> = None;
                let mut split_idx: Option<usize> = None;
                let mut context_add_idx: Option<usize> = None;
                let mut context_remove_idx: Option<usize> = None;
                for (i, clip) in self.project.clips.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let label = format!(
                            "{}. {}  [{} {}/{} {} -> {}]",
                            i + 1,
                            clip.file_name(),
                            clip.video_codec,
                            clip.width,
                            clip.height,
                            format_hms(clip.in_point),
                            format_hms(clip.out_point)
                        );
                        let row_resp = ui.selectable_label(self.is_selected(i, clip.id), label);
                        if row_resp.clicked() {
                            clicked = Some(i);
                        }
                        // Dividir y Quitar solo en la fila seleccionada:
                        // evita actuar por error sobre un clip distinto al
                        // que se está mirando.
                        if self.selected == Some(i) && self.is_selected(i, clip.id) && ui.button(texts.split_here).clicked() {
                            split_idx = Some(i);
                        }
                        if self.selected == Some(i) && self.is_selected(i, clip.id) && ui.button(texts.remove).clicked() {
                            remove_idx = Some(i);
                        }
                        // Click derecho en la fila: mismo menú que en la
                        // línea de tiempo (Añadir selección solo si este clip
                        // no estaba seleccionado y ya hay una selección).
                        // Las acciones se difieren hasta después del bucle.
                        let clip_id = clip.id;
                        row_resp.context_menu(|ui| {
                            let can_add = !self.is_selected(i, clip_id)
                                && (!self.multi_selected.is_empty() || self.selected.is_some());
                            if can_add {
                                if ui.button(texts.add_selection).clicked() {
                                    context_add_idx = Some(i);
                                    ui.close_menu();
                                }
                                ui.separator();
                            }
                            if ui.button(texts.split_here).clicked() {
                                split_idx = Some(i);
                                ui.close_menu();
                            }
                            if ui.button(texts.remove).clicked() {
                                context_remove_idx = Some(i);
                                ui.close_menu();
                            }
                        });
                    });
                }
                if let Some(i) = clicked {
                    self.select_clip(i, ctrl_held);
                    // Saltar el playhead al inicio visible del clip elegido.
                    let mut acc = 0.0f64;
                    for (j, c) in self.project.clips.iter().enumerate() {
                        if j == i {
                            self.playhead = acc;
                            break;
                        }
                        acc += c.visible_duration();
                    }
                }
                if let Some(i) = split_idx {
                    // Flujo principal: click en la linea de tiempo (deja el
                    // playhead en ese clip) + Dividir acá -> divide ahí.
                    // Si el playhead no está en este clip, divide por la
                    // mitad de su rango visible como respaldo.
                    let playhead_in_this_clip =
                        matches!(self.project.locate(self.playhead), Some((idx, _)) if idx == i);
                    if playhead_in_this_clip {
                        self.split_at_playhead();
                    } else {
                        let before = self.snapshot();
                        let mid = {
                            let c = &self.project.clips[i];
                            (c.in_point + c.out_point) / 2.0
                        };
                        if let Some(new_idx) = self.project.split_clip(i, mid) {
                            self.push_undo(before);
                            self.selected = Some(new_idx);
                            self.set_status(i18n::split_half(self.language));
                        }
                    }
                }
                if let Some(i) = context_add_idx {
                    self.select_clip(i, true);
                }
                if let Some(i) = context_remove_idx {
                    // Como en el Explorador: si el clip ya estaba en la
                    // selección múltiple se borra el conjunto completo; si
                    // no, pasa a ser el único seleccionado y se borra solo él.
                    let already = self
                        .project
                        .clips
                        .get(i)
                        .map(|c| self.is_selected(i, c.id))
                        .unwrap_or(false);
                    if !already {
                        self.select_clip(i, false);
                    }
                    self.remove_selected();
                }
                if let Some(i) = remove_idx {
                    self.selected = Some(i);
                    self.remove_selected();
                }
            });
        });

        // Ventana de confirmación de Códecs Extra (modal): la descarga
        // arranca solo si el usuario toca Aceptar.
        if self.confirm_codecs_open {
            let mut accepted = false;
            let mut cancelled = false;
            egui::Window::new(texts.extra_codex)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.set_width(360.0);
                    ui.label(texts.codecs_confirm_msg);
                    ui.add_space(10.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(texts.accept).clicked() {
                            accepted = true;
                        }
                        if ui.button(texts.cancel).clicked() {
                            cancelled = true;
                        }
                    });
                });
            if accepted {
                self.confirm_codecs_open = false;
                self.start_ffmpeg_download();
            } else if cancelled {
                self.confirm_codecs_open = false;
            }
        }
    }
}

impl EditorApp {
    fn draw_timeline(&mut self, ui: &mut egui::Ui) {
        let texts = self.language.texts();
        // Paleta de la línea de tiempo según tema (la preview queda oscura
        // en ambos: es el canvas del video).
        let (tl_bg, tl_edge, tl_even, tl_odd, tl_text, tl_empty) = if self.dark_mode {
            (
                Color32::from_rgb(30, 30, 36),
                Color32::from_gray(80),
                Color32::from_rgb(52, 52, 60),
                Color32::from_rgb(40, 40, 48),
                Color32::WHITE,
                Color32::from_gray(130),
            )
        } else {
            (
                Color32::from_rgb(214, 217, 222),
                Color32::from_gray(165),
                Color32::from_rgb(198, 202, 208),
                Color32::from_rgb(180, 184, 192),
                Color32::from_rgb(40, 42, 48),
                Color32::from_gray(105),
            )
        };
        let total = self.project.total_duration();
        let height = 58.0f32;
        let width = ui.available_width();
        let (rect, resp) =
            ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 4.0, tl_bg);
        painter.rect_stroke(rect, 4.0, Stroke::new(1.0_f32, tl_edge));

        if total > 0.0 && rect.width() > 0.0 {
            let mut x = rect.left();
            for (i, clip) in self.project.clips.iter().enumerate() {
                let w = (clip.visible_duration() / total) as f32 * rect.width();
                let block = Rect::from_min_size(Pos2::new(x, rect.top() + 4.0), Vec2::new(w, height - 8.0));
                let selected = self.is_selected(i, clip.id);
                let base = if selected {
                    Color32::from_rgb(36, 90, 160)
                } else if i % 2 == 0 {
                    tl_even
                } else {
                    tl_odd
                };
                painter.rect_filled(block, 3.0, base);
                if w > 70.0 {
                    painter.text(
                        Pos2::new(block.left() + 6.0, block.center().y),
                        egui::Align2::LEFT_CENTER,
                        format!("{} ({})", clip.file_name(), format_hms(clip.visible_duration())),
                        egui::FontId::proportional(12.0),
                        if selected { Color32::WHITE } else { tl_text },
                    );
                }
                x += w;
            }
            // Playhead
            let px = rect.left() + (self.playhead / total) as f32 * rect.width();
            painter.line_segment(
                [Pos2::new(px, rect.top()), Pos2::new(px, rect.bottom())],
                Stroke::new(2.0_f32, Color32::from_rgb(255, 70, 60)),
            );
        } else {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                texts.empty_timeline,
                egui::FontId::proportional(13.0),
                tl_empty,
            );
        }

        // Click / arrastre sobre la linea de tiempo: mueve el playhead (la
        // marca roja). El izquierdo además selecciona el clip —con Ctrl
        // suma/quita de la selección múltiple—. El derecho solo mueve la
        // marca y abre el menú abajo: así no destruye la selección previa
        // antes de que el usuario pueda elegir «Añadir selección».
        let primary = resp.clicked() || resp.dragged();
        let secondary =
            resp.secondary_clicked() || resp.dragged_by(egui::PointerButton::Secondary);
        if primary || secondary {
            if total > 0.0 && rect.width() > 0.0 {
                if let Some(pos) = resp.interact_pointer_pos() {
                    let frac = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
                    self.playhead = frac as f64 * total;
                    self.playing = false;
                    if primary {
                        let ctrl_held = ui.ctx().input(|i| i.modifiers.ctrl);
                        if let Some((idx, _)) = self.project.locate(self.playhead) {
                            self.select_clip(idx, ctrl_held);
                        }
                    }
                }
            }
        }

        // Menu contextual del click derecho: mismas acciones que la lista,
        // aplicadas al clip bajo el playhead recién marcado. Si ese clip no
        // está seleccionado y ya hay una selección, aparece además
        // «Añadir selección» (equivale al Ctrl+click: suma ese clip y
        // conserva los demás).
        resp.context_menu(|ui| {
            let target = self
                .project
                .locate(self.playhead)
                .map(|(idx, _)| (idx, self.project.clips[idx].id));
            if let Some((idx, id)) = target {
                let can_add = !self.is_selected(idx, id)
                    && (!self.multi_selected.is_empty() || self.selected.is_some());
                if can_add {
                    if ui.button(texts.add_selection).clicked() {
                        self.select_clip(idx, true);
                        ui.close_menu();
                    }
                    ui.separator();
                }
            }
            if ui.button(texts.split_here).clicked() {
                self.split_at_playhead();
                ui.close_menu();
            }
            if ui.button(texts.remove).clicked() {
                // Como en el Explorador: si el click derecho cae en un clip
                // ya seleccionado, se respeta la selección múltiple; si cae
                // en uno nuevo, pasa a ser el único seleccionado.
                if let Some((idx, _)) = self.project.locate(self.playhead) {
                    let already = self.project.clips.get(idx).map(|c| self.is_selected(idx, c.id)).unwrap_or(false);
                    if !already {
                        self.select_clip(idx, false);
                    }
                }
                self.remove_selected();
                ui.close_menu();
            }
        });
    }
}

/// Aplica la regla de selección: sin Ctrl se limpia el conjunto; con Ctrl,
/// si el conjunto está vacío se lo siembra con el primario previo (para que
/// no se pierda al sumar el segundo clip) y luego se alterna el clickeado.
fn apply_selection(multi: &mut HashSet<u64>, prev_primary: Option<u64>, clicked: u64, toggle: bool) {
    if !toggle {
        multi.clear();
        return;
    }
    if multi.is_empty() {
        if let Some(pid) = prev_primary {
            multi.insert(pid);
        }
    }
    toggle_id(multi, clicked);
}

/// Suma un id a la selección múltiple, o lo quita si ya estaba.
fn toggle_id(set: &mut HashSet<u64>, id: u64) {
    if !set.remove(&id) {
        set.insert(id);
    }
}

/// Agrega un mensaje a la bitácora visible: conserva solo los últimos 4
/// y no repite el mismo mensaje dos veces seguidas.
fn push_log(log: &mut VecDeque<String>, msg: String) {
    if log.back().map(|s| s.as_str()) == Some(msg.as_str()) {
        return;
    }
    log.push_back(msg);
    while log.len() > 4 {
        log.pop_front();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seleccion_multiple_click_y_ctrl_click() {
        let mut multi: HashSet<u64> = HashSet::new();
        // Click simple en el clip 10: selección simple (conjunto vacío).
        apply_selection(&mut multi, None, 10, false);
        assert!(multi.is_empty());
        // Ctrl+click en el 20: quedan ambos marcados.
        apply_selection(&mut multi, Some(10), 20, true);
        assert_eq!(multi, HashSet::from([10, 20]));
        // Ctrl+click en el 30: se suma.
        apply_selection(&mut multi, Some(20), 30, true);
        assert_eq!(multi, HashSet::from([10, 20, 30]));
        // Ctrl+click otra vez en el 20: se lo quita del conjunto.
        apply_selection(&mut multi, Some(20), 20, true);
        assert_eq!(multi, HashSet::from([10, 30]));
    }

    #[test]
    fn toggle_agrega_y_quita_ids() {
        let mut set: HashSet<u64> = HashSet::new();
        toggle_id(&mut set, 1);
        toggle_id(&mut set, 3);
        assert!(set.contains(&1) && set.contains(&3));
        toggle_id(&mut set, 1);
        assert!(!set.contains(&1) && set.contains(&3));
    }

    #[test]
    fn bitacora_conserva_solo_ultimos_4() {
        let mut log: VecDeque<String> = VecDeque::new();
        for i in 0..6 {
            push_log(&mut log, format!("m{i}"));
        }
        assert_eq!(log.len(), 4);
        assert_eq!(log.front().unwrap(), "m2");
        assert_eq!(log.back().unwrap(), "m5");
    }

    #[test]
    fn pila_deshacer_tiene_tope_50() {
        let mut stack: Vec<u32> = Vec::new();
        for i in 0..80 {
            push_capped(&mut stack, i);
        }
        assert_eq!(stack.len(), 50);
        assert_eq!(stack[0], 30);
        assert_eq!(stack[49], 79);
    }

    #[test]
    fn bitacora_no_repite_consecutivos() {
        let mut log: VecDeque<String> = VecDeque::new();
        push_log(&mut log, "hola".into());
        push_log(&mut log, "hola".into());
        push_log(&mut log, "chau".into());
        push_log(&mut log, "hola".into());
        assert_eq!(log.len(), 3);
    }
}
