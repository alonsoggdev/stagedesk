# StageDeck

DAW de escritorio para directo: banco de canciones, automatización de tempo con
estirado de audio, edición de clips, setlists (al acabar cada canción, esperar tu señal o seguir sola), control por pedal
MIDI y control completo de una Behringer XR18 por OSC. Hecho en Rust. Objetivo
principal: macOS (Apple Silicon). Windows es secundario.

## Estado

Las diez fases del plan están implementadas y compilan en macOS (Apple Silicon) y Windows
(las builds de publicación se hacen en local, ver «Publicar una versión»). **Todo se ha probado automáticamente en Windows** (tests de la lógica,
del motor de audio y de la comunicación con una mesa simulada). **Lo que todavía no se ha visto
funcionar** es la interfaz en pantalla y el trato con la XR18 real: eso es lo que toca probar.
Mira «Cosas por verificar» al final.

```
crates/engine     motor de audio, estirado y entrada MIDI (biblioteca)
crates/project    canciones, tempo, clips, setlists, escenas y MIDI (biblioteca)
crates/xair       OSC y cliente de la XR18 con reconexión (biblioteca)
crates/signalsmith  copia local del estirador de audio Signalsmith (MIT)
crates/app        aplicación StageDeck (ventana)
crates/audiotest  programa de pruebas de audio por línea de comandos
crates/mcp        servidor MCP para manejar la app desde Claude
crates/updater    búsqueda, descarga verificada e instalación de actualizaciones
```

## Instalar en el Mac sin instalar nada de desarrollo

1. En GitHub: pestaña **Releases**, última versión, descarga `StageDeck-macos-arm64.dmg` (o el `.zip`).
2. Descomprime. Dentro hay `StageDeck.app` (y un `.dmg` con lo mismo) y `stagedeck-audiotest`.
   Si es el `.tar.gz`:
   ```sh
   tar xzf stagedeck-macos-arm64.tar.gz
   ```
3. macOS bloquea lo descargado sin firmar. Quita la cuarentena y firma «ad hoc»:
   ```sh
   xattr -cr StageDeck.app
   codesign --force --deep --sign - StageDeck.app
   ```
4. Abre `StageDeck.app` (clic derecho ▸ Abrir la primera vez). Si no abre, lánzala desde
   Terminal para ver el error:
   ```sh
   ./StageDeck.app/Contents/MacOS/stagedeck
   ```
5. Al abrirla, macOS preguntará si permites conexiones de red (es para hablar con la XR18): acepta.

Los datos se guardan en `~/StageDeck/` (biblioteca, copias con fecha en `copias/`).

## Guía de pruebas, fase a fase

Puedes probar casi todo sin la XR18 (usa los altavoces del Mac: en **Audio** pon la salida del clic
en 1 y las pistas en las salidas 1 y 2). Para tener audio de prueba:
`./stagedeck-audiotest gen-stems ./stems`.

**Fase 1 y 2 · Audio, banco y reproducción.** **Audio**: elige dispositivo (XR18, 48000 Hz). Arrastra
WAV a 48 kHz a la ventana: se crea una canción con una pista por archivo. Cambia salidas, nombres,
ganancia y mute; Espacio reproduce. Crea secciones, salta a ellas, bucle. Cierra y abre: todo sigue
ahí (guardado automático, arriba a la derecha).

**Fase 3 · Tempo y estirado.** En «Pistas, tempo y secciones»: pon el cabezal donde quieras y pulsa
«Cambio de tempo aquí»; cambia el tempo (con o sin rampa). Las pistas con «Sigue tempo» se estiran sin
cambiar el tono (verás «Calculando estirado…» unos segundos); desmarca «Sigue tempo» en una pista y
suena a su velocidad original. El clic sigue siempre el tempo. **Aquí hay que escuchar con tus stems
reales** y decirme si la calidad del estirado es aceptable.

**Fase 4 · Edición de clips.** Pestaña «Arreglo». Arrastra sobre la regla para elegir un rango; «Duplicar
rango» inserta una copia justo después y desplaza el resto (y secciones y tempo con él); «Cortar» y
«Pegar en el cabezal» mueven una estrofa; «Dividir» (S) corta en el cabezal; arrastra un clip para
moverlo o sus bordes para recortarlo; imán a tiempo o compás; Ctrl+Z / Ctrl+Y deshacen y rehacen.

**Fase 5 · Setlists.** Pestaña «Setlists» (a la izquierda): crea una, añade canciones y elige para cada
una cómo pasa a la siguiente: Corte (± compases), Solape, Fundido, Puente de tempo, Pausa (espera tu
señal) o Cola. «▶ Probar» toca el final de una canción y el principio de la siguiente. **▶ Directo**
abre la pantalla de directo: botones grandes, siguiente canción y qué pasará al terminar la actual a la vista, saltos de
sección y una línea de tiempo con la onda de los stems (sin el metrónomo) y las secciones marcadas, en
la que un clic salta a ese punto. Solo se cargan en memoria la canción en curso y la siguiente.

**Fase 6 · MIDI.** Botón **MIDI**: marca tu pedal, «＋ Añadir botón» y pulsa el botón del pedal para
aprenderlo; asigna qué hace al pulsar, al mantener y con doble pulsación. Hay una plantilla de pedal
de 4 botones. Un cambio de programa N salta a la canción N+1 en directo. Si desenchufas el pedal,
vuelve solo al reenchufarlo.

**Fase 7 y 8 · Mesa XR18.** Botón **Mesa XR18**: se conecta sola (o escribe la IP). Faders, mutes,
panorama, medidores, DCA y grupos de mute. Clic en el nombre de una tira para ver su detalle: previo
y +48 V, puerta, compresor, ecualizador interactivo (arrastra los puntos), envíos a buses y a efectos,
nombre, color y ruteo, y los cuatro efectos. Mueve un fader aquí y en la mesa: se siguen. Desenchufa el
cable de red: se recupera y vuelve a leer todo. La pestaña tiene páginas como X AIR Edit: **Mezcla** (tiras con
panorama, MUTE, fader con escala y medidor, Main fijo a la derecha y «faders de» Main/Bus/FX; al pinchar
una tira, sus ajustes salen debajo), **Ruteo**
(entrada de cada canal, salidas USB y Aux; botón para que la USB N lleve la misma entrada que el canal N),
**Efectos** y **Snapshots** (los 64 huecos de la mesa: cargar, guardar, renombrar y borrar, con confirmación).

**Fase 9 · Escenas.** En cada canción, sección «Escena de la mesa»: «Capturar desde la mesa», elige
qué familias incluye (la ganancia de los previos y el +48 V vienen **desactivados** a propósito),
compara con el estado actual y envía. En directo se envía sola al empezar cada canción.

**Fase 10 · Robustez.** Copias con fecha cada 10 minutos (`~/StageDeck/copias`), recuperación de la
copia anterior si el archivo se daña, reapertura automática del audio si se desenchufa el USB, 🔒
bloqueo de edición, y aviso al cerrar la ventana mientras suena el directo. Para la prueba de una hora
del motor:
```sh
./stagedeck-audiotest play ./stems/*.wav --device XR18 --click-bpm 120 --click-out 17 --loop --seconds 3600 --no-ui --log estabilidad.csv
```
y para comprobar que cambiar de canción en caliente no estropea el audio:
```sh
./stagedeck-audiotest swap-stress --device XR18 --secs 300
```
Ambas deben terminar en `SIN CORTES DETECTADOS`.

**Fase 11 · Claude (MCP).** Botón **Claude**: StageDeck puede ser manejada desde Claude Desktop o Claude
Code. Junto a la app viene `stagedeck-mcp` (dentro de `StageDeck.app/Contents/MacOS/` en el Mac): un servidor
MCP que traduce las herramientas de Claude a órdenes para la app abierta. La ventana **Claude** te da ya
preparados el comando para Claude Code y el bloque de configuración para Claude Desktop:
```sh
claude mcp add stagedeck -- "/Applications/StageDeck.app/Contents/MacOS/stagedeck-mcp"
```
(ajusta la ruta a donde tengas la app). Con eso Claude puede, por ejemplo: «crea una canción con estos stems»,
«pon un cambio de tempo a 90 bpm en el compás 17 con rampa», «duplica el estribillo», «monta una setlist con un
solape de 2 compases entre la 1 y la 2», «empieza el directo», «baja 3 dB el fader del canal 5» o «guarda el
estado de la mesa como escena de esta canción». Son 36 herramientas (canciones, pistas, clips, secciones, tempo,
setlists, reproducción, directo, audio, MIDI y mesa XR18).

Seguridad: el servidor solo escucha en este ordenador (127.0.0.1), con un token secreto que cambia en cada
arranque (`~/StageDeck/mcp.json`, se borra al cerrar). En la ventana puedes desactivar el control, impedir que
cambie la mesa, y el **+48 V está bloqueado por defecto**. Con el candado 🔒 puesto no se pueden modificar
canciones ni setlists. Tampoco se borran canciones en directo ni se cambia el audio mientras suena.

Para probar la comunicación sin Claude, sin ventana y sin mesa:
```sh
python tests/e2e/mcp_e2e.py target/release
```
(arranca la app en modo `--headless` y la maneja a través del binario MCP real; debe acabar en `TODO OK`).

## Actualizaciones desde la propia app

StageDeck avisa cuando hay una versión nueva y la instala ella sola (botón **Actualizaciones** arriba; cuando
hay una nueva pasa a ser **⬆ Actualizar a X.Y.Z**). Flujo: descarga el paquete, **comprueba su huella SHA-256**
(si no cuadra, no instala), lo deja listo y te deja elegir cuándo reiniciar (no deja reiniciar en directo).
Al reiniciar, se guarda todo, se instala, se firma y se vuelve a abrir. La versión anterior queda en
`~/StageDeck/version-anterior` por si hay que volver atrás. Además, al instalar desde la app **ya no sale el
aviso de «está dañado»**, porque macOS solo lo pone a lo que descargas con el navegador.

**Preparación (una sola vez):**
1. Instala a mano la primera versión con actualizaciones (la `0.5.0` en adelante), como siempre.
2. No hace falta token: el repositorio es público. La app busca versiones nuevas sola (se puede apagar en
   **Actualizaciones ▸ Ajustes de actualización**). El campo del token solo sirve para un repositorio privado.

**Publicar una versión (lo haces tú, o me lo pides):** sube la versión en `Cargo.toml` y crea y sube la etiqueta:
```sh
git tag v0.5.1
git push origin v0.5.1
```
El CI compila, y en unos minutos aparece una *Release* con `StageDeck-macos-arm64.zip` (lo que usa la app), el
`.dmg`, el zip de Windows y `SHA256SUMS.txt`. Las etiquetas con guion (`v0.6.0-beta1`) salen como versión de
prueba y solo avisan a quien marque «Incluir versiones de prueba». Claude también puede mirar y lanzar la
actualización (`update_status`, `update_check`, `update_download`, `update_apply`).

Solo se actualiza sola la copia instalada como `StageDeck.app` (si la ejecutas desde otra carpeta, avisa pero te
dice que descargues la nueva a mano). Si `StageDeck.app` está en `/Applications` y no tienes permiso de escritura,
muévela a una carpeta tuya.

## Atajos

Edición: Espacio reproducir/pausa, Inicio al principio, `L` bucle, `C` clic, ←/→ ±5 s. Arreglo: `S` divide,
Ctrl+D duplica rango, Ctrl+C/X/V, Supr, Ctrl+Z/Y. Directo: Espacio, `N` siguiente, `P` anterior, Inicio
reinicia, `C` clic. (No funcionan mientras escribes en un campo de texto.)

## Compilar en Windows

```sh
cargo build --release
.\target\release\stagedeck.exe
```

## Cosas por verificar (con tu equipo)

Esto es lo que no he podido comprobar sin tus aparatos, para que sepas dónde mirar primero:

- **La interfaz en pantalla**: no la he visto funcionando. Es probable que haya detalles de aspecto o de uso.
- **Medidores de la XR18**: se piden los bloques `/meters/0`, `/meters/1` y `/meters/2` y se usa `/meters/1`
  (40 valores: 16 canales, aux L/R, 4 retornos de efecto L/R, 6 buses, 4 envíos de efecto, principal L/R y
  monitor L/R). Si no se mueven o no coinciden, dímelo (en el panel de la mesa se ve cuántos paquetes llegan).
- **Ecualizador**: asumo que el mando Q va de 10 (valor 0) a 0,3 (valor 1). Si al mover Q ves que va al
  revés que en X AIR Edit, se corrige en una línea.
- **Efectos**: los nombres de los tipos de efecto salen de la documentación de memoria; el número que se
  envía es siempre el índice. Los parámetros se muestran como controles genéricos 0-1.
- **Escenas**: son propias de StageDeck (exportables a `.json`). La importación de `.scn` de X AIR Edit
  queda pendiente de que me pases un archivo `.scn` real exportado de tu mesa.
- **Estirado**: en curvas de tempo (rampas) la alineación entre pistas estiradas y el clic puede variar
  unos milisegundos; con tempo fijo o saltos es exacta en las pruebas.
- **Memoria**: los WAV se cargan enteros en RAM (en directo, solo canción en curso + siguiente + la
  siguiente a esa unos segundos). Con muchas pistas largas pueden ser varios GB.
- **Solo WAV** (8 a 32 bits), a la misma frecuencia que el dispositivo (la conversión no está hecha).
- **Windows** usa WASAPI (sin ASIO).
- **Firma y notarización de Apple y firma de Windows** no están hechas (haría falta una cuenta de
  desarrollador de Apple y un certificado de firma de código). Mientras tanto, la firma «ad hoc» de arriba.

## Tipografías

La interfaz incluye Inter, Space Grotesk y JetBrains Mono (licencia SIL OFL; ver `crates/app/assets/fonts`).


## Publicar una versión

Se compila en el propio Mac, sin depender de GitHub Actions:

1. Sube la versión en `Cargo.toml` y haz commit.
2. `scripts/release-mac.sh` (tests, build, `.dmg`/`.zip`, huellas, tag y Release con `gh`).
   Con `--solo-compilar` solo compila y deja los paquetes en `dist/`.

Requisitos: Rust, `gh` (`brew install gh && gh auth login`) y las herramientas de línea de comandos de Xcode.
Solo se publica el paquete de macOS.

## Grabación multipista del directo

Código en `crates/engine/src/recorder.rs` (motor, con pruebas) y `crates/app/src/record_ui.rs` (botón y avisos).
- Flujo de entrada propio de cpal + hilo propio. La función de audio solo copia a un búfer circular sin bloqueos
  (20 s); el hilo escribe un WAV mono de 24 bits por canal (`Canal NN.wav`) y actualiza las cabeceras cada 2 s.
- Aislamiento: nada se comparte con el reproductor. Cualquier error (disco, dispositivo, pánico) queda en `RecStatus`.
  Un archivo que falla se da de baja y los demás siguen; si la entrada se cae, se reintenta cada 2 s y el hueco se
  rellena con silencio; si el disco no da abasto, el tramo perdido se rellena con silencio (todo sigue alineado).
- La entrada se busca por el nombre de la salida o por la parte entre paréntesis (en Windows la salida es
  «OUT 1-4 (…)» y la entrada «IN 1-2 (…)»); se puede fijar en Ajustes de audio (`record_device`).
- Diagnóstico sin la app: `stagedeck-audiotest devices` (lista entradas) y
  `stagedeck-audiotest record --device XR18 --secs 30 --con-tono` (graba y comprueba que la reproducción no se ve afectada).
- No se compila para Android.

## App de práctica para Android

Código en `crates/practice`. Vista previa en el ordenador: `cargo run -p stagedeck-practice`.
APK: `rustup target add aarch64-linux-android` (una vez) y `python scripts/build-android.py` (necesita SDK, NDK y JDK;
en Windows usa los de Unity si no hay variables de entorno). El APK queda en `dist/`.
La clave de firma se crea en `~/.stagedeck/android.keystore`: hay que conservarla para poder actualizar la app.
Para subirla a la Release: `scripts/release-mac.sh --apk ruta/al/StageDeck-practica-android.apk`.

## Instalador de Windows (desde el Mac)

`scripts/release-mac.sh` compila también para Windows y genera el instalador. Una vez:

```sh
brew install mingw-w64 makensis
rustup target add x86_64-pc-windows-gnu
```
El APK que se descarga desde el README es `descargas/StageDeck-practica-android.apk`: al publicar una versión
nueva de la app de Android, cópialo ahí desde `dist/` y haz commit.
