//! Vista previa en el ordenador de la app de práctica (con forma de móvil).

fn main() {
    if let Err(e) = stagedeck_practice::run_desktop() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
