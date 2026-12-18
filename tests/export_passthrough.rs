//! Prueba de integracion del pipeline passthrough con ffmpeg real.
//! Si ffmpeg/ffprobe no estan en el PATH, el test se salta (no falla).
use rustyclipper::export::export_passthrough;
use rustyclipper::probe::{ffmpeg_available, ffprobe_available, probe};
use rustyclipper::project::Project;
use std::path::{Path, PathBuf};
use std::process::Command;

fn ffmpeg_ok() -> bool {
    ffmpeg_available() && ffprobe_available()
}

fn run(args: &[&str]) {
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(args)
        .status()
        .expect("ejecutar ffmpeg");
    assert!(status.success(), "ffmpeg fallo con {args:?}");
}

/// Genera un video corto con patron de test + tono, estilo `lavfi`.
fn make_video(dest: &Path, freq: u32) {
    run(&[
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=320x240:rate=30:duration=6",
        "-f",
        "lavfi",
        "-i",
        &format!("sine=frequency={freq}:duration=6"),
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "-g",
        "30",
        "-c:a",
        "aac",
        "-shortest",
        &dest.display().to_string(),
    ]);
}

#[test]
fn exporta_dos_cortes_concatenados_sin_reencodear() {
    if !ffmpeg_ok() {
        eprintln!("ffmpeg/ffprobe no estan en el PATH: test de integracion omitido");
        return;
    }
    let dir = std::env::temp_dir().join(format!("rustyclipper-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let a = dir.join("a.mp4");
    let b = dir.join("b.mp4");
    make_video(&a, 440);
    make_video(&b, 880);

    // Proyecto: corte 1 de A (1s..4s) + corte 2 de B (2s..5s) = ~6s esperados.
    let mut project = Project::new();
    let ia = probe(&a).unwrap();
    let ib = probe(&b).unwrap();
    project.add_clip_with_probe(a.clone(), &ia);
    project.add_clip_with_probe(b.clone(), &ib);
    project.clips[0].in_point = 1.0;
    project.clips[0].out_point = 4.0;
    project.clips[1].in_point = 2.0;
    project.clips[1].out_point = 5.0;

    let out = dir.join("salida.mp4");
    let report = export_passthrough(&project, &out, |_, _| {}).expect("export passthrough");
    assert_eq!(report.segments, 2);
    assert!(out.exists());

    let info = probe(&out).unwrap();
    // Passthrough: el inicio se ajusta al keyframe anterior, asi que la
    // duracion puede desviarse algo respecto de los 6s pedidos.
    assert!(
        (5.0..=7.2).contains(&info.duration),
        "duracion inesperada tras concat passthrough: {}s",
        info.duration
    );
    assert_eq!(info.video_codec, "h264");
    assert_eq!(info.width, 320);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn exporta_un_solo_corte_directo() {
    if !ffmpeg_ok() {
        eprintln!("ffmpeg/ffprobe no estan en el PATH: test de integracion omitido");
        return;
    }
    let dir = std::env::temp_dir().join(format!("rustyclipper-test1-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let a = dir.join("solo.mp4");
    make_video(&a, 330);

    let mut project = Project::new();
    let info = probe(&a).unwrap();
    project.add_clip_with_probe(a.clone(), &info);
    project.clips[0].in_point = 1.0;
    project.clips[0].out_point = 3.5;

    let out: PathBuf = dir.join("corte.mp4");
    export_passthrough(&project, &out, |_, _| {}).expect("export de un corte");
    let info = probe(&out).unwrap();
    assert!(
        (1.8..=3.4).contains(&info.duration),
        "duracion inesperada del corte unico: {}s",
        info.duration
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Regresión: un MKV de anime con subtítulos ASS no debe romper la exportación
/// a MP4 ("Could not find tag for codec ass ... in container"). A MP4 se
/// omiten los subs; a MKV se conservan junto con la fuente adjunta (sin la
/// fuente el ASS se renderiza con otra tipografía y se ve distinto).
#[test]
fn mkv_con_ass_a_mp4_omite_y_a_mkv_conserva_subtitulos() {
    if !ffmpeg_ok() {
        eprintln!("ffmpeg/ffprobe no estan en el PATH: test omitido");
        return;
    }
    let dir = std::env::temp_dir().join(format!("rustyclipper-testass-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();

    // Fuente del sistema para adjuntar al MKV de prueba (como Roboto-Medium
    // en los MKV de anime reales).
    let windir = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:/Windows"));
    let font = windir.join("Fonts/arial.ttf");
    if !font.exists() {
        eprintln!("arial.ttf no encontrado: test omitido");
        return;
    }

    let subs = dir.join("subs.ass");
    std::fs::write(
        &subs,
        "[Script Info]\nScriptType: v4.00+\nPlayResX: 384\nPlayResY: 288\n\
         [V4+ Styles]\n\
         Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
         Style: Default,Arial,20,&Hffffff,&Hffffff,&H0,&H0,0,0,0,0,100,100,0,0,1,2,0,2,10,10,10,1\n\
         [Events]\n\
         Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n\
         Dialogue: 0,0:00:00.00,0:00:09.00,Default,,0,0,0,,Hola mundo\n",
    )
    .unwrap();

    let src = dir.join("conass.mkv");
    run(&[
        "-f",
        "lavfi",
        "-i",
        "testsrc2=size=320x240:rate=30:duration=6",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:duration=6",
        "-i",
        &subs.display().to_string(),
        "-map",
        "0:v",
        "-map",
        "1:a",
        "-map",
        "2:s",
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "-g",
        "30",
        "-c:a",
        "aac",
        "-c:s",
        "ass",
        "-attach",
        &font.display().to_string(),
        "-metadata:s:t:0",
        "mimetype=application/x-truetype-font",
        "-shortest",
        &src.display().to_string(),
    ]);

    let src_info = probe(&src).unwrap();
    assert_eq!(src_info.subtitle_codecs, vec!["ass".to_string()]);
    assert_eq!(src_info.attachment_names.len(), 1);
    assert!(src_info.attachment_names[0].ends_with("arial.ttf"));

    // Dos cortes del mismo archivo: ejercita el concat con adjuntos.
    let mut project = Project::new();
    project.add_clip_with_probe(src.clone(), &src_info);
    project.add_clip_with_probe(src.clone(), &src_info);
    project.clips[0].in_point = 1.0;
    project.clips[0].out_point = 3.0;
    project.clips[1].in_point = 3.5;
    project.clips[1].out_point = 5.5;

    // A MP4: no debe fallar, y los subtítulos se omiten.
    let out_mp4 = dir.join("sin_subs.mp4");
    export_passthrough(&project, &out_mp4, |_, _| {}).expect("export a MP4 omitiendo ASS");
    let info_mp4 = probe(&out_mp4).unwrap();
    assert!(
        info_mp4.subtitle_codecs.is_empty(),
        "MP4 no deberia tener subtitulos: {:?}",
        info_mp4.subtitle_codecs
    );
    assert!(info_mp4.attachment_names.is_empty());

    // A MKV: se conservan subtítulos Y la fuente adjunta (una sola copia
    // pese a que el concat une dos segmentos que la traían).
    let out_mkv = dir.join("con_subs.mkv");
    export_passthrough(&project, &out_mkv, |_, _| {}).expect("export a MKV conservando ASS");
    let info_mkv = probe(&out_mkv).unwrap();
    assert_eq!(info_mkv.subtitle_codecs, vec!["ass".to_string()]);
    assert_eq!(
        info_mkv.attachment_names.len(),
        1,
        "la fuente adjunta debe preservarse (una sola copia) para que el ASS se vea igual: {:?}",
        info_mkv.attachment_names
    );
    assert!(info_mkv.attachment_names[0].ends_with("arial.ttf"));

    let _ = std::fs::remove_dir_all(&dir);
}
