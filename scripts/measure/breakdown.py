"""Per-process WebView2 breakdown of one Kopuz build on an invisible desktop (Windows).

First: python seed_ui.py (800 tracks with covers), python seed_short.py (10 s tracks for the t_*.py tests).
Copy this folder out of the checkout before running: profiles and media are written next to it.

measure: python breakdown.py <exe> <label> <port> --css <checkout>/crates/kopuz/assets --page library --rightbar
test:    ... --prof prof-short --test t_tray.py      (every tray menu item)
         ... --prof prof-short --test t_advance.py   (next song on time: visible, minimized, tray)
         ... --prof prof-short --test t_long.py      (same after 5.5 min minimized)
         ... --prof prof-short --test t_lyrics.py    (word lyrics: playing, paused, minimized)
compare: python compare.py old-r1,old-r2 new-r1,new-r2

--css is needed because a plain cargo build does not bundle the stylesheets (dx does).
WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS (--flags) is added to the app's own arguments, it does not replace them.
Safe like scenario.py: throwaway profile via KOPUZ_DATA_DIR, volume 0, driven only through its own DevTools port.
"""
import argparse, base64, ctypes as C, ctypes.wintypes as W, json, os, shutil, subprocess, sys, time, urllib.request
import psutil, websocket

ap = argparse.ArgumentParser()
ap.add_argument('exe'); ap.add_argument('label'); ap.add_argument('port')
ap.add_argument('--sec', type=float, default=20)
ap.add_argument('--flags', default='')
ap.add_argument('--page', default='home')
ap.add_argument('--rightbar', action='store_true')
ap.add_argument('--hwoff', action='store_true')
ap.add_argument('--tray', action='store_true', help='add hidden-to-tray phase (window hidden)')
ap.add_argument('--phases', default='idle,playing,paused,paused-min,playing-min')
ap.add_argument('--settle', type=float, default=8)
ap.add_argument('--shot', action='store_true')
ap.add_argument('--css', default='', help='dir with the app CSS; a plain cargo build has no bundled assets, so inject it')
ap.add_argument('--prof', default='prof-seeded')
ap.add_argument('--test', default='')
ap.add_argument('--pre', default="[...document.querySelectorAll('button')].find(e=>/maybe later|sp.ter/i.test(e.textContent))?.click()", help='JS evaluated after the CSS, before settling')
A = ap.parse_args()
S = os.path.dirname(os.path.abspath(__file__)); exe = os.path.abspath(A.exe); label = A.label; port = A.port
u = C.WinDLL('user32', use_last_error=True); k = C.WinDLL('kernel32', use_last_error=True)
u.CreateDesktopW.restype = W.HANDLE; u.CreateDesktopW.argtypes = [W.LPCWSTR, W.LPCWSTR, C.c_void_p, W.DWORD, W.DWORD, C.c_void_p]
u.SetThreadDesktop.argtypes = [W.HANDLE]; u.ShowWindow.argtypes = [W.HWND, C.c_int]; u.IsIconic.argtypes = [W.HWND]
class SI(C.Structure): _fields_ = [('cb', W.DWORD), ('r', W.LPWSTR), ('desk', W.LPWSTR), ('title', W.LPWSTR)] + [(n, W.DWORD) for n in 'x y xs ys xc yc fa fl'.split()] + [('sw', W.WORD), ('cbr', W.WORD), ('r2', C.c_void_p), ('i', W.HANDLE), ('o', W.HANDLE), ('e', W.HANDLE)]
class PI(C.Structure): _fields_ = [('hp', W.HANDLE), ('ht', W.HANDLE), ('pid', W.DWORD), ('tid', W.DWORD)]
name = 'KopuzMeasure-' + label; desk = u.CreateDesktopW(name, None, None, 0, 0x10000000, None); assert desk, C.get_last_error()
assert u.SetThreadDesktop(desk), C.get_last_error()
prof = os.path.join(S, 'run-' + label); shutil.rmtree(prof, ignore_errors=True); shutil.copytree(os.path.join(S, A.prof), prof); os.makedirs(os.path.join(prof, 'tmp'))
if A.hwoff:
    cp = os.path.join(prof, 'config', 'config.json'); c = json.load(open(cp)); c['hardware_acceleration'] = False; json.dump(c, open(cp, 'w'))
os.environ['WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS'] = f'--remote-debugging-port={port} {A.flags}'.strip()
os.environ.update(KOPUZ_DATA_DIR=prof, TEMP=prof + r'\tmp', TMP=prof + r'\tmp', HTTPS_PROXY='http://127.0.0.1:9', HTTP_PROXY='http://127.0.0.1:9', NO_PROXY='127.0.0.1,localhost')
si = SI(); si.cb = C.sizeof(SI); si.desk = 'WinSta0\\' + name; pi = PI()
k.CreateProcessW.argtypes = [W.LPCWSTR, W.LPWSTR, C.c_void_p, C.c_void_p, W.BOOL, W.DWORD, C.c_void_p, W.LPCWSTR, C.POINTER(SI), C.POINTER(PI)]
assert k.CreateProcessW(exe, None, None, None, False, 0, None, prof, C.byref(si), C.byref(pi)), C.get_last_error()
pid = pi.pid

def hwnds():
    out = []; T = C.WINFUNCTYPE(W.BOOL, W.HWND, W.LPARAM)
    def f(h, _):
        p = W.DWORD(); u.GetWindowThreadProcessId(W.HWND(h), C.byref(p)); b = C.create_unicode_buffer(99); u.GetWindowTextW(W.HWND(h), b, 99)
        if p.value == pid and u.IsWindowVisible(W.HWND(h)) and b.value: out.append((h, b.value))
        return True
    u.EnumDesktopWindows.argtypes = [W.HANDLE, T, W.LPARAM]; u.EnumDesktopWindows(desk, T(f), 0); return out

class CDP:
    def __init__(self):
        pages = json.load(urllib.request.urlopen(f'http://127.0.0.1:{port}/json', timeout=5))
        self.targets = [(p.get('type'), p.get('url', '')[:60]) for p in pages]
        pg = [p for p in pages if p.get('type') == 'page' and 'youtube' not in p.get('url', '')][0]
        self.ws = websocket.create_connection(pg['webSocketDebuggerUrl'], timeout=15, suppress_origin=True)
        self.n = 0
    def call(self, method, **params):
        self.n += 1
        self.ws.send(json.dumps({'id': self.n, 'method': method, 'params': params}))
        while True:
            r = json.loads(self.ws.recv())
            if r.get('id') == self.n:
                return r.get('result', {})
    def js(self, expr):
        return self.call('Runtime.evaluate', expression=expr, returnByValue=True).get('result', {}).get('value')

def proc_kind(p):
    if p.pid == pid: return 'app'
    try: cl = p.cmdline()
    except psutil.Error: return '?'
    t = next((a[7:] for a in cl if a.startswith('--type=')), 'browser')
    sub = next((a.split('=', 1)[1] for a in cl if a.startswith('--utility-sub-type=')), '')
    if sub: t = 'util:' + sub.split('.')[0]
    if t == 'renderer' and '--extension-process' in cl: t = 'renderer-ext'
    return t

def tree():
    root = psutil.Process(pid)
    return [root] + root.children(recursive=True)

def snap():
    r = {}
    for p in tree():
        try:
            t = p.cpu_times(); m = p.memory_full_info()
            r[p.pid] = dict(kind=proc_kind(p), cpu=(t.user + t.system) * 1000, priv=m.private / 1048576, pws=m.uss / 1048576, ws=m.rss / 1048576)
        except psutil.Error:
            pass
    return r

METRICS = ('Nodes', 'JSHeapUsedSize', 'JSHeapTotalSize', 'LayoutCount', 'RecalcStyleCount', 'TaskDuration', 'ScriptDuration', 'LayoutDuration', 'Frames', 'JSEventListeners', 'Documents')
def metrics(cdp):
    return {m['name']: m['value'] for m in cdp.call('Performance.getMetrics').get('metrics', []) if m['name'] in METRICS}

PAGE = """(()=>{const i=[...document.images];return {vis:document.visibilityState,els:document.querySelectorAll('*').length,imgs:i.length,
imgMpx:+(i.reduce((s,x)=>s+x.naturalWidth*x.naturalHeight,0)/1e6).toFixed(2),anims:document.getAnimations().filter(a=>a.playState==='running').map(a=>a.animationName||a.transitionProperty||'?').slice(0,8)}})()"""

results = dict(label=label, flags=os.environ['WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS'], phases={})
def measure(phase):
    cdp = CDP()
    cdp.call('Performance.enable')
    m0 = metrics(cdp); a = snap(); t0 = time.time()
    time.sleep(A.sec)
    b = snap(); dt = time.time() - t0; m1 = metrics(cdp)
    page = cdp.js(PAGE); heap = cdp.call('Runtime.getHeapUsage')
    procs = []
    for q, v in b.items():
        v = dict(v); v['cpu'] = (v['cpu'] - a[q]['cpu']) / dt if q in a else 0.0; procs.append(v)
    procs.sort(key=lambda v: v['kind'])
    stats = dict(nodes=m1.get('Nodes'), heapUsedMB=heap.get('usedSize', 0) / 1048576, heapTotalMB=heap.get('totalSize', 0) / 1048576,
                 layout_s=(m1.get('LayoutCount', 0) - m0.get('LayoutCount', 0)) / dt, style_s=(m1.get('RecalcStyleCount', 0) - m0.get('RecalcStyleCount', 0)) / dt,
                 task_ms_s=(m1.get('TaskDuration', 0) - m0.get('TaskDuration', 0)) * 1000 / dt, listeners=m1.get('JSEventListeners'), **(page or {}))
    results['phases'][phase] = dict(procs=procs, stats=stats, targets=cdp.targets)
    wv = [p for p in procs if p['kind'] != 'app']
    print(f"== {label} {phase}: webview {len(wv)} procs | cpu {sum(p['cpu'] for p in wv):.1f} ms/s | priv {sum(p['priv'] for p in wv):.0f} MB | privWS {sum(p['pws'] for p in wv):.0f} MB | ws {sum(p['ws'] for p in wv):.0f} MB", flush=True)
    for p in procs:
        print(f"   {p['kind']:<22} cpu {p['cpu']:7.2f}  priv {p['priv']:7.1f}  privWS {p['pws']:7.1f}  ws {p['ws']:7.1f}")
    print('   ', ' '.join(f"{k}={round(v,2) if isinstance(v,float) else v}" for k, v in stats.items()), flush=True)
    if len(cdp.targets) > 1: print('    targets', cdp.targets)
    cdp.ws.close()

def click(js):
    c = CDP(); r = c.js(js); c.ws.close(); return r
SPACE = """(()=>{const t=document.querySelector('[tabindex="0"]')||document.body;t.dispatchEvent(new KeyboardEvent('keydown',{key:' ',code:'Space',bubbles:true}));return 'sent'})()"""
STATE = """[...document.querySelectorAll('button[aria-label],button[title]')].map(b=>b.getAttribute('aria-label')||b.title).filter(x=>/play|paus|wiederg/i.test(x)).slice(0,3).join('/')"""

def toggle():
    click(SPACE); time.sleep(1); print('    toggle ->', click(STATE), flush=True)

try:
    time.sleep(25); w = hwnds(); print('windows', w, flush=True); assert w
    h = w[0][0]
    if A.css:
        css = ''.join(open(os.path.join(S, A.css, f), encoding='utf-8').read() for f in ('main.css', 'themes.css', 'tailwind.css', 'reduced-animations.css'))
        print('css', click("(()=>{const l=[...document.querySelectorAll('link[rel=stylesheet]')].map(x=>x.getAttribute('href').slice(-60)+':'+(x.sheet?'ok':'missing'));const s=document.createElement('style');s.textContent=" + json.dumps(css) + ";document.head.appendChild(s);return l})()"))
        time.sleep(3)
    if A.pre:
        print('pre', click(A.pre)); time.sleep(3)
    if A.page == 'library':
        print('nav', click("""(()=>{const b=[...document.querySelectorAll('button,a,div[role=button]')].find(e=>/^(library|bibliothek|mediathek)$/i.test(e.textContent.trim()));if(b){b.click();return 'library'}return [...document.querySelectorAll('button')].map(e=>e.textContent.trim()).filter(Boolean).slice(0,30)})()"""))
        time.sleep(3)
    if A.rightbar:
        print('rightbar', click("""(()=>{const b=[...document.querySelectorAll('button')].find(e=>e.querySelector('i.fa-list,i.fa-list-ul,i.fa-bars-staggered,i.fa-list-music')||/queue|warteschlange/i.test((e.title||'')+(e.getAttribute('aria-label')||'')));if(b){b.click();return 'open '+(b.title||b.getAttribute('aria-label'))}return [...document.querySelectorAll('button')].map(e=>(e.title||e.getAttribute('aria-label')||'')+':'+(e.querySelector('i')?.className||'')).slice(0,60)})()"""))
        time.sleep(3)
    time.sleep(A.settle)
    if A.test: exec(open(os.path.join(S, A.test), encoding='utf-8').read()); A.phases = ''
    for ph in filter(None, A.phases.split(',')):
        if ph == 'playing': toggle(); time.sleep(8)
        if ph == 'paused': toggle(); time.sleep(6)
        if ph == 'paused-min': u.ShowWindow(h, 6); time.sleep(24); print('iconic', u.IsIconic(h))
        if ph == 'playing-min': toggle(); time.sleep(8)
        if ph == 'restored': u.ShowWindow(h, 9); time.sleep(8)
        if ph == 'tray': u.ShowWindow(h, 0); time.sleep(24)
        if ph == 'untray': u.ShowWindow(h, 5); time.sleep(8)
        measure(ph)
        if A.shot and not ph.endswith('min') and ph != 'tray':
            c = CDP(); d = c.call('Page.captureScreenshot', format='png').get('data'); c.ws.close()
            if d: open(os.path.join(S, f'shot-{label}-{ph}.png'), 'wb').write(base64.b64decode(d))
    cl = []
    for p in tree():
        try: cl.append((proc_kind(p), ' '.join(a for a in p.cmdline()[1:] if a.startswith(('--disable', '--enable', '--renderer', '--js-flags', '--remote-debugging', '--in-process', '--lang')))))
        except psutil.Error: pass
    results['cmdlines'] = cl
finally:
    json.dump(results, open(os.path.join(S, f'run-{label}.json'), 'w'), indent=1)
    subprocess.run(['taskkill', '/PID', str(pid), '/T', '/F'], capture_output=True)
