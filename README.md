# StageDeck

DAW de escritorio para directo: banco de canciones, automatización de tempo con
estirado de audio, setlists con transiciones, control por pedal MIDI y control
completo de una Behringer XR18. Hecho en Rust. Objetivo principal: macOS
(Apple Silicon). Windows es secundario.

## Estado: fase 2 — banco de canciones y reproducción

Ya hay una aplicación con ventana, `StageDeck`, además del programa de pruebas de
la fase 1 (`stagedeck-audiotest`).

```
crates/engine     motor de audio (biblioteca)
crates/project    canciones, secciones y guardado en disco (biblioteca)
crates/app        aplicación StageDeck (ventana)
crates/audiotest  programa de pruebas de audio (línea de comandos)
```

## Probar en el Mac sin instalar nada de desarrollo

1. En GitHub: pestaña **Actions**, última ejecución de `build`, sección
   **Artifacts**, descarga `stagedeck-macos-arm64`.
2. Descomprime el zip y luego el `.tar.gz`:
   ```sh
   tar xzf stagedeck-macos-arm64.tar.gz
   ```
   Salen `StageDeck.app` y `stagedeck-audiotest`.
3. macOS bloquea lo descargado sin firmar. Quita la cuarentena:
   ```sh
   xattr -cr StageDeck.app
   xattr -d com.apple.quarantine ./stagedeck-audiotest
   # solo si dice que la app está «dañada» (versiones sin firma ad hoc):
   codesign --force --deep --sign - StageDeck.app
   ```
4. Abre `StageDeck.app` (clic derecho ▸ Abrir la primera vez).

## Pruebas de aceptación de la fase 2

1. **Audio.** Arriba, botón **Audio**: elige «XR18», 48000 Hz. Abajo a la derecha
   debe aparecer «● XR18 · 18 canales · 48000 Hz» en verde.
2. **Canción nueva.** Arrastra a la ventana los WAV de una canción (todos a 48 kHz).
   Se crea la canción con una pista por archivo, cada una en la siguiente salida
   libre (los estéreo ocupan dos). Cambia salidas, nombres, ganancia y mute.
3. **Reproducir.** Espacio o ▶. Mira los medidores de la ventana y los retornos USB
   de la XR18: cada pista debe salir por la salida que le diste. El clic sale por
   la salida de clic (17 por defecto) y se activa o desactiva con «Clic».
4. **Secciones y saltos.** Sitúa el cabezal, pulsa «＋ Sección en la posición
   actual», ponle nombre, «⌖ al compás» la ajusta al compás más cercano; «⏵ Ir» salta
   a ella. Clic o arrastre sobre la línea de tiempo también salta. «Bucle» repite.
5. **Dos canciones.** Importa una segunda canción real. Cambia de una a otra en el
   banco (a la izquierda) sin cerrar el audio.
6. **Guardar y recuperar.** Cierra la app del todo y ábrela: están las dos canciones,
   las secciones y el enrutado. El guardado es automático (arriba a la derecha:
   «✔ guardado»). Ve a ver el archivo en `~/StageDeck/biblioteca.json` (la app
   guarda ahí una copia `.bak` de la versión anterior).
7. **Cambios en caliente.** Con la canción sonando, cambia la ganancia o la salida de
   una pista: el cambio se oye sin corte y sin que salte la posición.

Atajos: Espacio reproducir/pausa, Inicio al principio, `L` bucle, `C` clic, ←/→ ±5 s
(no funcionan mientras escribes en un campo de texto).

Las rutas de los WAV se guardan relativas a la carpeta de la biblioteca si están
dentro de ella; si no, absolutas. Si mueves los WAV, aparecen con ⚠ en la lista.

## Pruebas de aceptación de la fase 1

Siguen siendo válidas con `stagedeck-audiotest`:


Conecta la XR18 por USB. En la mesa, comprueba que la frecuencia de muestreo es
48 kHz.

**1. La XR18 aparece con 18 canales**
```sh
./stagedeck-audiotest devices
```
Debe salir un dispositivo «XR18» (o similar) con 18 canales de salida a 48000 Hz.

**2. Cableado: un tono por canal**
```sh
./stagedeck-audiotest tone --device XR18
```
Suena un tono de 440 Hz en cada canal USB, uno tras otro, 2 s cada uno. En la
mesa, mira en qué canal de retorno USB se enciende el medidor y confirma que
siguen el orden 1, 2, 3… hasta 18. Baja antes el volumen de la sala.

**3. Stems de prueba y reproducción con clic aparte**
```sh
./stagedeck-audiotest gen-stems ./stems
./stagedeck-audiotest play ./stems/*.wav --device XR18 --click-bpm 120 --click-out 17
```
Los cinco stems salen por los canales 1 a 7 (bombo 1, hats 2, bajo 3, sintes 4-5,
voz 6-7) y el clic por el 17. En la mesa, el clic debe verse solo en el retorno
USB 17. Teclas: espacio pausa, `L` bucle, `C` clic, flechas ±5 s, `Q` salir.

**4. Tus propios stems**
```sh
./stagedeck-audiotest play bombo.wav:1 bajo.wav:3 sintes.wav:4,5 --device XR18
```
Cada archivo puede llevar su salida tras `:`. Los WAV deben estar a 48000 Hz.

**5. Estabilidad (una hora)**
```sh
./stagedeck-audiotest play ./stems/*.wav --device XR18 --click-bpm 120 --click-out 17 --loop --seconds 3600 --no-ui --log estabilidad.csv
```
El resumen final debe decir `SIN CORTES DETECTADOS`. Mientras corre, usa el
ordenador con normalidad (navegador, etc.) para ver si aparecen cortes. Guarda
`estabilidad.csv` y el resumen y pásamelos.

**Probar tamaños de búfer** (menos latencia, más riesgo): `--buffer 64`,
`--buffer 128`, `--buffer 256`. En macOS el búfer pedido se respeta; en el modo
compartido de Windows (WASAPI) lo fija el sistema.

## Compilar en Windows

```sh
cargo build --release
.\target\release\stagedeck-audiotest.exe devices
```

## Limitaciones conocidas

- Solo WAV (8 a 32 bits). Los stems deben estar a la frecuencia del dispositivo
  (la conversión llegará con el estirado de audio, fase 3).
- Los archivos se cargan enteros en memoria al elegir la canción (varios GB si son
  muy largos y con muchas pistas). La lectura en streaming desde disco queda
  pendiente para cuando haga falta (setlists con cambio sin pausa, fase 5).
- La rejilla de compases asume que los stems empiezan en el compás 1 con tempo fijo;
  el tempo variable llega en la fase 3.
- En Windows se usa WASAPI. ASIO queda fuera por ahora.
- La interfaz solo se ha probado en Windows (la compilación de Mac se hace en GitHub).
