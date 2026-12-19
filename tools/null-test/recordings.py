# SPDX-License-Identifier: AGPL-3.0-only
"""Makes pairs of recordings with a different tone, for `docs/tone-trace.md`. Needs NumPy.
  python tools/null-test/recordings.py <folder>"""
import numpy as np, struct, sys, os
def wav(p,x,fs):
    x=np.asarray(x,'<f4'); d=x.tobytes()
    open(p,'wb').write(b'RIFF'+struct.pack('<I',36+len(d))+b'WAVEfmt '+struct.pack('<IHHIIHH',16,3,1,fs,fs*4,4,32)+b'data'+struct.pack('<I',len(d))+d)
fs=48000; n=fs*12; out=sys.argv[1]; os.makedirs(out,exist_ok=True)
f=np.fft.rfftfreq(n,1/fs); lf=np.log2(np.maximum(f,1))
def shape(db,seed,voiced):
    r=np.random.default_rng(seed)
    X=np.fft.rfft(r.standard_normal(n))
    pink=-3.0*(lf-np.log2(1000))
    x=np.fft.irfft(X*10**((np.clip(pink,-30,12)+db)/20),n)
    if voiced: # bursts with pauses, as speech has
        t=np.arange(n)/fs; x*=np.clip(np.sin(2*np.pi*1.7*t)*2+0.6,0.02,1)
    return 0.1*x/np.sqrt(np.mean(x**2))
bump=lambda hz,db,oc: db*np.exp(-0.5*((lf-np.log2(hz))/oc)**2)
shelf=lambda hz,db,oc: db/(1+np.exp(-(lf-np.log2(hz))/oc))
curves={
 'voice': (bump(180,5,.6)+bump(2800,-6,.7)+shelf(7000,7,.35), True),
 'full-mix': (shelf(5000,-5,.5)+bump(90,4,.7)+bump(400,-3,.5), False),
 'drums': (bump(60,8,.4)+bump(350,-9,.6)+bump(4500,6,.8), False),
 'bass-synth': (bump(50,-6,.5)+bump(110,7,.35)+bump(800,-5,1.0), False),
 'custom-max': (bump(120,10,.25)+bump(700,-12,.2)+bump(2200,9,.18)+bump(6000,-10,.3)+shelf(11000,8,.2), False),
}
for i,(name,(db,v)) in enumerate(curves.items()):
    wav(f'{out}/{name}-reference.wav',shape(db,10+i,v),fs); wav(f'{out}/{name}-target.wav',shape(0*db,50+i,v),fs)
