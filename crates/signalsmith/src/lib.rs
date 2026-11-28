//! Envoltorio seguro de Signalsmith Stretch (https://github.com/Signalsmith-Audio/signalsmith-stretch, MIT).
//! Basado en el crate `signalsmith-stretch` de Colin Marc, con las declaraciones FFI escritas a mano
//! para no necesitar libclang al compilar.

use std::os::raw::c_int;

#[repr(C)]
struct Raw {
    _private: [u8; 0],
}

extern "C" {
    fn signalsmith_stretch_create_preset_default(channel_count: c_int, sample_rate: f32) -> *mut Raw;
    fn signalsmith_stretch_destroy(h: *mut Raw);
    fn signalsmith_stretch_reset(h: *mut Raw);
    fn signalsmith_stretch_input_latency(h: *mut Raw) -> usize;
    fn signalsmith_stretch_output_latency(h: *mut Raw) -> usize;
    fn signalsmith_stretch_process(h: *mut Raw, input: *mut f32, input_len: usize, output: *mut f32, output_len: usize);
    fn signalsmith_stretch_seek(h: *mut Raw, input: *mut f32, input_len: usize, playback_rate: f64);
    fn signalsmith_stretch_flush(h: *mut Raw, output: *mut f32, output_len: usize);
}

/// Estirado de tiempo (sin cambiar el tono) de audio entrelazado.
pub struct Stretch {
    inner: *mut Raw,
    channels: usize,
}

unsafe impl Send for Stretch {}

impl Stretch {
    pub fn new(channels: usize, sample_rate: u32) -> Self {
        let inner = unsafe { signalsmith_stretch_create_preset_default(channels as c_int, sample_rate as f32) };
        assert!(!inner.is_null(), "no se pudo crear el estirador");
        Self { inner, channels }
    }

    pub fn reset(&mut self) {
        unsafe { signalsmith_stretch_reset(self.inner) }
    }

    pub fn input_latency(&self) -> usize {
        unsafe { signalsmith_stretch_input_latency(self.inner) }
    }

    pub fn output_latency(&self) -> usize {
        unsafe { signalsmith_stretch_output_latency(self.inner) }
    }

    /// Consume `input` y rellena `output`. Si tienen distinta longitud (en fotogramas) se estira o encoge.
    pub fn process(&mut self, input: &[f32], output: &mut [f32]) {
        assert_eq!(input.len() % self.channels, 0);
        assert_eq!(output.len() % self.channels, 0);
        unsafe {
            signalsmith_stretch_process(
                self.inner,
                input.as_ptr() as *mut f32,
                input.len() / self.channels,
                output.as_mut_ptr(),
                output.len() / self.channels,
            )
        }
    }

    /// Alimenta audio previo ("precalentamiento") sin avanzar la posición de salida.
    pub fn seek(&mut self, input: &[f32], playback_rate: f64) {
        assert_eq!(input.len() % self.channels, 0);
        unsafe {
            signalsmith_stretch_seek(self.inner, input.as_ptr() as *mut f32, input.len() / self.channels, playback_rate)
        }
    }

    /// Saca lo que queda dentro del estirador tras la última entrada.
    pub fn flush(&mut self, output: &mut [f32]) {
        assert_eq!(output.len() % self.channels, 0);
        unsafe { signalsmith_stretch_flush(self.inner, output.as_mut_ptr(), output.len() / self.channels) }
    }
}

impl Drop for Stretch {
    fn drop(&mut self) {
        unsafe { signalsmith_stretch_destroy(self.inner) }
    }
}
