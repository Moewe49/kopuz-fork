# Clicks on tray menu items: WM_COMMAND to the tray window, the message muda gets from a real click.
u.IsWindowVisible.argtypes=[W.HWND]; u.IsWindowVisible.restype=W.BOOL
u.PostMessageW.argtypes=[W.HWND,W.UINT,W.WPARAM,W.LPARAM]
u.GetClassNameW.argtypes=[W.HWND,W.LPWSTR,C.c_int]
def allw():
    out=[];T=C.WINFUNCTYPE(W.BOOL,W.HWND,W.LPARAM)
    def f(x,_):
        p=W.DWORD();u.GetWindowThreadProcessId(W.HWND(x),C.byref(p));b=C.create_unicode_buffer(99);u.GetClassNameW(x,b,99)
        if p.value==pid: out.append((x,b.value))
        return True
    u.EnumDesktopWindows(desk,T(f),0);return out
u.EnumDesktopWindows.argtypes=[W.HANDLE,C.c_void_p,W.LPARAM]
tw=[x for x,n in allw() if n=='tray_icon_app']; print('tray windows',tw)
alive=lambda: psutil.pid_exists(pid) and psutil.Process(pid).status()!='zombie'
def send(i): u.PostMessageW(tw[0],0x111,i,0)
TI='''((document.querySelector('[class*="__active-queue-item"]')||{textContent:''}).textContent.match(/Short \\d+?(?=A|$)/)||['?'])[0]'''
if tw:
    first=None
    for i in range(1000,1060):
        v=bool(u.IsWindowVisible(h)); send(i); time.sleep(.35)
        if not alive(): print('quit at id',i); break
        if bool(u.IsWindowVisible(h))!=v: first=i; break
    print('toggle id',first,'visible now',bool(u.IsWindowVisible(h)))
    if first is None: print('RESULT no menu item reacts; alive',alive())
    else:
        send(first); time.sleep(2); print('toggle again -> visible',bool(u.IsWindowVisible(h)))
        s0=click(STATE); send(first+1); time.sleep(2); print('play:',s0,'->',click(STATE))
        a=click(TI); send(first+2); time.sleep(3); b=click(TI); send(first+3); time.sleep(3); print('next/prev:',a,'->',b,'->',click(TI))
        n=len(hwnds()); send(first+4); time.sleep(5); m=len(hwnds()); send(first+4); time.sleep(3); print('mini windows',n,'->',m,'->',len(hwnds()))
        send(first); time.sleep(2); print('hidden',not u.IsWindowVisible(h)); send(first+5); time.sleep(4); print('quit from tray -> alive',alive())
