"""Make ./prof-short: 40 tracks of 10 s with word-timed lyrics, tray on. Run seed_ui.py first."""
import json,os,shutil,wave
import numpy as np
S=os.path.dirname(os.path.abspath(__file__));M=os.path.join(S,'media-short');os.makedirs(M,exist_ok=True)
P=os.path.join(S,'prof-short');shutil.rmtree(P,ignore_errors=True);shutil.copytree(os.path.join(S,'prof-seeded'),P)
q=[]
for i in range(40):
    f=os.path.join(M,f's{i:02}.wav')
    if not os.path.exists(f):
        with wave.open(f,'wb') as w: w.setnchannels(2);w.setsampwidth(2);w.setframerate(44100);w.writeframes((np.random.randn(44100*2*10)*3000).astype('<i2').tobytes())
    with open(f[:-3]+'lrc','w') as l:
        for t in range(0,10,2): l.write(f'[00:{t:02}.00]'+' '.join(f'<00:{t:02}.{k*20:02}>wort{k}' for k in range(5))+'\n')
    q.append(dict(path=f,album_id='alb0',title=f'Short {i}',artist='A',album='Album 0',duration=10,khz=44100,bitrate=1411,track_number=i+1,disc_number=1,artists=['A']))
c=json.load(open(P+'/config/config.json'));c['music_directory']=[M];c['close_to_tray']=True;json.dump(c,open(P+'/config/config.json','w'))
l=json.load(open(P+'/config/library.json'));l['root_paths']=[M];l['tracks']=q;json.dump(l,open(P+'/config/library.json','w'))
json.dump(dict(version=1,queue=q,current_queue_index=0,progress_secs=0,shuffle_order=[],shuffle_enabled=False),open(P+'/config/profiles/default/queue_state.json','w'))
