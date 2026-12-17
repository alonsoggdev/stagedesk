# StageDeck

StageDeck es la aplicación con la que tocamos en directo. Guarda las canciones con sus pistas grabadas,
las reproduce en el orden del concierto y controla la mesa de mezclas.

## Qué puedes hacer con ella

- **Tener todas las canciones en un sitio**, cada una con sus pistas, sus partes (estrofa, estribillo…) y su tempo.
- **Montar el concierto** como una lista de canciones y decidir si, al acabar cada una, espera o sigue sola.
- **Ajustar las canciones**: volumen de cada pista, recortar, cambiar el tempo o añadir compases de silencio.
- **Tocar en directo** con botones grandes y claros, o con un pedal.
- **Manejar la mesa Behringer XR18** desde el ordenador.
- **Grabar el concierto** en multipista: un archivo de audio por cada canal de la mesa.
- **Compartir tu trabajo** con los demás en un solo archivo.

## Instalar en Mac

Vale para los Mac con chip de Apple (M1 o posterior).

1. Entra en la página de [descargas](https://github.com/alonsoggdev/stagedesk/releases).
2. En la versión de arriba, descarga **StageDeck-macos-arm64.dmg**.
3. Ábrelo y arrastra **StageDeck** a tu carpeta **Aplicaciones**.
4. Abre StageDeck. La primera vez el Mac dirá que no puede comprobar la aplicación:
   ve a **Ajustes del Sistema ▸ Privacidad y seguridad**, baja del todo y pulsa **Abrir igualmente**.
5. Si pregunta si permites conexiones de red, acepta: es para hablar con la mesa.

Si en lugar de eso dice que la aplicación «está dañada», abre la aplicación **Terminal**, pega esta línea,
pulsa Intro y vuelve a abrir StageDeck:

```sh
xattr -cr /Applications/StageDeck.app
```

## Instalar en Windows

Vale para Windows 10 y 11 de 64 bits. La versión de Windows es nueva y todavía está en pruebas:
compruébala con tu equipo antes de usarla en un concierto.

1. Entra en la página de [descargas](https://github.com/alonsoggdev/stagedesk/releases).
2. En la versión de arriba, descarga **StageDeck-windows-x64-setup.exe**.
3. Ábrelo. Si Windows dice que ha protegido tu PC, pulsa **Más información ▸ Ejecutar de todas formas**.
4. Sigue los pasos. No pide permisos de administrador y deja un acceso directo en el escritorio y en el menú Inicio.
5. Si pregunta si permites conexiones de red, acepta: es para hablar con la mesa.

Para quitarla: **Configuración ▸ Aplicaciones ▸ StageDeck ▸ Desinstalar**. Tus canciones no se borran.

## Instalar en el móvil Android (solo para practicar)

La versión de móvil sirve para ensayar: escuchas las canciones, silencias tu instrumento, repites una parte
o las pones más despacio. Suena por el altavoz o los auriculares del móvil. No controla la mesa.
Todavía está en pruebas. Necesita Android 8 o posterior.

1. Abre esta página **desde el móvil** y pulsa este enlace:
   [descargar StageDeck para Android](https://github.com/alonsoggdev/stagedesk/raw/main/descargas/StageDeck-practica-android.apk).
2. Cuando termine la descarga, pulsa **Abrir** (o busca el archivo en la carpeta **Descargas** y tócalo).
3. Si el móvil avisa de que no puede instalar aplicaciones desconocidas, pulsa **Ajustes**, activa
   **Permitir de esta fuente** y vuelve atrás.
4. Pulsa **Instalar**. Si Play Protect avisa de que no conoce al desarrollador, pulsa **Instalar de todas formas**.

Para actualizarla, repite los mismos pasos: se instala encima y no se pierde el proyecto importado.

### Primer uso

1. Pasa al móvil el archivo del proyecto (el que se exporta desde el ordenador, mira más abajo): por Google
   Drive, por cable o por donde prefieras.
2. Abre StageDeck, pulsa **Importar proyecto** y elige ese archivo.
3. Toca una canción y dale a reproducir. Con **M** silencias una pista y con **S** escuchas solo esa.

## Grabar el concierto

1. Conecta la mesa por USB y pon en **Audio** la mesa como dispositivo.
2. En la pantalla de **Directo**, pulsa **● Grabar el directo** (arriba a la derecha). Verás `REC` con el tiempo.
3. Al acabar, pulsa **■ Parar** y confirma. Si la grabación se queda en marcha al salir del directo, sigue grabando hasta que la pares.

Se crea una carpeta con el nombre de la setlist dentro de `StageDeck/Grabaciones` (en tu carpeta de usuario), con un
archivo `Canal 01.wav`, `Canal 02.wav`… por cada canal, todos de la misma duración y listos para mezclar en cualquier programa.

Si algo falla al grabar (disco lleno, cable desenchufado…), el concierto **sigue sonando sin problema**: solo se avisa
en pantalla. Si la mesa se desconecta, la grabación vuelve sola al enchufarla y el tramo perdido queda en silencio.
Si la mesa no aparece como entrada, elige la correcta en **Audio ▸ Entrada para grabar**.

## Pasar las canciones a otro aparato

1. En el ordenador que las tiene: **Archivo ▸ Exportar proyecto…** y guarda el archivo.
2. Envíalo (con un USB, Google Drive, etc.). Puede pesar bastante, porque lleva todo el audio.
3. En el otro ordenador: **Archivo ▸ Importar proyecto…**. En el móvil: botón **Importar proyecto**.

Importar no borra lo que ya tuvieras en el ordenador. En el móvil se queda solo el último proyecto importado.

---

¿Eres quien desarrolla la aplicación? Mira [docs/DESARROLLO.md](docs/DESARROLLO.md).
