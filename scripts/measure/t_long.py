# Run through breakdown.py --test, see its header.
exec(open(os.path.join(S,'t_advance.py')).read().split('toggle(); watch')[0])
TT='''([...document.querySelectorAll("*")].filter(e=>!e.children.length&&/^Short \\d+$/.test(e.textContent)&&!e.closest("#rightbar-root")).pop()||{}).textContent+"|"+document.visibilityState'''
toggle(); u.ShowWindow(h,6); time.sleep(330); watch('minimized >5.5min',65)
