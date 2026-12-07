fn main() -> Result<(),String> {
    let path=std::env::args().nth(1).ok_or("HRTF manifest required")?;
    let report=sda_native_renderer::audit_reference_meter(&path)?;
    println!("{}",serde_json::to_string_pretty(&report).map_err(|e|e.to_string())?);
    Ok(())
}
