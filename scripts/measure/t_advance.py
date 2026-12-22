# Titles over time, visible / minimized / hidden, 10 s tracks.
TT='''((document.querySelector('[class*="__active-queue-item"]')||{textContent:''}).textContent.match(/Short \\d+?(?=A|$)/)||['?'])[0]+"|"+document.visibilityState'''
def watch(tag, secs):
    c=CDP(); last=None; t0=time.time(); ev=[]; vis=''
    while time.time()-t0<secs:
        v=c.js(TT) or '?|?'; ti,vis=v.rsplit('|',1)
        if ti!=last: ev.append((round(time.time()-t0,2),ti)); last=ti
        time.sleep(0.05)
    c.ws.close(); d=[round(b[0]-a[0],2) for a,b in zip(ev[1:],ev[2:])]
    print(tag,vis,'intervals',d,'last',last,flush=True)
toggle(); watch('visible',45)
u.ShowWindow(h,6); time.sleep(24); watch('minimized',65)
u.ShowWindow(h,9); time.sleep(3); watch('restored',15)
u.ShowWindow(h,0); time.sleep(24); watch('tray',45)
u.ShowWindow(h,5); time.sleep(3); watch('shown',5)
c=CDP(); d=c.call('Page.captureScreenshot',format='png').get('data'); c.ws.close(); open(os.path.join(S,f'shot-{label}-restored.png'),'wb').write(base64.b64decode(d))
