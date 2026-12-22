# Run through breakdown.py --test, see its header.
print('tab', click("(()=>{const b=[...document.querySelectorAll('#rightbar-root button')].find(e=>/lyrics/i.test(e.textContent));b&&b.click();return !!b})()"))
time.sleep(4); toggle(); time.sleep(4)
print('words', click("document.querySelectorAll('[data-cs]').length"))
measure('lyr-playing'); toggle(); time.sleep(5)
click("window.__n=0;(function(){const o=window.requestAnimationFrame;window.requestAnimationFrame=f=>{window.__n++;return o.call(window,f)}})()"); time.sleep(5); print('rAF/s paused', click("window.__n")/5)
measure('lyr-paused'); toggle(); u.ShowWindow(h,6); time.sleep(24); measure('lyr-playing-min')
u.ShowWindow(h,9); time.sleep(3); print('active line after restore', click("[...document.querySelectorAll('[id*=\"lyrics-\"]')].filter(e=>e.className.includes('font-bold')).length"))
