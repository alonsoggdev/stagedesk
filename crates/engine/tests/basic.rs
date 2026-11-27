use stagedeck_engine::{testgen, wav, Track};

fn temp_dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("stagedeck-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

#[test]
fn stems_generados_se_cargan_con_formato_y_duracion_correctos() {
    let dir = temp_dir("stems");
    let names = testgen::generate(&dir, 120.0, 2.0, 48_000).unwrap();
    assert_eq!(names.len(), 5);

    let kick = wav::load(&dir.join("1-bombo.wav")).unwrap();
    assert_eq!((kick.sample_rate, kick.channels), (48_000, 1));
    assert_eq!(kick.data.len(), 96_000);
    assert!(kick.data.iter().any(|s| s.abs() > 0.3), "el bombo no puede estar en silencio");
    assert!(kick.data.iter().all(|s| s.abs() <= 1.0));

    let synth = wav::load(&dir.join("4-sintes.wav")).unwrap();
    assert_eq!(synth.channels, 2);
    assert_eq!(synth.data.len(), 192_000);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pista_conoce_su_duracion_y_su_canal_de_salida_mas_alto() {
    let t = Track::new("a", 48_000, 2, vec![0.0; 2000], &[3, 4], 1.0);
    assert_eq!(t.frames(), 1000);
    assert_eq!(t.max_out(), 4);
    let mono_a_dos = Track::new("b", 48_000, 1, vec![0.0; 10], &[0, 1], 1.0);
    assert_eq!(mono_a_dos.max_out(), 1);
}

#[test]
fn wav_inexistente_da_un_error_claro() {
    let e = wav::load(std::path::Path::new("no-existe.wav")).err().unwrap();
    assert!(e.to_string().contains("no-existe.wav"));
}
