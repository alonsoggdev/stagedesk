//! Lo que depende del sistema: dónde se guardan los datos y cómo elegir el archivo del proyecto.

use std::path::PathBuf;

/// En Android, la actividad copia aquí el proyecto elegido (primero como `.part`, para no leerlo a medias).
pub const INBOX: &str = "inbox.stagedeck";
pub const INBOX_ERROR: &str = "inbox.error";

#[derive(Clone)]
pub struct Platform {
    pub dir: PathBuf,
    #[cfg(target_os = "android")]
    pub app: winit::platform::android::activity::AndroidApp,
}

impl Platform {
    /// Abre el selector de archivos del móvil.
    #[cfg(target_os = "android")]
    pub fn pick_project(&self) -> Result<(), String> {
        use jni::objects::JObject;
        let vm = unsafe { jni::JavaVM::from_raw(self.app.vm_as_ptr().cast()) }.map_err(|e| e.to_string())?;
        let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;
        let activity = unsafe { JObject::from_raw(self.app.activity_as_ptr().cast()) };
        env.call_method(&activity, "pickProject", "()V", &[]).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// En el ordenador (vista previa) se importa dejando el archivo en la carpeta de datos.
    #[cfg(not(target_os = "android"))]
    pub fn pick_project(&self) -> Result<(), String> {
        Err(format!("En el ordenador, copia el proyecto como {}", self.dir.join(INBOX).display()))
    }
}
