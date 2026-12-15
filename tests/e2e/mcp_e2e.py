import json, os, subprocess, sys, tempfile, time, shutil


"""Prueba de extremo a extremo: arranca StageDeck sin ventana y le habla por el binario MCP real,
como haría Claude. Uso: python tests/e2e/mcp_e2e.py [carpeta con los ejecutables]"""
BIN = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', '..', 'target', 'release')
SUF = '.exe' if os.name == 'nt' else ''


def exe(name):
    return os.path.join(BIN, name + SUF)

tmp = tempfile.mkdtemp(prefix='sd-e2e-')
env = dict(os.environ, USERPROFILE=tmp, HOME=tmp)
# La app de prueba NUNCA debe hablar con una mesa de verdad (las pruebas mueven faders): se le pone una
# dirección donde no hay nadie, así se queda «buscando» aunque haya una XR18 en la red.
os.makedirs(os.path.join(tmp, 'StageDeck'), exist_ok=True)
with open(os.path.join(tmp, 'StageDeck', 'biblioteca.json'), 'w', encoding='utf-8') as f:
    json.dump({'xr18': {'enabled': True, 'ip': '127.0.0.1', 'port': 9}}, f)
subprocess.run([exe('stagedeck-audiotest'), 'gen-stems', os.path.join(tmp, 'stems'), '--seconds', '20'], check=True, capture_output=True)

app = subprocess.Popen([exe('stagedeck'), '--headless'], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
fails = []


def check(name, cond, extra=''):
    print(('OK   ' if cond else 'FALLA'), name, extra if not cond else '')
    if not cond:
        fails.append(name)


try:
    info = os.path.join(tmp, 'StageDeck', 'mcp.json')
    for _ in range(100):
        if os.path.exists(info):
            break
        time.sleep(0.1)
    check('la app crea mcp.json', os.path.exists(info))

    mcp = subprocess.Popen([exe('stagedeck-mcp')], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, encoding='utf-8')
    nid = [0]

    def rpc(method, params=None, notify=False):
        msg = {'jsonrpc': '2.0', 'method': method}
        if not notify:
            nid[0] += 1
            msg['id'] = nid[0]
        if params is not None:
            msg['params'] = params
        mcp.stdin.write(json.dumps(msg) + '\n')
        mcp.stdin.flush()
        if notify:
            return None
        return json.loads(mcp.stdout.readline())

    def tool(name, args=None):
        r = rpc('tools/call', {'name': name, 'arguments': args or {}})
        if 'error' in r:
            return True, r['error']['message']
        res = r['result']
        text = res['content'][0]['text']
        try:
            return res['isError'], json.loads(text)
        except Exception:
            return res['isError'], text

    r = rpc('initialize', {'protocolVersion': '2025-06-18', 'capabilities': {}, 'clientInfo': {'name': 'e2e', 'version': '1'}})
    check('initialize', r['result']['serverInfo']['name'] == 'stagedeck')
    rpc('notifications/initialized', notify=True)
    tools = rpc('tools/list')['result']['tools']
    check('tools/list >= 35', len(tools) >= 35, str(len(tools)))

    err, st = tool('get_status')
    check('get_status', not err and st['mode'] == 'edit' and st['library']['songs'] == 0, str(st))
    has_audio = st['audio'] is not None
    print('INFO ', 'hay dispositivo de audio' if has_audio else 'sin dispositivo de audio: se omiten las pruebas del directo', st.get('audio_error') or '')

    err, r = tool('create_song', {'name': 'Tema E2E', 'bpm': 120})
    check('create_song', not err and r['id'] >= 1, str(r))
    sid = r['id']
    err, r = tool('add_stems', {'song_id': sid, 'paths': [os.path.join(tmp, 'stems', '1-bombo.wav'), os.path.join(tmp, 'stems', '4-sintes.wav')]})
    check('add_stems', not err and r['tracks'] == 2, str(r))
    err, r = tool('add_stems', {'song_id': sid, 'paths': ['relativa.wav']})
    check('add_stems rechaza ruta relativa', err and 'absoluta' in r, str(r))
    err, r = tool('add_stems', {'song_id': sid, 'paths': [os.path.join(tmp, 'no-existe.wav')]})
    check('add_stems rechaza archivo inexistente', err, str(r))

    err, song = tool('get_song', {'id': sid})
    check('get_song', not err and len(song['tracks']) == 2 and song['tracks'][1]['out'] == 2 and song['tracks'][1]['out_count'] == 2, str(song)[:200])
    err, r = tool('update_song', {'id': sid, 'patch': {'bpm': 100, 'sections': [{'name': 'Estribillo', 'beat': 16}], 'tempo': [{'beat': 8, 'bpm': 90, 'ramp': False}]}})
    check('update_song', not err and r['sections'] == 1 and r['tempo_changes'] == 1 and r['bpm'] == 100, str(r))
    err, r = tool('update_song', {'id': sid, 'patch': {'bpm': 5}})
    check('update_song valida', err and '20 y 300' in r, str(r))

    err, r = tool('edit_clips', {'song_id': sid, 'op': 'duplicate_range', 'from': 8, 'to': 16})
    check('edit_clips duplicate_range', not err, str(r))
    err, song = tool('get_song', {'id': sid})
    check('las secciones se desplazan', song['sections'][0]['beat'] == 24, str(song['sections']))
    check('los clips existen', all(len(t['clips']) >= 2 for t in song['tracks']), str([len(t['clips']) for t in song['tracks']]))
    err, r = tool('edit_clips', {'song_id': sid, 'op': 'move_range', 'from': 8, 'to': 8})
    check('edit_clips rango vacío', err, str(r))

    err, r = tool('create_song', {'name': 'Segundo', 'bpm': 120})
    sid2 = r['id']
    err, r = tool('create_setlist', {'name': 'Concierto', 'items': [{'song_id': sid, 'after_song': 'Continue'}, {'song_id': sid2}]})
    check('create_setlist', not err, str(r))
    slid = r['id']
    err, r = tool('update_setlist', {'id': slid, 'patch': {'items': [{'song_id': sid, 'after_song': 'Wait'}, {'song_id': sid2}]}})
    check('update_setlist', not err and 'Esperar' in json.dumps(r, ensure_ascii=False), str(r))
    err, r = tool('update_setlist', {'id': slid, 'patch': {'items': [{'song_id': 9999}]}})
    check('setlist rechaza canción inexistente', err, str(r))
    err, r = tool('list_setlists')
    check('list_setlists', not err and r[0]['songs'][0]['name'] == 'Tema E2E', str(r))

    # candado
    err, r = tool('set_lock', {'locked': True})
    check('set_lock', not err and r['locked'] is True)
    err, r = tool('update_song', {'id': sid, 'patch': {'name': 'X'}})
    check('con candado no se edita', err and 'bloqueada' in r, str(r))
    err, r = tool('set_lock', {'locked': False})

    # mesa: sin conexión y +48 V bloqueado
    err, r = tool('xr18_status')
    if not err and r['status'] == 'Connected':
        raise SystemExit('PARADA: la app de prueba se ha conectado a una mesa real; no se sigue para no tocarla')
    check('xr18_status', not err and r['status'] in ('Searching', 'Off'), str(r))
    err, r = tool('xr18_set', {'changes': [{'address': '/headamp/01/phantom', 'value': 1}]})
    check('+48 V bloqueado', err and '+48' in r, str(r))
    err, r = tool('xr18_set', {'changes': [{'address': '/ch/01/mix/fader', 'value': 0.5}]})
    check('xr18_set sin mesa conectada', err and 'conectada' in r, str(r))
    err, r = tool('xr18_set_fader', {'kind': 'channel', 'n': 1, 'db': -6})
    check('xr18_set_fader sin mesa', err, str(r))
    err, r = tool('xr18_strip', {'kind': 'bus', 'n': 9})
    check('xr18_strip valida n', err, str(r))

    if has_audio:
        # directo (sin sonar)
        err, r = tool('live_start', {'setlist_id': slid})
        check('live_start', not err and r['mode'] == 'live', str(r)[:200])
        loaded = False
        for _ in range(80):
            err, st = tool('get_status')
            if st['live'] and st['live']['loaded'] and not st['live']['loading']:
                loaded = True
                break
            time.sleep(0.25)
        check('el directo carga las canciones (con estirado)', loaded, str(st.get('live')))
        if loaded:
            check('canción actual y siguiente', st['live']['current'] == 'Tema E2E' and st['live']['next'] == 'Segundo', str(st['live']))
        err, r = tool('live_control', {'action': 'goto', 'index': 99})
        check('live_control valida índice', err, str(r))
        err, r = tool('update_song', {'id': sid, 'patch': {'name': 'Y'}})
        check('se puede editar en directo si no hay candado', not err, str(r))
        err, r = tool('delete_song', {'id': sid})
        check('no se borra una canción en directo', err and 'directo' in r, str(r))
        err, r = tool('live_stop')
        check('live_stop', not err and r['mode'] == 'edit', str(r)[:120])


    err, r = tool('list_audio_devices')
    check('list_audio_devices', not err and isinstance(r['devices'], list), str(r)[:120])
    err, r = tool('get_midi')
    check('get_midi', not err and 'settings' in r, str(r)[:120])
    err, r = tool('set_midi', {'patch': {'bindings': [{'trigger': {'kind': 'Note', 'channel': 0, 'number': 60}, 'press': 'PlayPause', 'hold': None, 'double': None}]}})
    check('set_midi', not err, str(r))
    err, r = tool('set_midi', {'patch': {'bindings': [{'trigger': {'kind': 'Nada'}}]}})
    check('set_midi valida', err, str(r))
    err, r = tool('transport', {'action': 'seek', 'seconds': 3.5})
    check('transport seek', not err, str(r)[:100])
    err, r = tool('save_library')
    check('save_library', not err, str(r))
    err, r = tool('delete_setlist', {'id': slid})
    check('delete_setlist', not err, str(r))
    err, r = tool('delete_song', {'id': sid2})
    check('delete_song', not err, str(r))
    err, r = tool('metodo_inexistente')
    check('herramienta desconocida', err)

    tool('save_library')
    lib = json.load(open(os.path.join(tmp, 'StageDeck', 'biblioteca.json'), encoding='utf-8'))
    check('la biblioteca guardada tiene lo hecho', len(lib['songs']) == 1 and lib['songs'][0]['sections'][0]['beat'] == 24 and lib['midi']['bindings'][0]['press'] == 'PlayPause', str(lib)[:200])

    mcp.stdin.close()
    mcp.wait(timeout=5)
    # al cerrar la app se borra el token
    app.terminate()
    app.wait(timeout=10)
    time.sleep(0.3)
finally:
    try:
        app.kill()
    except Exception:
        pass
    shutil.rmtree(tmp, ignore_errors=True)

print()
print('RESULTADO:', 'TODO OK' if not fails else f'{len(fails)} fallos: {fails}')
sys.exit(1 if fails else 0)
