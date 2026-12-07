//! Explicit host investigation; no audio device and no PCM files.
fn main() {
    std::thread::Builder::new().stack_size(32*1024*1024)
        .spawn(sda_native_renderer::mix_parity_probe::run_joc_scene_stage_ablation)
        .unwrap().join().unwrap();
}
