//! Estirado de audio (cambia la duración sin cambiar el tono) siguiendo un mapa de tiempos.
//! Se calcula antes de tocar, nunca en el hilo de audio.

use signalsmith::Stretch;

/// Posición en el audio original (segundos) para un instante de salida, interpolando los nudos
/// `(segundos de salida, segundos del original)`; fuera de rango se extrapola con la pendiente vecina.
fn src_at(knots: &[(f64, f64)], out_s: f64) -> f64 {
    let n = knots.len();
    if n == 0 {
        return out_s;
    }
    if n == 1 {
        return knots[0].1 + (out_s - knots[0].0);
    }
    let i = knots.partition_point(|k| k.0 <= out_s).clamp(1, n - 1);
    let (o0, s0) = knots[i - 1];
    let (o1, s1) = knots[i];
    if (o1 - o0).abs() < 1e-12 {
        return s0;
    }
    s0 + (s1 - s0) * (out_s - o0) / (o1 - o0)
}

/// Estira `src` (entrelazado) para que el instante `knots[i].1` del original suene en `knots[i].0`.
/// La duración del resultado es la del último nudo de salida.
pub fn render_warped(src: &[f32], channels: usize, rate: u32, knots: &[(f64, f64)]) -> Vec<f32> {
    let ch = channels.max(1);
    let Some(&(last_out, _)) = knots.last() else { return src.to_vec() };
    let sr = rate as f64;
    let out_len = (last_out * sr).round().max(0.0) as usize;
    if out_len == 0 {
        return Vec::new();
    }
    let src_frames = src.len() / ch;
    let mut st = Stretch::new(ch, rate);
    let l_in = st.input_latency();
    let l_out = st.output_latency();
    let total = out_len + l_out;
    let mut out = vec![0f32; total * ch];

    let fill = |from: i64, to: i64, buf: &mut Vec<f32>| {
        buf.clear();
        for f in from..to {
            if f >= 0 && (f as usize) < src_frames {
                let b = f as usize * ch;
                buf.extend_from_slice(&src[b..b + ch]);
            } else {
                buf.extend(std::iter::repeat(0.0).take(ch));
            }
        }
    };

    let mut buf: Vec<f32> = Vec::new();
    // Precalentamiento con el principio del audio.
    let rate0 = {
        let a = src_at(knots, 0.0);
        let b = src_at(knots, 1024.0 / sr);
        ((b - a) * sr / 1024.0).max(0.05)
    };
    fill(0, l_in as i64, &mut buf);
    st.seek(&buf, rate0);

    const N: usize = 1024;
    let s_frames = |m: usize| -> i64 { (src_at(knots, m as f64 / sr) * sr).round() as i64 };
    let mut prev = l_in as i64;
    let mut m0 = 0usize;
    while m0 < total {
        let m1 = (m0 + N).min(total);
        let next = l_in as i64 + s_frames(m1);
        let next = next.max(prev);
        fill(prev, next, &mut buf);
        st.process(&buf, &mut out[m0 * ch..m1 * ch]);
        prev = next;
        m0 = m1;
    }

    // Igual que `exact()` de Signalsmith: pliega el principio y compensa la latencia de salida.
    let k = l_out.min(total - l_out);
    for i in 0..k {
        for c in 0..ch {
            let sub = out[(l_out - 1 - i) * ch + c];
            out[(i + l_out) * ch + c] -= sub;
        }
    }
    out.drain(..l_out * ch);
    out.truncate(out_len * ch);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: u32 = 48_000;

    fn impulses(len: usize, at: &[usize]) -> Vec<f32> {
        let mut v = vec![0f32; len];
        for &a in at {
            // Un "clic" corto, para que el estirador lo trate como un transitorio.
            for k in 0..24 {
                if a + k < len {
                    v[a + k] = (1.0 - k as f32 / 24.0) * if k % 2 == 0 { 1.0 } else { -1.0 };
                }
            }
        }
        v
    }

    fn peak_near(x: &[f32], center: usize, radius: usize) -> usize {
        let a = center.saturating_sub(radius);
        let b = (center + radius).min(x.len());
        (a..b).max_by(|&i, &j| x[i].abs().total_cmp(&x[j].abs())).unwrap()
    }

    #[test]
    fn sin_estirar_la_posicion_se_conserva() {
        let at = [48_000, 96_000, 144_000];
        let src = impulses(240_000, &at);
        let knots = [(0.0, 0.0), (5.0, 5.0)];
        let out = render_warped(&src, 1, SR, &knots);
        assert_eq!(out.len(), 240_000);
        for a in at {
            let p = peak_near(&out, a, 2000);
            assert!((p as i64 - a as i64).abs() <= 48, "esperado {a}, hallado {p}");
        }
    }

    #[test]
    fn el_doble_de_largo_pone_cada_golpe_al_doble_de_tiempo() {
        let at = [24_000, 72_000, 120_000];
        let src = impulses(144_000, &at);
        let knots = [(0.0, 0.0), (6.0, 3.0)]; // la salida dura el doble
        let out = render_warped(&src, 1, SR, &knots);
        assert_eq!(out.len(), 288_000);
        for a in at {
            let want = a * 2;
            let p = peak_near(&out, want, 3000);
            assert!((p as i64 - want as i64).abs() <= 96, "esperado {want}, hallado {p}");
        }
    }

    #[test]
    fn cambio_de_tempo_a_mitad_alinea_los_golpes_de_ambos_tramos() {
        // Golpes cada 0,5 s (120 bpm). A partir del tiempo 8 se toca a 60 bpm: golpes cada 1 s.
        let at: Vec<usize> = (0..16).map(|k| 24_000 * k + 1000).collect();
        let src = impulses(24_000 * 17, &at);
        let m = stagedeck_test_map();
        let out = render_warped(&src, 1, SR, &m);
        for k in 0..at.len() {
            let beat = k as f64 + 1000.0 / 24_000.0;
            let t = if beat <= 8.0 { beat * 0.5 } else { 4.0 + (beat - 8.0) * 1.0 };
            let want = (t * SR as f64) as usize;
            let p = peak_near(&out, want, 4000);
            assert!((p as i64 - want as i64).abs() <= 240, "golpe {k}: esperado {want}, hallado {p}");
        }
    }

    fn stagedeck_test_map() -> Vec<(f64, f64)> {
        // Nudos equivalentes a 120 bpm hasta el tiempo 8 y 60 bpm después.
        let mut k = vec![];
        for b in 0..=34 {
            let beat = b as f64 * 0.5;
            let out = if beat <= 8.0 { beat * 0.5 } else { 4.0 + (beat - 8.0) };
            k.push((out, beat * 0.5));
        }
        k
    }

    #[test]
    fn un_tono_estirado_conserva_nivel_y_frecuencia() {
        let n = 96_000;
        let src: Vec<f32> = (0..n).map(|i| (std::f32::consts::TAU * 440.0 * i as f32 / SR as f32).sin() * 0.5).collect();
        let knots = [(0.0, 0.0), (2.5, 2.0)]; // 25 % más largo
        let out = render_warped(&src, 1, SR, &knots);
        assert_eq!(out.len(), 120_000);
        let mid = &out[30_000..90_000];
        let rms = (mid.iter().map(|s| s * s).sum::<f32>() / mid.len() as f32).sqrt();
        assert!((rms - 0.5 / 2f32.sqrt()).abs() < 0.05, "rms {rms}");
        let mut crossings = 0;
        for w in mid.windows(2) {
            if w[0] <= 0.0 && w[1] > 0.0 {
                crossings += 1;
            }
        }
        let hz = crossings as f32 / (mid.len() as f32 / SR as f32);
        assert!((hz - 440.0).abs() < 8.0, "frecuencia {hz}");
    }

    #[test]
    #[ignore]
    fn rendimiento_cuatro_minutos_estereo() {
        let n = 240 * SR as usize;
        let src: Vec<f32> = (0..n * 2).map(|i| ((i / 2) as f32 * 0.01).sin() * 0.3).collect();
        let t = std::time::Instant::now();
        let out = render_warped(&src, 2, SR, &[(0.0, 0.0), (264.0, 240.0)]);
        println!("4 min estéreo estirados en {:?} ({} fotogramas)", t.elapsed(), out.len() / 2);
    }

    #[test]
    fn estereo_y_longitudes_raras_no_rompen() {
        let src = vec![0.1f32; 2 * 777];
        let out = render_warped(&src, 2, SR, &[(0.0, 0.0), (0.05, 777.0 / SR as f64)]);
        assert_eq!(out.len() % 2, 0);
        let out = render_warped(&[], 2, SR, &[(0.0, 0.0), (0.01, 0.01)]);
        assert_eq!(out.len(), 960);
    }
}
