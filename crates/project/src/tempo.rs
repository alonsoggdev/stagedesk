//! Mapa de tempo: convierte entre compases/tiempos (la rejilla de la grabación original)
//! y segundos de reproducción, con cambios bruscos y rampas lineales de tempo.

use serde::{Deserialize, Serialize};
use std::hash::{Hash, Hasher};

pub const MIN_BPM: f64 = 20.0;
pub const MAX_BPM: f64 = 300.0;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct TempoPoint {
    /// Posición en tiempos (negras) desde el inicio de la canción.
    pub beat: f64,
    pub bpm: f64,
    /// Si es `true`, el tempo cambia linealmente desde el punto anterior hasta este.
    /// Si no, cambia de golpe al llegar a `beat`.
    #[serde(default)]
    pub ramp: bool,
}

#[derive(Clone, Debug)]
struct Seg {
    beat: f64,
    time: f64,
    v0: f64,
    /// Tempo al final del tramo (si es rampa, distinto de v0); el último tramo no tiene final.
    v1: f64,
    len: f64,
}

#[derive(Clone, Debug)]
pub struct TempoMap {
    bpm0: f64,
    segs: Vec<Seg>,
    points: Vec<TempoPoint>,
    /// Segundos de silencio antes del tiempo 0.
    lead: f64,
}

fn clamp_bpm(b: f64) -> f64 {
    if b.is_finite() {
        b.clamp(MIN_BPM, MAX_BPM)
    } else {
        120.0
    }
}

impl TempoMap {
    /// `bpm0`: tempo con el que se grabaron los stems (y tempo inicial si no hay punto en el compás 1).
    pub fn new(bpm0: f64, points: &[TempoPoint]) -> Self {
        let bpm0 = clamp_bpm(bpm0);
        let mut pts: Vec<TempoPoint> = points
            .iter()
            .filter(|p| p.beat.is_finite())
            .map(|p| TempoPoint { beat: p.beat.max(0.0), bpm: clamp_bpm(p.bpm), ramp: p.ramp })
            .collect();
        pts.sort_by(|a, b| a.beat.total_cmp(&b.beat));
        // Un punto en el tiempo 0 fija el tempo inicial.
        let mut start = bpm0;
        while pts.first().map(|p| p.beat <= 1e-9).unwrap_or(false) {
            start = pts.remove(0).bpm;
        }
        let mut segs = Vec::with_capacity(pts.len() + 1);
        let mut cur_beat = 0.0;
        let mut cur_time = 0.0;
        let mut cur_v = start;
        for p in &pts {
            let len = p.beat - cur_beat;
            if len <= 1e-12 {
                // Dos puntos en el mismo tiempo: gana el último.
                cur_v = p.bpm;
                continue;
            }
            let (v1, dur) = if p.ramp && (p.bpm - cur_v).abs() > 1e-9 {
                (p.bpm, 60.0 * len * (p.bpm / cur_v).ln() / (p.bpm - cur_v))
            } else {
                (cur_v, 60.0 * len / cur_v)
            };
            segs.push(Seg { beat: cur_beat, time: cur_time, v0: cur_v, v1, len });
            cur_beat = p.beat;
            cur_time += dur;
            cur_v = p.bpm;
        }
        segs.push(Seg { beat: cur_beat, time: cur_time, v0: cur_v, v1: cur_v, len: f64::INFINITY });
        Self { bpm0, segs, points: pts, lead: 0.0 }
    }

    /// Deja `bars` compases de silencio antes de la canción, al tempo inicial.
    pub fn with_lead(mut self, bars: u32, beats_per_bar: u32) -> Self {
        self.lead = bars as f64 * beats_per_bar.max(1) as f64 * 60.0 / self.segs[0].v0;
        self
    }

    pub fn lead(&self) -> f64 {
        self.lead
    }

    pub fn bpm0(&self) -> f64 {
        self.bpm0
    }

    /// Segundos de reproducción en los que suena el tiempo `beat`.
    pub fn time_at_beat(&self, beat: f64) -> f64 {
        let beat = beat.max(0.0);
        let i = self.segs.partition_point(|s| s.beat <= beat).saturating_sub(1);
        let s = &self.segs[i];
        let d = beat - s.beat;
        self.lead
            + if (s.v1 - s.v0).abs() > 1e-9 && s.len.is_finite() {
                let v = s.v0 + (s.v1 - s.v0) * d / s.len;
                s.time + 60.0 * s.len / (s.v1 - s.v0) * (v / s.v0).ln()
            } else {
                s.time + 60.0 * d / s.v0
            }
    }

    /// Inversa de `time_at_beat`.
    pub fn beat_at_time(&self, secs: f64) -> f64 {
        let secs = (secs - self.lead).max(0.0);
        let i = self.segs.partition_point(|s| s.time <= secs).saturating_sub(1);
        let s = &self.segs[i];
        let dt = secs - s.time;
        if (s.v1 - s.v0).abs() > 1e-9 && s.len.is_finite() {
            let k = dt * (s.v1 - s.v0) / (60.0 * s.len);
            let v = s.v0 * k.exp();
            s.beat + (v - s.v0) * s.len / (s.v1 - s.v0)
        } else {
            s.beat + dt * s.v0 / 60.0
        }
    }

    pub fn bpm_at_beat(&self, beat: f64) -> f64 {
        let beat = beat.max(0.0);
        let i = self.segs.partition_point(|s| s.beat <= beat).saturating_sub(1);
        let s = &self.segs[i];
        if (s.v1 - s.v0).abs() > 1e-9 && s.len.is_finite() {
            s.v0 + (s.v1 - s.v0) * (beat - s.beat) / s.len
        } else {
            s.v0
        }
    }

    /// ¿Suena exactamente al tempo original? Entonces no hace falta estirar.
    pub fn is_identity(&self) -> bool {
        self.segs.iter().all(|s| (s.v0 - self.bpm0).abs() < 1e-9 && (s.v1 - self.bpm0).abs() < 1e-9)
    }

    /// Huella para saber si un audio estirado sigue siendo válido.
    pub fn fingerprint(&self) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.bpm0.to_bits().hash(&mut h);
        for p in &self.points {
            p.beat.to_bits().hash(&mut h);
            p.bpm.to_bits().hash(&mut h);
            p.ramp.hash(&mut h);
        }
        h.finish()
    }

    /// Pares (segundos de salida, segundos del audio original) cada `step` tiempos hasta `total_beats`.
    /// Entre pares se interpola linealmente.
    pub fn warp_knots(&self, total_beats: f64, step: f64) -> Vec<(f64, f64)> {
        let step = step.max(1.0 / 64.0);
        let n = (total_beats / step).ceil() as usize + 1;
        (0..=n)
            .map(|k| {
                let b = k as f64 * step;
                (self.time_at_beat(b), b * 60.0 / self.bpm0)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pt(beat: f64, bpm: f64, ramp: bool) -> TempoPoint {
        TempoPoint { beat, bpm, ramp }
    }

    #[test]
    fn tempo_constante() {
        let m = TempoMap::new(120.0, &[]);
        assert!(m.is_identity());
        assert!((m.time_at_beat(8.0) - 4.0).abs() < 1e-12);
        assert!((m.beat_at_time(4.0) - 8.0).abs() < 1e-12);
    }

    #[test]
    fn cambio_brusco() {
        let m = TempoMap::new(120.0, &[pt(8.0, 60.0, false)]);
        assert!(!m.is_identity());
        assert!((m.time_at_beat(8.0) - 4.0).abs() < 1e-9);
        assert!((m.time_at_beat(10.0) - 6.0).abs() < 1e-9); // 2 tiempos a 60 bpm = 2 s
        assert!((m.bpm_at_beat(7.99) - 120.0).abs() < 1e-9);
        assert!((m.bpm_at_beat(8.0) - 60.0).abs() < 1e-9);
    }

    #[test]
    fn rampa_lineal_y_su_inversa() {
        let m = TempoMap::new(100.0, &[pt(16.0, 140.0, true)]);
        // Duración exacta de la rampa: 60*16*ln(1.4)/40
        let expected = 60.0 * 16.0 * (1.4f64).ln() / 40.0;
        assert!((m.time_at_beat(16.0) - expected).abs() < 1e-9);
        assert!((m.bpm_at_beat(8.0) - 120.0).abs() < 1e-9);
        for b in [0.0, 1.5, 7.0, 15.9, 16.0, 20.0, 100.0] {
            let t = m.time_at_beat(b);
            assert!((m.beat_at_time(t) - b).abs() < 1e-7, "beat {b}");
        }
        // Monótona
        let mut prev = -1.0;
        for k in 0..400 {
            let t = m.time_at_beat(k as f64 * 0.1);
            assert!(t > prev);
            prev = t;
        }
    }

    #[test]
    fn punto_en_el_tiempo_cero_fija_el_tempo_inicial() {
        let m = TempoMap::new(120.0, &[pt(0.0, 90.0, false)]);
        assert!(!m.is_identity());
        assert!((m.time_at_beat(3.0) - 2.0).abs() < 1e-9);
    }

    #[test]
    fn valores_absurdos_se_sanean() {
        let m = TempoMap::new(f64::NAN, &[pt(-5.0, 1e9, false), pt(4.0, f64::NAN, true)]);
        assert!(m.time_at_beat(100.0).is_finite());
        assert!(m.bpm_at_beat(50.0) >= MIN_BPM);
    }

    #[test]
    fn huella_cambia_con_el_mapa() {
        let a = TempoMap::new(120.0, &[]);
        let b = TempoMap::new(120.0, &[pt(8.0, 100.0, false)]);
        let c = TempoMap::new(120.0, &[pt(8.0, 100.0, false)]);
        assert_ne!(a.fingerprint(), b.fingerprint());
        assert_eq!(b.fingerprint(), c.fingerprint());
    }

    #[test]
    fn nudos_de_deformacion_cubren_la_duracion() {
        let m = TempoMap::new(120.0, &[pt(4.0, 60.0, false)]);
        let k = m.warp_knots(8.0, 0.25);
        assert_eq!(k[0], (0.0, 0.0));
        let last = k.last().unwrap();
        assert!(last.1 >= 8.0 * 0.5 - 1e-9);
        assert!((last.0 - m.time_at_beat(last.1 * 120.0 / 60.0)).abs() < 1e-9);
    }
}

#[cfg(test)]
mod lead_tests {
    use super::*;

    #[test]
    fn el_silencio_inicial_desplaza_la_cancion() {
        let m = TempoMap::new(120.0, &[]).with_lead(2, 4);
        assert!((m.time_at_beat(0.0) - 4.0).abs() < 1e-9);
        assert_eq!(m.beat_at_time(1.0), 0.0);
        assert!((m.beat_at_time(5.0) - 2.0).abs() < 1e-9);
    }
}
