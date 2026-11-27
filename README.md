# StageDeck

DAW de escritorio para directo: banco de canciones, automatización de tempo con
estirado de audio, setlists con transiciones, control por pedal MIDI y control
completo de una Behringer XR18. Hecho en Rust. Objetivo principal: macOS
(Apple Silicon). Windows es secundario.

## Estado: fase 1 — motor de audio contra la XR18

Contiene `stagedeck-audiotest`, un programa de línea de comandos para comprobar
que el motor reproduce varias pistas por las salidas de una interfaz, con
enrutado y clic, y sin cortes.

```
crates/engine     motor de audio (biblioteca)
crates/audiotest  programa de pruebas (binario)
```

## Probar en el Mac sin instalar nada de desarrollo

1. En GitHub: pestaña **Actions**, última ejecución de `build`, sección
   **Artifacts**, descarga `stagedeck-audiotest-macos-arm64`.
2. Descomprime el zip y luego el `.tar.gz`:
   ```sh
   tar xzf stagedeck-audiotest-macos-arm64.tar.gz
   ```
3. macOS bloquea los programas descargados sin firmar. Quita la cuarentena:
   ```sh
   xattr -d com.apple.quarantine ./stagedeck-audiotest
   ```
4. Úsalo desde Terminal, en esa carpeta (`./stagedeck-audiotest ...`).

## Pruebas de aceptación de la fase 1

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

## Limitaciones conocidas de la fase 1

- Solo WAV (16, 24 y 32 bits). Mono o estéreo. A la frecuencia del dispositivo.
- Los archivos se cargan enteros en memoria. La lectura en streaming llega en la fase 2.
- En Windows se usa WASAPI. ASIO queda fuera de esta fase.
