#!/usr/bin/env python3
"""Host investigation of raw core PCM, independent of JOC reconstruction/HRTF.

Only numerical receipts persist. Both decoders' PCM stays in stdout pipes and
process memory. Nothing runs at import, opening or playback startup in the app.
"""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import struct
import subprocess

import numpy as np
from scipy.signal import correlate, correlation_lags


def align(a,b):
    lag_axis=correlation_lags(len(a),len(b))
    values=correlate(a,b,method="fft")
    use=np.abs(lag_axis)<=4096
    return int(lag_axis[use][np.argmax(values[use])])


def stats(a,b):
    aa=float(a@a);bb=float(b@b);ab=float(a@b)
    if min(aa,bb)<1e-20:return {"silent":True,"maxAbsoluteError":float(np.max(np.abs(a-b)))}
    gain=ab/bb
    return {"correlation":ab/np.sqrt(aa*bb),"maxAbsoluteError":float(np.max(np.abs(a-b))),
            "nativeRmsDbfs":float(10*np.log10(aa/len(a))),"referenceRmsDbfs":float(10*np.log10(bb/len(b))),
            "normalizedRmsError":float(np.linalg.norm(a-b)/np.sqrt(bb)),
            "fittedFixedGainDb":float(20*np.log10(gain)) if gain>0 else None,
            "fittedResidualRelativeDb":float(20*np.log10(max(np.linalg.norm(a-gain*b)/np.sqrt(aa),1e-30)))}


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--ffmpeg",type=Path,required=True);p.add_argument("--work-dir",type=Path,required=True)
    p.add_argument("--output",type=Path,required=True);p.add_argument("--units",type=int,default=250)
    p.add_argument("files",nargs="+",type=Path);args=p.parse_args()
    if args.output.exists():p.error("choose a fresh output receipt")
    root=Path(__file__).resolve().parents[1];work=args.work_dir.resolve();work.mkdir(parents=True,exist_ok=False)
    shutil.copyfile(Path(__file__).with_name("eac3-core-probe.rs"),work/"main.rs")
    (work/"Cargo.toml").write_text('[package]\nname="sda-eac3-core-probe"\nversion="0.1.0"\nedition="2024"\n[workspace]\n[[bin]]\nname="eac3-core-probe"\npath="main.rs"\n[dependencies]\n'
        +f'eac3={{path={json.dumps((root/"harletty-bridge/eac3").as_posix())}}}\nserde_json="1"\n[profile.dev]\nopt-level=2\n')
    subprocess.run(["cargo","+1.98.0-x86_64-pc-windows-msvc","build","--offline","--manifest-path",str(work/"Cargo.toml")],check=True)
    probe=work/"target/debug/eac3-core-probe.exe"
    test=np.random.default_rng(103420).normal(size=48000)
    delayed=np.r_[np.zeros(640),test*0.5]
    assert align(delayed,test)==640
    assert stats(delayed[640:],test)["fittedResidualRelativeDb"]<-250
    version=subprocess.check_output([str(args.ffmpeg),"-version"],text=True).splitlines()[0]
    report={"referenceVersion":version,"referenceSha256":hashlib.sha256(args.ffmpeg.read_bytes()).hexdigest(),
        "probeSha256":hashlib.sha256(probe.read_bytes()).hexdigest(),"pcmPersisted":False,"applicationIntegration":False,
        "referenceOptions":["native eac3","drc_scale=0","preserve source sample rate","5.1(side) PCM"],
        "sourceCommit":subprocess.check_output(["git","rev-parse","HEAD"],cwd=root,text=True).strip(),
        "decoderSourceHashes":{f.relative_to(root/"harletty-bridge/eac3").as_posix():hashlib.sha256(f.read_bytes()).hexdigest() for f in sorted((root/"harletty-bridge/eac3/src").rglob("*.rs"))},"cases":[]}
    for file in args.files:
        raw=subprocess.check_output([str(probe),str(file),str(args.units)],timeout=300)
        assert raw[:8]==b"SDACORE1";header_size=struct.unpack_from("<Q",raw,8)[0]
        info=json.loads(raw[16:16+header_size]);assert info["sampleRate"]==48000
        native=np.frombuffer(raw[16+header_size:],dtype="<f4").reshape(len(info["channels"]),info["frames"]).astype(np.float64)
        duration=info["frames"]/info["sampleRate"]
        reference_raw=subprocess.check_output([str(args.ffmpeg),"-hide_banner","-loglevel","error","-drc_scale","0","-c:a","eac3","-i",str(file),"-t",str(duration),"-map","0:a:0","-vn","-sn","-dn","-c:a","pcm_f32le","-f","f32le","pipe:1"],timeout=120)
        order=["FrontLeft","FrontRight","Center","LFE","SurroundLeft","SurroundRight"]
        assert len(info["channels"])==len(order)
        reference=np.frombuffer(reference_raw,dtype="<f4").reshape(-1,6).astype(np.float64).T
        assert reference.shape[1]==info["frames"] and np.isfinite(reference).all()
        lag=align(native[info["channels"].index("FrontLeft")],reference[0])
        nstart=max(lag,0);rstart=max(-lag,0);length=min(native.shape[1]-nstart,reference.shape[1]-rstart)
        rows=[]
        for channel in info["channels"]:
            a=native[info["channels"].index(channel),nstart:nstart+length]
            b=reference[order.index(channel),rstart:rstart+length]
            rows.append({"channel":channel,**stats(a,b)})
        case={"file":file.name,"inputSha256":hashlib.sha256(file.read_bytes()).hexdigest(),"decoded":info,
            "commonLagSamples":lag,"secondsCompared":length/48000,"channels":rows}
        report["cases"].append(case);args.output.write_text(json.dumps(report,indent=2)+"\n")
        print(json.dumps({"file":file.name,"lag":lag,"minimumCorrelation":min(v["correlation"] for v in rows if "correlation" in v)}),flush=True)


if __name__=="__main__":main()
