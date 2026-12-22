"""Make ./prof-seeded for breakdown.py: 800 distinct (hard-linked) WAV tracks, 67 albums with
1400x1400 covers, a local library, volume 0."""
import json, os, shutil, wave
import numpy as np
from PIL import Image
S = os.path.dirname(os.path.abspath(__file__)); M = os.path.join(S, 'media')
P = os.path.join(S, 'prof-seeded'); shutil.rmtree(P, ignore_errors=True)
prof = os.path.join(P, 'config', 'profiles', 'default'); os.makedirs(prof)
noise = os.path.join(M, 'noise.wav')
rng = np.random.default_rng(1)
if not os.path.exists(noise):
    with wave.open(noise, 'wb') as w:
        w.setnchannels(2); w.setsampwidth(2); w.setframerate(44100)
        for _ in range(900):
            w.writeframes((rng.standard_normal(88200) * 3000).astype('<i2').tobytes())
covers = []
for a in range(67):
    c = os.path.join(M, f'cover{a:02}.jpg'); covers.append(c)
    if not os.path.exists(c):
        base = rng.integers(0, 255, (14, 14, 3), dtype=np.uint8)
        img = Image.fromarray(base).resize((1400, 1400), Image.BICUBIC)
        grain = rng.integers(-12, 12, (1400, 1400, 3))
        Image.fromarray(np.clip(np.asarray(img, dtype=np.int16) + grain, 0, 255).astype(np.uint8)).save(c, quality=88)
q = []
for i in range(800):
    f = os.path.join(M, f't{i:03}.wav')
    if not os.path.exists(f): os.link(noise, f)
    q.append(dict(path=f, album_id=f'alb{i//12}', title=f'Test title {i}', artist=f'Artist {i%90}', album=f'Album {i//12}', duration=900, khz=44100, bitrate=1411, track_number=i%12+1, disc_number=1, artists=[f'Artist {i%90}']))
albums = [dict(id=f'alb{a}', title=f'Album {a}', artist=f'Artist {a%90}', genre='Test', year=2020, cover_path=covers[a]) for a in range(67)]
json.dump(dict(root_paths=[M], tracks=q, albums=albums), open(os.path.join(P, 'config', 'library.json'), 'w'))
json.dump(dict(version=1, queue=q, current_queue_index=3, progress_secs=5, shuffle_order=[], shuffle_enabled=False), open(os.path.join(prof, 'queue_state.json'), 'w'))
json.dump(dict(music_directory=[M], discord_presence=False, auto_check_updates=False, audio_analysis=False, yt_auto_refresh=False, autoradio=False, volume=0.0, active_source='Local', source_explicitly_set=True, crossfade_seconds=0), open(os.path.join(P, 'config', 'config.json'), 'w'))
print('ok')
