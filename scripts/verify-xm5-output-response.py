"""Offline comparison of native output with two public XM5 measurement curves."""
import argparse
import cmath
import csv
import hashlib
import json
import math
from pathlib import Path
import struct

parser=argparse.ArgumentParser(description=__doc__)
parser.add_argument('impulse',type=Path)
parser.add_argument('report',type=Path)
args=parser.parse_args()
repo=Path(__file__).resolve().parents[1]
profile=json.loads((repo/'apps/native-renderer/assets/sony-wh1000xm5/profile.json').read_text())
rate=profile['sampleRate']
def coefficients(band):
    f,q,g=band['frequency'],band['q'],band['gainDb']
    a=10**(g/40);w=math.tau*f/rate;c=math.cos(w);alpha=math.sin(w)/(2*q);beta=2*math.sqrt(a)*alpha
    if band['type']=='peaking':return [1+alpha*a,-2*c,1-alpha*a,1+alpha/a,-2*c,1-alpha/a]
    return [a*((a+1)-(a-1)*c+beta),2*a*((a-1)-(a+1)*c),a*((a+1)-(a-1)*c-beta),
            (a+1)+(a-1)*c+beta,-2*((a-1)+(a+1)*c),(a+1)+(a-1)*c-beta]
stages=[coefficients(b) for b in profile['bands']]
def transfer(f):
    z=cmath.exp(-1j*math.tau*f/rate)
    return 10**(profile['preampDb']/20)*math.prod((b0+b1*z+b2*z*z)/(a0+a1*z+a2*z*z) for b0,b1,b2,a0,a1,a2 in stages)
def fft(values):
    n=len(values)
    if n==1:return values
    a=fft(values[::2]);b=fft(values[1::2]);result=[0j]*n
    for k in range(n//2):
        v=cmath.exp(-1j*math.tau*k/n)*b[k]
        result[k]=a[k]+v;result[k+n//2]=a[k]-v
    return result
data=args.impulse.read_bytes()
pcm=struct.unpack('<'+str(len(data)//4)+'f',data)
left,right=fft(list(pcm[::2])),fft(list(pcm[1::2]))
n=len(left)
assert n==8192 and all(math.isfinite(x) for x in pcm)
delta=[];ear_delta=[];frequencies=[]
for k in range(1,n//2):
    f=k*rate/n
    if not 20<=f<=20000:continue
    expected=transfer(f)
    delta.append(abs(left[k]-expected)/max(abs(expected),1e-15))
    ear_delta.append(abs(right[k]/left[k]-0.7*cmath.exp(-1j*math.tau*f*17/rate)))
    frequencies.append(f)
assert max(delta)<2e-4, max(delta)
assert max(ear_delta)<2e-5,max(ear_delta)
assert max(abs(h) for h in left[:n//2+1])<=1.0001
def interpolate_native(f):
    k=f*n/rate;i=int(k);t=k-i
    return abs(left[i])*(1-t)+abs(left[i+1])*t
def shape_rms(values):
    mean=sum(values)/len(values)
    return math.sqrt(sum((v-mean)**2 for v in values)/len(values))
fixtures=[]
for label in ['oratory','rtings']:
    path=repo/'scripts/test/fixtures/sony-wh1000xm5'/f'{label}.csv'
    assert hashlib.sha256(path.read_bytes()).hexdigest()==profile['sourceSha256'][label+'.csv']
    rows=[r for r in csv.DictReader(path.open()) if 80<=float(r['frequency'])<=5000]
    before=[float(r['error_smoothed']) for r in rows]
    after=[e+20*math.log10(interpolate_native(float(r['frequency']))) for r,e in zip(rows,before)]
    old,new=shape_rms(before),shape_rms(after)
    assert new<=old*.7,(label,old,new)
    fixtures.append(dict(source=label,frequencyRangeHz=[80,5000],frequencyPoints=len(rows),
                         beforeShapeRmsDb=old,afterShapeRmsDb=new,ratio=new/old))
result=dict(passed=True,algorithm=profile['algorithm'],sampleRate=rate,frames=n,
            maximumNativeAnalyticRelativeTransferError=max(delta),maximumDelayedEarTransferError=max(ear_delta),
            maximumResponseGainDb=20*math.log10(max(abs(h) for h in left[:n//2+1])),
            fixedPreampDb=profile['preampDb'],extraDelayFrames=0,measurements=fixtures,
            impulseSha256=hashlib.sha256(data).hexdigest(),deviceListeningVerified=False,
            scope='native fixed stereo EQ impulse and public measurement spectral shape; not perceived spatial width or user calibration')
args.report.write_text(json.dumps(result,indent=2)+'\n',encoding='utf-8')
print(json.dumps(result,indent=2))
