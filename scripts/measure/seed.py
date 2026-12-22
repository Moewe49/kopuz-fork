"""Make ./prof-seeded: 800-track queue on ./media/noise.flac, volume 0, offline-friendly config.
First: ffmpeg -f lavfi -i "anoisesrc=c=pink:r=44100:a=0.3:d=900" -ac 2 media/noise.flac
"""
import json,os,shutil
S=os.path.dirname(os.path.abspath(__file__)); P=os.path.join(S,'prof-seeded')
shutil.rmtree(P,ignore_errors=True); prof=os.path.join(P,'config','profiles','default'); os.makedirs(prof)
f=os.path.join(S,'media','noise.flac')
q=[dict(path=f,album_id=f'alb{i//12}',title=f'Test title {i}',artist=f'Artist {i%90}',album=f'Album {i//12}',duration=900,khz=44100,bitrate=900,track_number=i%12+1,disc_number=1,artists=[f'Artist {i%90}']) for i in range(800)]
json.dump(dict(version=1,queue=q,current_queue_index=3,progress_secs=5,shuffle_order=[],shuffle_enabled=False),open(os.path.join(prof,'queue_state.json'),'w'))
json.dump(dict(discord_presence=False,auto_check_updates=False,audio_analysis=False,yt_auto_refresh=False,autoradio=False,volume=0.0,active_source='Local',source_explicitly_set=True,crossfade_seconds=0),open(os.path.join(P,'config','config.json'),'w'))
