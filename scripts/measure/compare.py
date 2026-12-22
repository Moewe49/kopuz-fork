"""Mean per phase over runs of breakdown.py: python compare.py old-r1,old-r2 new-r1,new-r2"""
import json,sys
def load(l):
    r=json.load(open(f'run-{l}.json'))['phases']; o={}
    for ph,d in r.items():
        w=[p for p in d['procs'] if p['kind']!='app']; g=lambda k,f:sum(p[f] for p in w if p['kind']==k)
        o[ph]=[sum(p['cpu'] for p in w)]+[g(k,'cpu') for k in('browser','gpu-process','renderer','util:network')]+[sum(p[f] for p in w) for f in('priv','pws','ws')]+[g('gpu-process','priv'),d['stats']['layout_s'],sum(p['cpu'] for p in d['procs'] if p['kind']=='app')]
    return o
print('phase        build  cpu   brow  gpu   rend  net  | priv privWS  ws | gpuPriv layout/s app')
A=[load(x) for x in sys.argv[1].split(',')];B=[load(x) for x in sys.argv[2].split(',')]
for ph in A[0]:
    for n,R in(('alt',A),('neu',B)):
        m=[sum(r[ph][i] for r in R)/len(R) for i in range(11)]
        print(f'{ph:<15} {n}  '+' '.join(f'{x:6.1f}' for x in m),'  runs cpu',[round(r[ph][0],1) for r in R],'ws',[round(r[ph][6]) for r in R])
