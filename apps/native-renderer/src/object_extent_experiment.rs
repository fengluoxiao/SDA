//! Offline, codec-independent two-input extent prototype. Never shipped.
//! Inspired by extended-source covariance rendering; not a reproduction of
//! the 2023 paper, whose full algorithm has not been obtained.
use crate::{convolution, directional::Direction, hrtf::NativeHrtfSet, spatial, vbap};
use rustfft::{FftPlanner, num_complex::Complex64 as C};
use serde_json::{Value, json};

const FFT: usize = 4096;
const TAPS: usize = 2048;
const DELAY: usize = 128;
const BLOCK: usize = convolution::DEFAULT_PARTITION;
const IMPULSE_FRAMES: usize = 16_384;
type Pair = [Vec<f32>; 2];
type Spectrum = [Vec<C>; 2];

#[path = "short_extent_compensation.rs"]
mod short_compensation;

#[derive(Clone, Copy, Default)]
struct Covariance { left: f64, right: f64, cross: C }

impl Covariance {
    fn add(&mut self, h: [C; 2], weight: f64) {
        self.left += h[0].norm_sqr() * weight;
        self.right += h[1].norm_sqr() * weight;
        self.cross += h[0] * h[1].conj() * weight;
    }
}

/// Positive Hermitian square root followed by a unitary centre-HRTF basis.
/// F F^H = S for independent unit-power inputs. At zero extent the first
/// column is the centre HRTF and the second column vanishes. No eigenvector
/// ordering is needed when the two eigenvalues approach one another.
fn factor(s: Covariance, center: [C; 2]) -> [[C; 2]; 2] {
    let det = (s.left * s.right - s.cross.norm_sqr()).max(0.0).sqrt();
    let denominator = (s.left + s.right + 2.0 * det).max(0.0).sqrt();
    if denominator < 1e-20 { return [[C::default(); 2]; 2]; }
    let a = (s.left + det) / denominator;
    let b = (s.right + det) / denominator;
    let c = s.cross / denominator;
    let norm = (center[0].norm_sqr() + center[1].norm_sqr()).sqrt();
    let u = if norm > 1e-20 { center.map(|v| v / norm) }
        else { [C::new(1.0, 0.0), C::default()] };
    // Retain each ear's centre phase in BOTH columns. The conjugated
    // orthogonal basis alone reverses the common measured arrival time in
    // column two; a short causal FIR then discards the desired diffuse energy.
    // This phase choice is still unitary, so the target covariance is unchanged.
    let phase = |index:usize| {
        let magnitude=center[index].norm();
        if magnitude>1e-20 {center[index]/magnitude}
        else if norm>1e-20 {center[1-index]/center[1-index].norm()}
        else {C::new(1.0,0.0)}
    };
    let v = [-phase(0)*u[1].norm(),phase(1)*u[0].norm()];
    [u, v].map(|column| [column[0] * a + column[1] * c,
        column[0] * c.conj() + column[1] * b])
}

fn spectrum(pair: &Pair) -> Spectrum {
    let plan = FftPlanner::new().plan_fft_forward(FFT);
    std::array::from_fn(|ear| {
        let mut bins = vec![C::default(); FFT];
        assert!(pair[ear].len() <= FFT);
        for (bin, &sample) in bins.iter_mut().zip(&pair[ear]) { bin.re = f64::from(sample); }
        plan.process(&mut bins);
        bins
    })
}

fn impulse_spectrum(pair:&Pair)->Spectrum {
    // Fold a long causal response onto exactly the analytical frequency grid;
    // this retains the allpass tail instead of truncating it to one FFT block.
    let folded:Pair=std::array::from_fn(|ear| {
        let mut out=vec![0.0;FFT];
        for(i,&sample)in pair[ear].iter().enumerate(){out[i%FFT]+=sample;}
        out
    });
    spectrum(&folded)
}

fn single_input_covariance(h:&Spectrum)->Vec<Covariance> {
    (0..FFT/2+1).map(|k|{
        let mut s=Covariance::default();s.add([h[0][k],h[1][k]],1.0);s
    }).collect()
}

/// Same nine-point geometry as the existing footprint, but the reference
/// assumes mutually uncorrelated sub-sources. This is an explicit model choice,
/// not ground truth for a recording or an inferred property of an instrument.
fn points(d: Direction) -> Vec<([f32; 3], f64)> {
    let mut result = vec![(d.position, 1.0 / 3.0)];
    for (az, el, radius) in [(-0.5,0.0,1.0),(0.5,0.0,1.0),
        (0.0,-0.5,1.0),(0.0,0.5,1.0),
        (-0.5,0.0,1.0-d.depth*0.5),(0.5,0.0,1.0-d.depth*0.5),
        (-0.5,0.0,1.0+d.depth*0.5),(0.5,0.0,1.0+d.depth*0.5)] {
        result.push((spatial::footprint_direction(d.position,
            az*d.width/radius, el*d.height/radius), 1.0 / 12.0));
    }
    result
}

struct Model {
    target: Vec<Covariance>,
    legacy: Pair,
    filters: [Pair; 2],
    discarded_energy_fraction: f64,
    factor_error: f64,
}

impl Model {
    fn prepare(set: &NativeHrtfSet, d: Direction) -> Self {
        let set = &set.diagnostic_legacy_extent();
        assert!(d.diffuse == 0.0 && !d.horizontal_only);
        let solver = vbap::VbapSolver::with_layout(vbap::LayoutId::Dolby7_1_4);
        let pair = |direction: Direction| {
            let gains = solver.pan(spatial::head_relative_adm(direction.position, direction.head), 0.0);
            let (l,r) = set.directional_dry_compact(direction, solver.layout(), gains,
                [0.0; vbap::MAX_BUS_COUNT]).unwrap();
            [l,r]
        };
        let center_direction = Direction { width:0.0, height:0.0, depth:0.0, ..d };
        let center_pair = pair(center_direction);
        let center = spectrum(&center_pair);
        let legacy = pair(d);
        let mut target = vec![Covariance::default(); FFT/2+1];
        for (position, weight) in points(d) {
            let h = spectrum(&pair(Direction { position, ..center_direction }));
            for k in 0..target.len() { target[k].add([h[0][k],h[1][k]], weight); }
        }
        if d.width == 0.0 && d.height == 0.0 {
            let first = std::array::from_fn(|ear| {
                assert!(center_pair[ear].len() + DELAY <= TAPS);
                let mut taps = vec![0.0; TAPS];
                taps[DELAY..DELAY+center_pair[ear].len()].copy_from_slice(&center_pair[ear]);
                taps
            });
            return Self { target, legacy, filters:[first,[vec![0.0;TAPS],vec![0.0;TAPS]]],
                discarded_energy_fraction:0.0, factor_error:0.0 };
        }
        let mut bins: [[Vec<C>; 2]; 2] = std::array::from_fn(|_| std::array::from_fn(|_| vec![C::default();FFT]));
        let mut factor_error = 0.0_f64;
        for k in 0..target.len() {
            let f = factor(target[k], [center[0][k],center[1][k]]);
            let mut reconstructed = Covariance::default();
            for column in f { reconstructed.add(column,1.0); }
            let scale = (target[k].left+target[k].right).max(1e-20);
            factor_error = factor_error.max(((reconstructed.left-target[k].left).abs()
                +(reconstructed.right-target[k].right).abs()
                +(reconstructed.cross-target[k].cross).norm())/scale);
            let delay = C::from_polar(1.0,-std::f64::consts::TAU*k as f64*DELAY as f64/FFT as f64);
            for column in 0..2 { for ear in 0..2 {
                let value = f[column][ear]*delay;
                bins[column][ear][k] = if k==0 || k==FFT/2 { C::new(value.re,0.0) } else { value };
                if k>0 && k<FFT/2 { bins[column][ear][FFT-k]=value.conj(); }
            }}
        }
        let inverse = FftPlanner::new().plan_fft_inverse(FFT);
        let (mut discarded,mut total) = (0.0,0.0);
        let filters = bins.map(|column| column.map(|mut bins| {
            inverse.process(&mut bins);
            for (i,sample) in bins.iter().enumerate() {
                let e=(sample.re/FFT as f64).powi(2);total+=e;
                if i>=TAPS {discarded+=e;}
            }
            bins[..TAPS].iter().map(|s|(s.re/FFT as f64)as f32).collect()
        }));
        Self { target, legacy, filters, discarded_energy_fraction:discarded/total.max(1e-30), factor_error }
    }

    fn covariance(&self, delays: Option<[usize;2]>) -> Vec<Covariance> {
        let h = self.filters.each_ref().map(spectrum);
        (0..FFT/2+1).map(|k| {
            let mut s = Covariance::default();
            let a = [h[0][0][k],h[0][1][k]];
            let b = [h[1][0][k],h[1][1][k]];
            if let Some(delays)=delays {
                let d=decorrelator_response(delays,k as f64/FFT as f64);
                s.add([a[0]+b[0]*d,a[1]+b[1]*d],1.0);
            } else {s.add(a,1.0);s.add(b,1.0);}
            s
        }).collect()
    }
}

struct Allpass { data:Vec<f32>, cursor:usize }
impl Allpass {
    fn next(&mut self,x:f32)->f32 {
        let delayed=self.data[self.cursor];
        let y=delayed-0.5*x;
        self.data[self.cursor]=x+0.5*y;
        self.cursor=(self.cursor+1)%self.data.len();
        y
    }
}
fn decorrelator(delays:[usize;2])->[Allpass;2] {
    delays.map(|n|Allpass{data:vec![0.0;n],cursor:0})
}
fn decorrelator_response(delays:[usize;2],normalized_frequency:f64)->C {
    delays.into_iter().map(|n| {
        let z=C::from_polar(1.0,-std::f64::consts::TAU*normalized_frequency*n as f64);
        (z-0.5)/(C::new(1.0,0.0)-z*0.5)
    }).product()
}

/// Two ordinary native partitioned convolvers with private excitation histories.
/// All storage is prepared before process(); no file access or allocation in it.
struct Renderer {
    convolvers:[convolution::StereoPartitionedConvolver;2],
    allpass:[Allpass;2],
    second:Vec<f32>,
    outputs:[Pair;2],
}
impl Renderer {
    fn new(filters:&[Pair;2],delays:[usize;2])->Self {
        Self { convolvers:filters.each_ref().map(|pair|
            convolution::StereoPartitionedConvolver::new(&pair[0],&pair[1],BLOCK).unwrap()),
            allpass:decorrelator(delays),second:vec![0.0;BLOCK],
            outputs:std::array::from_fn(|_|[vec![0.0;BLOCK],vec![0.0;BLOCK]]) }
    }
    fn process(&mut self,input:&[f32],left:&mut[f32],right:&mut[f32]) {
        assert_eq!(input.len(),BLOCK);
        for (out,&x)in self.second.iter_mut().zip(input) {
            let a=self.allpass[0].next(x);*out=self.allpass[1].next(a);
        }
        for (index,x)in [input,self.second.as_slice()].into_iter().enumerate() {
            let [l,r]=&mut self.outputs[index];
            // The native API adds its completed block to the caller's buffers.
            l.fill(0.0);r.fill(0.0);
            self.convolvers[index].process_block(x,l,r).unwrap();
        }
        for i in 0..BLOCK {
            left[i]=self.outputs[0][0][i]+self.outputs[1][0][i];
            right[i]=self.outputs[0][1][i]+self.outputs[1][1][i];
        }
    }
}

fn impulse(filters:&[Pair;2],delays:[usize;2])->Pair {
    let mut renderer=Renderer::new(filters,delays);
    let mut result=[vec![0.0;IMPULSE_FRAMES],vec![0.0;IMPULSE_FRAMES]];
    let [left,right]=&mut result;
    for start in (0..IMPULSE_FRAMES).step_by(BLOCK) {
        let mut input=[0.0;BLOCK];if start==0 {input[0]=1.0;}
        renderer.process(&input,&mut left[start..start+BLOCK],&mut right[start..start+BLOCK]);
    }
    result
}

fn transient(pair:&Pair)->Value {
    let energy:Vec<_>=pair[0].iter().zip(&pair[1]).map(|(&l,&r)|f64::from(l).powi(2)+f64::from(r).powi(2)).collect();
    let total=energy.iter().sum::<f64>();
    let centroid=energy.iter().enumerate().map(|(i,e)|i as f64*e).sum::<f64>()/total.max(1e-30);
    let quantile=|fraction:f64| {let mut sum=0.0;energy.iter().position(|e|{sum+=e;sum>=total*fraction}).unwrap_or(0)};
    // process_block returns the completed current input block synchronously.
    // Its streaming scheduling budget is not a second delay in this offline IR.
    json!({"energy":total,"centroidMs":centroid/48.0,
        "p05Ms":quantile(0.05)as f64/48.0,
        "p95Ms":quantile(0.95)as f64/48.0,
        "tailAfter20msFraction":energy[960..].iter().sum::<f64>()/total.max(1e-30)})
}

/// Fixed ERB-spaced bands. IC is complex band-averaged coherence, not IACC,
/// perceived source width, or a localization/listening score.
fn bands(actual:&[Covariance],target:&[Covariance])->Value {
    let erb=|hz:f64|21.4*(1.0+0.00437*hz).log10();
    let hz=|erb:f64|(10.0_f64.powf(erb/21.4)-1.0)/0.00437;
    let mut rows=Vec::new();
    for band in 0..24 {
        let low=hz(erb(200.0)+(erb(15000.0)-erb(200.0))*band as f64/24.0);
        let high=hz(erb(200.0)+(erb(15000.0)-erb(200.0))*(band+1)as f64/24.0);
        let sum=|data:&[Covariance]| {
            let mut s=Covariance::default();
            for(k,bin)in data.iter().enumerate() {
                let f=k as f64*48000.0/FFT as f64;
                if f>=low && f<high {s.left+=bin.left;s.right+=bin.right;s.cross+=bin.cross;}
            }
            s
        };
        let a=sum(actual);let t=sum(target);
        let ic=|s:Covariance|s.cross.norm()/(s.left*s.right).max(1e-30).sqrt();
        let il=|s:Covariance|10.0*(s.left.max(1e-30)/s.right.max(1e-30)).log10();
        let sd=[10.0*(a.left.max(1e-30)/t.left.max(1e-30)).log10(),
            10.0*(a.right.max(1e-30)/t.right.max(1e-30)).log10()];
        rows.push(json!({"lowHz":low,"highHz":high,"powerErrorDb":sd,
            "coherenceError":ic(a)-ic(t),"targetCoherence":ic(t),"actualCoherence":ic(a),"ildErrorDb":il(a)-il(t)}));
    }
    let power=rows.iter().flat_map(|r|r["powerErrorDb"].as_array().unwrap()).map(|v|v.as_f64().unwrap().powi(2)).sum::<f64>();
    let coherence=rows.iter().map(|r|r["coherenceError"].as_f64().unwrap().abs()).sum::<f64>()/24.0;
    json!({"powerRmsDb":(power/48.0).sqrt(),"meanAbsoluteCoherenceError":coherence,"bands":rows})
}

fn base(position:[f32;3])->Direction {
    Direction { position,head:None,width:0.0,height:0.0,depth:0.0,diffuse:0.0,
        horizontal_only:false,perceptual_width:true }
}

#[test]
fn covariance_factor_matches_independent_inputs_including_rank_one_and_equal_eigenvalues() {
    for inputs in [[C::new(1.0,0.3),C::new(0.4,-0.2)], [C::default();2]] {
        for extra in [0.0,0.01,1.0,10.0] {
            let mut target=Covariance::default();target.add(inputs,1.0);
            target.left+=extra;target.right+=extra;
            let f=factor(target,inputs);let mut result=Covariance::default();
            for column in f {result.add(column,1.0);}
            let scale=(target.left+target.right).max(1.0);
            assert!((result.left-target.left).abs()<1e-12*scale);
            assert!((result.right-target.right).abs()<1e-12*scale);
            assert!((result.cross-target.cross).norm()<1e-12*scale);
        }
    }
}

#[test]
fn both_factor_columns_follow_a_common_measurement_delay() {
    let mut s=Covariance::default();s.add([C::new(1.0,0.0),C::new(0.5,0.0)],0.5);
    s.add([C::new(0.3,0.0),C::new(0.9,0.0)],0.5);
    let reference=factor(s,[C::new(1.0,0.0),C::new(0.5,0.0)]);
    for phase in [-2.7,-0.1,0.7,2.3] {
        let delay=C::from_polar(1.0,phase);
        let shifted=factor(s,[delay,delay*0.5]);
        for column in 0..2 {for ear in 0..2 {
            assert!((shifted[column][ear]-reference[column][ear]*delay).norm()<1e-12);
        }}
    }
}

#[test]
fn allpass_native_impulse_matches_analytic_transfer_and_preserves_energy() {
    for delays in [[23,71],[71,197],[149,379]] {
        let mut stages=decorrelator(delays);let mut bins=vec![C::default();IMPULSE_FRAMES];
        for(i,bin)in bins.iter_mut().enumerate() {
            let a=stages[0].next(if i==0 {1.0}else{0.0});bin.re=f64::from(stages[1].next(a));
        }
        let energy=bins.iter().map(|v|v.norm_sqr()).sum::<f64>();
        assert!((energy-1.0).abs()<1e-6);
        FftPlanner::new().plan_fft_forward(IMPULSE_FRAMES).process(&mut bins);
        for k in (0..IMPULSE_FRAMES/2).step_by(17) {
            assert!((bins[k]-decorrelator_response(delays,k as f64/IMPULSE_FRAMES as f64)).norm()<1e-6);
        }
    }
}

#[test]
fn point_source_remains_the_original_hrtf_with_only_the_declared_fixed_delay() {
    let set=NativeHrtfSet::synthetic(24,96,768).unwrap();
    let model=Model::prepare(&set,base([0.3,1.0,0.2]));
    assert!(model.filters[1].iter().flatten().all(|v|*v==0.0));
    let actual=impulse(&model.filters,[23,71]);
    for ear in 0..2 {for i in 0..IMPULSE_FRAMES {
        let expected=i.checked_sub(DELAY).and_then(|i|model.legacy[ear].get(i)).copied().unwrap_or(0.0);
        assert!((actual[ear][i]-expected).abs()<2e-7,"point response changed at {ear}/{i}");
    }}
}

#[test]
fn native_two_branch_state_is_private_to_each_object() {
    let set=NativeHrtfSet::synthetic(24,96,768).unwrap();
    let model=Model::prepare(&set,Direction{width:60.0,height:20.0,..base([0.3,1.0,0.2])});
    let mut excited=Renderer::new(&model.filters,[71,197]);
    let mut silent=Renderer::new(&model.filters,[71,197]);
    let(mut l,mut r)=(vec![0.0;BLOCK],vec![0.0;BLOCK]);
    for block in 0..12 {
        let mut input=[0.0;BLOCK];if block==0 {input[0]=1.0;}
        excited.process(&input,&mut l,&mut r);
        assert!(l.iter().chain(&r).all(|v|v.is_finite()));
        silent.process(&[0.0;BLOCK],&mut l,&mut r);
        assert!(l.iter().chain(&r).all(|v|*v==0.0));
    }
}

#[test]
#[ignore="explicit extended-object prototype sweep; requires SDA_EXTENT_EXPERIMENT_DIR"]
fn measured_two_input_extent_experiment() {
    let directory=std::path::PathBuf::from(std::env::var_os("SDA_EXTENT_EXPERIMENT_DIR").unwrap());
    assert!(directory.is_dir());
    let manifest=std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/hrtf/apple-hrtfhq-v1/hrtf-dense/hrtf-set.json");
    let set=NativeHrtfSet::load_calibrated(&manifest).unwrap();
    let mut rows=Vec::new();
    for (name,position)in [("front",[0.0,1.0,0.0]),("left",[-1.0,0.0,0.0]),
        ("rear",[0.0,-1.0,0.0]),("upper",[0.0,0.5,0.8660254]),("lower",[0.0,0.5,-0.8660254])] {
        for width in [30.0,60.0,90.0] {for height in [0.0,30.0] {
            let direction=Direction{width,height,depth:0.25,..base(position)};
            let model=Model::prepare(&set,direction);
            assert!(model.factor_error<1e-10);
            let legacy=spectrum(&model.legacy);
            let legacy_cov=single_input_covariance(&legacy);
            let reference_filters=[model.legacy.clone(),[vec![0.0;TAPS],vec![0.0;TAPS]]];
            let reference_transient=transient(&impulse(&reference_filters,[23,71]));
            let mut variants=Vec::new();
            for delays in [[23,71],[71,197],[149,379]] {
                let response=impulse(&model.filters,delays);
                let t=transient(&response);
                let actual=impulse_spectrum(&response);
                let f=model.filters.each_ref().map(spectrum);
                let(mut error,mut reference)=(0.0,0.0);
                for k in 0..FFT/2+1 {for ear in 0..2 {
                    let h=f[0][ear][k]+f[1][ear][k]*decorrelator_response(delays,k as f64/FFT as f64);
                    error+=(actual[ear][k]-h).norm_sqr();reference+=h.norm_sqr();
                }}
                let analytic_error=(error/reference.max(1e-30)).sqrt();
                assert!(analytic_error<1e-5,"native/analytic transfer mismatch: {analytic_error}");
                variants.push(json!({"delays":delays,"mono":bands(&single_input_covariance(&actual),&model.target),
                    "nativeAnalyticRelativeError":analytic_error,
                    "transient":t,"addedCentroidMs":t["centroidMs"].as_f64().unwrap()-reference_transient["centroidMs"].as_f64().unwrap()}));
            }
            rows.push(json!({"position":name,"widthDegrees":width,"heightDegrees":height,"depth":0.25,
                "baseline":bands(&legacy_cov,&model.target),"baselineTransient":reference_transient,
                "independentInputs":bands(&model.covariance(None),&model.target),
                "discardedFilterEnergyFraction":model.discarded_energy_fraction,
                "factorRelativeError":model.factor_error,"variants":variants}));
        }}
    }
    let result=json!({"baseline":crate::BUILD_REVISION,"manifest":manifest,"fftSize":FFT,"filterTaps":TAPS,
        "extraFilterDelaySamples":DELAY,"sampleRate":48000,"scenes":rows,
        "scope":"Test-only independently designed two-input covariance factorization, inspired by extended-source research; not a paper reproduction. Reference is nine uncorrelated point sub-sources using the existing footprint geometry. Independent-input and mono-derived allpass results are separate. Native impulse rendering; no user audio or playback integration. Band coherence is not IACC or perceived width."});
    std::fs::write(directory.join("two-input-extent.json"),serde_json::to_vec_pretty(&result).unwrap()).unwrap();
}
