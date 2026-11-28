"""Prueba de extremo a extremo de las actualizaciones: un «GitHub» de mentira con una versión nueva,
la app instalada en una carpeta aparte, y todo el recorrido (buscar, descargar, verificar, instalar y relanzar)
dirigido a través del binario MCP real. Solo para Windows (en macOS la instalación se prueba con el guion).
Uso: python tests/e2e/update_e2e.py [carpeta con los ejecutables]"""
import hashlib, io, json, os, shutil, subprocess, sys, tempfile, threading, time, zipfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

if os.name != 'nt':
    print('Prueba solo para Windows: se omite')
    sys.exit(0)

BIN = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', '..', 'target', 'release')
fails = []


def check(name, cond, extra=''):
    print(('OK   ' if cond else 'FALLA'), name, extra if not cond else '')
    if not cond:
        fails.append(name)


def make_server(zip_bytes, sums_text):
    holder = {}

    class H(BaseHTTPRequestHandler):
        def log_message(self, *a):
            pass

        def do_GET(self):
            if self.headers.get('Authorization') != 'Bearer token-de-prueba':
                self.send_response(404); self.end_headers(); return
            port = holder['port']
            if self.path.startswith('/repos/u/r/releases'):
                body = json.dumps([{
                    'tag_name': 'v99.0.0', 'prerelease': False, 'draft': False, 'body': 'Novedades de prueba', 'html_url': 'http://x',
                    'assets': [
                        {'name': 'stagedeck-windows-x64.zip', 'size': len(zip_bytes), 'url': f'http://127.0.0.1:{port}/asset/0'},
                        {'name': 'SHA256SUMS.txt', 'size': len(sums_text), 'url': f'http://127.0.0.1:{port}/sums/0'},
                    ]}]).encode()
            elif self.path == '/asset/0':
                body = zip_bytes
            elif self.path == '/sums/0':
                body = sums_text.encode()
            else:
                self.send_response(404); self.end_headers(); return
            self.send_response(200)
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    srv = ThreadingHTTPServer(('127.0.0.1', 0), H)
    holder['port'] = srv.server_address[1]
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    return srv, holder['port']


def scenario(name, good_hash):
    print(f'\n== {name}')
    tmp = tempfile.mkdtemp(prefix='sd-upd-e2e-')
    inst = os.path.join(tmp, 'instalada')
    os.makedirs(inst)
    for f in ('stagedeck.exe', 'stagedeck-mcp.exe'):
        shutil.copy(os.path.join(BIN, f), os.path.join(inst, f))
    old_hash = hashlib.sha256(open(os.path.join(inst, 'stagedeck.exe'), 'rb').read()).hexdigest()
    # «Versión nueva»: otro ejecutable cualquiera con el nombre de la app, más un archivo extra.
    new_exe = open(os.path.join(BIN, 'stagedeck-audiotest.exe'), 'rb').read()
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, 'w', zipfile.ZIP_DEFLATED) as z:
        z.writestr('stagedeck.exe', new_exe)
        z.writestr('extra.txt', 'dato nuevo')
    zbytes = buf.getvalue()
    real = hashlib.sha256(zbytes).hexdigest()
    srv, port = make_server(zbytes, f"{real if good_hash else '0' * 64}  stagedeck-windows-x64.zip\n")
    os.makedirs(os.path.join(tmp, 'StageDeck'))
    json.dump({'repo': 'u/r', 'token': 'token-de-prueba', 'include_prereleases': False, 'auto_check': False, 'api_base': f'http://127.0.0.1:{port}'},
              open(os.path.join(tmp, 'StageDeck', 'actualizaciones.json'), 'w'))
    env = dict(os.environ, USERPROFILE=tmp)
    app = subprocess.Popen([os.path.join(inst, 'stagedeck.exe'), '--headless'], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    mcp = None
    try:
        info = os.path.join(tmp, 'StageDeck', 'mcp.json')
        for _ in range(100):
            if os.path.exists(info):
                break
            time.sleep(0.1)
        mcp = subprocess.Popen([os.path.join(inst, 'stagedeck-mcp.exe')], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, encoding='utf-8')
        n = [0]

        def call(method, args=None):
            n[0] += 1
            mcp.stdin.write(json.dumps({'jsonrpc': '2.0', 'id': n[0], 'method': 'tools/call', 'params': {'name': method, 'arguments': args or {}}}) + '\n')
            mcp.stdin.flush()
            r = json.loads(mcp.stdout.readline())['result']
            t = r['content'][0]['text']
            try:
                return r['isError'], json.loads(t)
            except Exception:
                return r['isError'], t

        def wait_state(states, secs=40):
            end = time.time() + secs
            while time.time() < end:
                err, st = call('update_status')
                if st['state'] in states:
                    return st
                time.sleep(0.3)
            return st

        err, st = call('update_status')
        check('estado inicial', not err and st['state'] == 'idle' and st['token_configured'] and st['can_install_here'], str(st))
        call('update_check')
        st = wait_state(['available', 'error'])
        check('detecta la versión nueva', st['state'] == 'available' and st['new_version'] == '99.0.0', str(st))
        call('update_download')
        st = wait_state(['ready_to_install', 'error'])
        if good_hash:
            check('descarga y verifica', st['state'] == 'ready_to_install', str(st))
            err, r = call('update_apply')
            check('update_apply', not err and r.get('restarting'), str(r))
            exe = os.path.join(inst, 'stagedeck.exe')
            ok = False
            for _ in range(100):
                if os.path.exists(exe) and hashlib.sha256(open(exe, 'rb').read()).hexdigest() == hashlib.sha256(new_exe).hexdigest():
                    ok = True
                    break
                time.sleep(0.3)
            check('el ejecutable se sustituyó', ok)
            check('llegó el archivo extra', os.path.exists(os.path.join(inst, 'extra.txt')))
            prev = os.path.join(tmp, 'StageDeck', 'version-anterior', 'stagedeck.exe')
            check('la versión anterior se conserva', os.path.exists(prev) and hashlib.sha256(open(prev, 'rb').read()).hexdigest() == old_hash)
            check('la app antigua terminó', app.wait(timeout=15) is not None)
        else:
            check('rechaza una descarga con la huella equivocada', st['state'] == 'error' and 'huella' in json.dumps(st['detail'], ensure_ascii=False), str(st))
            check('no se descargó nada instalable', not os.path.exists(os.path.join(tmp, 'StageDeck', 'descargas', 'nueva')))
            err, r = call('update_apply')
            check('update_apply sin descarga falla', err, str(r))
            exe = os.path.join(inst, 'stagedeck.exe')
            check('el ejecutable sigue igual', hashlib.sha256(open(exe, 'rb').read()).hexdigest() == old_hash)
    finally:
        for p in (mcp, app):
            try:
                if p:
                    p.kill()
            except Exception:
                pass
        srv.shutdown()
        time.sleep(1.0)
        shutil.rmtree(tmp, ignore_errors=True)


scenario('actualización correcta', True)
scenario('descarga corrupta', False)
print()
print('RESULTADO:', 'TODO OK' if not fails else f'{len(fails)} fallos: {fails}')
sys.exit(1 if fails else 0)
