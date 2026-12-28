//! Maintainer tool: write a precomputed per-ear diffuse-field FIR into one or
//! more HRTF manifests. This runs while preparing assets or importing a
//! personal profile, never while opening a song.

use sda_native_renderer::hrtf::NativeHrtfSet;
use std::{env, fs, path::PathBuf};

fn main() {
    let mut print_only = false;
    let paths = env::args_os()
        .skip(1)
        .filter(|argument| {
            if argument == "--print" {
                print_only = true;
                false
            } else {
                true
            }
        })
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    if paths.is_empty() {
        eprintln!("usage: prepare_diffuse_field_filter <hrtf-set.json> [hrtf-set.json ...]");
        std::process::exit(2);
    }
    for path in paths {
        let raw = fs::read(&path).unwrap_or_else(|error| {
            panic!("cannot read {}: {error}", path.display());
        });
        let manifest: serde_json::Value = serde_json::from_slice(&raw).unwrap_or_else(|error| {
            panic!("cannot parse {}: {error}", path.display());
        });
        let declared = manifest.pointer("/processing/diffuseField");
        let publisher_equalized = declared
            .and_then(|field| field.get("state"))
            .and_then(serde_json::Value::as_str)
            == Some("publisher-equalized")
            || (declared.is_none()
                && manifest
                    .pointer("/source/name")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|name| name.contains("SADIE II")));
        if publisher_equalized {
            println!("skip publisher-equalized {}", path.display());
            continue;
        }
        if print_only {
            let filter = NativeHrtfSet::precompute_diffuse_field_filter(&path)
                .unwrap_or_else(|error| panic!("cannot prepare {}: {error}", path.display()));
            println!(
                "{}",
                serde_json::to_string(&filter).expect("filter metadata is serializable")
            );
        } else {
            NativeHrtfSet::write_precomputed_diffuse_field_filter(&path)
                .unwrap_or_else(|error| panic!("cannot prepare {}: {error}", path.display()));
            println!("prepared {}", path.display());
        }
    }
}
