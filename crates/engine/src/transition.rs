//! Cálculo de cómo se encadenan dos canciones: cuándo empieza la siguiente y cómo suben y bajan
//! los volúmenes. Todo en fotogramas del programa; la canción A empieza en 0.

use std::f32::consts::FRAC_PI_2;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Plan {
    /// B empieza `offset_bars` compases después del final de A (negativo: antes, y A se corta en seco).
    Cut { offset_bars: f64 },
    /// B empieza `bars` compases antes del final de A; mientras tanto A baja y B sube.
    Crossfade { bars: f64 },
    /// A baja a cero durante los últimos `secs` segundos y B empieza al terminar A.
    Fade { secs: f64 },
    /// B empieza al terminar A (el puente de tempo ya está dentro del audio de A).
    Bridge,
    /// B empieza al terminar A, pero la reproducción se detiene y espera a «play».
    Pause,
    /// B empieza `bars` compases antes del final de A, sin tocar volúmenes: A deja sonar su cola.
    Tail { bars: f64 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    /// Fotograma en el que empieza B.
    pub b_start: u64,
    /// Volumen de A y de B a lo largo del programa (vacío = 1).
    pub a_env: Vec<(u64, f32)>,
    pub b_env: Vec<(u64, f32)>,
    /// Si la reproducción debe pararse al llegar a `b_start`.
    pub stop: bool,
}

/// Fundido cruzado de potencia constante, aproximado con tramos rectos.
fn equal_power(from: u64, to: u64, rising: bool) -> Vec<(u64, f32)> {
    const N: u64 = 12;
    (0..=N)
        .map(|k| {
            let x = k as f32 / N as f32;
            let g = if rising { (x * FRAC_PI_2).sin() } else { (x * FRAC_PI_2).cos() };
            (from + (to - from) * k / N, g)
        })
        .collect()
}

/// Un golpe de volumen rápido para cortar sin chasquido.
const CUT_FADE_SECS: f64 = 0.016;

/// `a_total`: duración de A en fotogramas; `bar_frames`: duración de un compás de A en su final.
pub fn layout(a_total: u64, bar_frames: u64, rate: u32, plan: Plan) -> Layout {
    let bar = bar_frames as f64;
    let mut l = Layout { b_start: a_total, a_env: vec![], b_env: vec![], stop: false };
    match plan {
        Plan::Cut { offset_bars } => {
            let start = (a_total as f64 + offset_bars * bar).round().max(0.0) as u64;
            l.b_start = start;
            if start < a_total {
                let f = (CUT_FADE_SECS * rate as f64) as u64;
                l.a_env = vec![(start, 1.0), (start + f.max(1), 0.0)];
            }
        }
        Plan::Crossfade { bars } => {
            let ov = ((bars.max(0.0) * bar).round() as u64).min(a_total);
            l.b_start = a_total - ov;
            if ov > 0 {
                l.a_env = equal_power(l.b_start, a_total, false);
                l.b_env = equal_power(l.b_start, a_total, true);
            }
        }
        Plan::Fade { secs } => {
            let f = ((secs.max(0.0) * rate as f64).round() as u64).min(a_total);
            if f > 0 {
                l.a_env = vec![(a_total - f, 1.0), (a_total, 0.0)];
            }
        }
        Plan::Bridge => {}
        Plan::Pause => l.stop = true,
        Plan::Tail { bars } => {
            let ov = ((bars.max(0.0) * bar).round() as u64).min(a_total);
            l.b_start = a_total - ov;
        }
    }
    l
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: u32 = 48_000;
    const BAR: u64 = 96_000; // 2 s

    #[test]
    fn corte_en_seco_antes_y_con_hueco_despues() {
        let total = 960_000;
        let l = layout(total, BAR, SR, Plan::Cut { offset_bars: -2.0 });
        assert_eq!(l.b_start, total - 2 * BAR);
        assert_eq!(l.a_env.first().unwrap(), &(l.b_start, 1.0));
        assert_eq!(l.a_env.last().unwrap().1, 0.0);
        assert!(l.a_env.last().unwrap().0 - l.b_start <= SR as u64 / 50);
        let l = layout(total, BAR, SR, Plan::Cut { offset_bars: 1.0 });
        assert_eq!(l.b_start, total + BAR);
        assert!(l.a_env.is_empty());
        let l = layout(total, BAR, SR, Plan::Cut { offset_bars: 0.0 });
        assert_eq!(l.b_start, total);
        // Nunca antes del principio.
        let l = layout(BAR, BAR, SR, Plan::Cut { offset_bars: -5.0 });
        assert_eq!(l.b_start, 0);
    }

    #[test]
    fn fundido_cruzado_de_potencia_constante() {
        let total = 960_000;
        let l = layout(total, BAR, SR, Plan::Crossfade { bars: 2.0 });
        assert_eq!(l.b_start, total - 2 * BAR);
        assert_eq!(l.a_env.first().unwrap(), &(l.b_start, 1.0));
        assert_eq!(l.a_env.last().unwrap().0, total);
        assert_eq!(l.b_env.first().unwrap().1, 0.0);
        assert!((l.b_env.last().unwrap().1 - 1.0).abs() < 1e-6);
        for (a, b) in l.a_env.iter().zip(l.b_env.iter()) {
            assert!((a.1 * a.1 + b.1 * b.1 - 1.0).abs() < 1e-4, "potencia no constante");
        }
        // Un solape más largo que la canción se recorta.
        let l = layout(BAR, BAR, SR, Plan::Crossfade { bars: 9.0 });
        assert_eq!(l.b_start, 0);
    }

    #[test]
    fn fundido_de_salida_puente_pausa_y_cola() {
        let total = 960_000;
        let l = layout(total, BAR, SR, Plan::Fade { secs: 4.0 });
        assert_eq!(l.b_start, total);
        assert_eq!(l.a_env, vec![(total - 4 * SR as u64, 1.0), (total, 0.0)]);
        assert_eq!(layout(total, BAR, SR, Plan::Bridge).b_start, total);
        let p = layout(total, BAR, SR, Plan::Pause);
        assert!(p.stop && p.b_start == total);
        let t = layout(total, BAR, SR, Plan::Tail { bars: 1.0 });
        assert_eq!(t.b_start, total - BAR);
        assert!(t.a_env.is_empty() && t.b_env.is_empty() && !t.stop);
    }
}
