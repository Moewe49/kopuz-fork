"""Measure one Kopuz build on an invisible desktop with a throwaway profile (Windows).

usage: python scenario.py <path-to-kopuz.exe> <label> [seconds-per-phase] [cdp-port]

Never touches the real profile: KOPUZ_DATA_DIR points at a copy of ./prof-seeded
(make it with seed.py). Exes from before KOPUZ_DATA_DIR existed would open the real
profile, so only measure builds that contain crates/config/src/app_dirs.rs.
Play/pause go through this instance's own WebView (DevTools port), never media
keys or SMTC, which would also hit a Kopuz the user is running.
Output: one line per phase (idle, playing, paused, paused-min, playing-min) from measure.ps1.
"""
import ctypes as C, ctypes.wintypes as W, os, shutil, subprocess, sys, time
S=os.path.dirname(os.path.abspath(__file__)); exe=os.path.abspath(sys.argv[1]); label=sys.argv[2]; sec=sys.argv[3] if len(sys.argv)>3 else '25'
u=C.WinDLL('user32',use_last_error=True); k=C.WinDLL('kernel32',use_last_error=True)
u.CreateDesktopW.restype=W.HANDLE; u.CreateDesktopW.argtypes=[W.LPCWSTR,W.LPCWSTR,C.c_void_p,W.DWORD,W.DWORD,C.c_void_p]
u.SetThreadDesktop.argtypes=[W.HANDLE]; u.ShowWindow.argtypes=[W.HWND,C.c_int]; u.IsIconic.argtypes=[W.HWND]
class SI(C.Structure): _fields_=[('cb',W.DWORD),('r',W.LPWSTR),('desk',W.LPWSTR),('title',W.LPWSTR)]+[(n,W.DWORD) for n in 'x y xs ys xc yc fa fl'.split()]+[('sw',W.WORD),('cbr',W.WORD),('r2',C.c_void_p),('i',W.HANDLE),('o',W.HANDLE),('e',W.HANDLE)]
class PI(C.Structure): _fields_=[('hp',W.HANDLE),('ht',W.HANDLE),('pid',W.DWORD),('tid',W.DWORD)]
name='KopuzMeasure-'+label; desk=u.CreateDesktopW(name,None,None,0,0x10000000,None); assert desk,C.get_last_error()
assert u.SetThreadDesktop(desk),C.get_last_error()
prof=os.path.join(S,'run-'+label); shutil.rmtree(prof,ignore_errors=True); shutil.copytree(os.path.join(S,'prof-seeded'),prof); os.makedirs(os.path.join(prof,'tmp'))
port=sys.argv[4] if len(sys.argv)>4 else '9301'
os.environ['WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS']='--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --remote-debugging-port='+port
os.environ.update(KOPUZ_DATA_DIR=prof,TEMP=prof+r'\tmp',TMP=prof+r'\tmp',HTTPS_PROXY='http://127.0.0.1:9',HTTP_PROXY='http://127.0.0.1:9',NO_PROXY='127.0.0.1,localhost')
si=SI(); si.cb=C.sizeof(SI); si.desk='WinSta0\\'+name; pi=PI()
k.CreateProcessW.argtypes=[W.LPCWSTR,W.LPWSTR,C.c_void_p,C.c_void_p,W.BOOL,W.DWORD,C.c_void_p,W.LPCWSTR,C.POINTER(SI),C.POINTER(PI)]
assert k.CreateProcessW(exe,None,None,None,False,0,None,prof,C.byref(si),C.byref(pi)),C.get_last_error()
pid=pi.pid
def ps(*a): return subprocess.run(['powershell','-NoProfile','-ExecutionPolicy','Bypass','-File',*a],capture_output=True,text=True).stdout.strip()
def hwnds():
    out=[]; T=C.WINFUNCTYPE(W.BOOL,W.HWND,W.LPARAM)
    def f(h,_):
        p=W.DWORD(); u.GetWindowThreadProcessId(W.HWND(h),C.byref(p)); b=C.create_unicode_buffer(99); u.GetWindowTextW(W.HWND(h),b,99)
        if p.value==pid and u.IsWindowVisible(W.HWND(h)) and b.value: out.append((h,b.value))
        return True
    u.EnumDesktopWindows.argtypes=[W.HANDLE,T,W.LPARAM]; u.EnumDesktopWindows(desk,T(f),0); return out
def M(n): print(ps(os.path.join(S,'measure.ps1'),'-RootPid',str(pid),'-Seconds',sec,'-Label',f'{label} {n}'),flush=True)
import json, urllib.request, websocket
JS="""(()=>{const t=document.querySelector('[tabindex="0"]')||document.body;t.dispatchEvent(new KeyboardEvent('keydown',{key:' ',code:'Space',bubbles:true}));return 'sent'})()"""
STATE="""[...document.querySelectorAll('button[aria-label],button[title]')].map(b=>b.getAttribute('aria-label')||b.title).filter(x=>/play|paus|wiederg/i.test(x)).slice(0,3).join('/')"""
def cdp(expr):
    pages=json.load(urllib.request.urlopen('http://127.0.0.1:'+port+'/json',timeout=5))
    pg=[p for p in pages if p.get('type')=='page'][0]
    ws=websocket.create_connection(pg['webSocketDebuggerUrl'],timeout=5,suppress_origin=True)
    ws.send(json.dumps({'id':1,'method':'Runtime.evaluate','params':{'expression':expr,'returnByValue':True}}))
    r=json.loads(ws.recv()); ws.close(); return r.get('result',{}).get('result',{}).get('value')
def media(a):
    if a!='list': cdp(JS)
    time.sleep(1); print('   ',a,'->',cdp(STATE),flush=True)
try:
    time.sleep(28); w=hwnds(); print('windows',w,flush=True); assert w
    h=w[0][0]
    M('idle'); media('play'); time.sleep(8); media('list'); M('playing'); media('pause'); time.sleep(6); M('paused')
    u.ShowWindow(h,6); time.sleep(8); print('iconic',u.IsIconic(h)); M('paused-min'); media('play'); time.sleep(8); M('playing-min')
finally: subprocess.run(['taskkill','/PID',str(pid),'/T','/F'],capture_output=True)
