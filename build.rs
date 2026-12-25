// SPDX-License-Identifier: CC-BY-NC-SA-4.0
fn main() {
    if std::env::var_os("CARGO_FEATURE_CUDA").is_some() {
        println!("cargo:rerun-if-changed=cuda/erasure.cu");
        println!("cargo:rerun-if-env-changed=KAGI_CUDA_ARCH");
        let mut build = cc::Build::new();
        build
            .cuda(true)
            .cudart("shared")
            .files(["cuda/erasure.cu", "cuda/montecarlo.cu"])
            .flag("-O3");
        if let Ok(arches) = std::env::var("KAGI_CUDA_ARCH") {
            for arch in arches.split(',') {
                assert!(arch.len() >= 2 && arch.bytes().all(|b| b.is_ascii_digit()));
                build.flag(format!("-gencode=arch=compute_{arch},code=sm_{arch}"));
            }
            // Keep PTX for forward compatibility on newer NVIDIA devices.
            let arch = arches.rsplit(',').next().expect("CUDA architecture");
            build.flag(format!("-gencode=arch=compute_{arch},code=compute_{arch}"));
        }
        build.compile("keyspace_cuda");
        println!("cargo:rerun-if-changed=cuda/montecarlo.cu");
        println!("cargo:rustc-link-lib=cudart");
    }
    if std::env::var_os("CARGO_FEATURE_HIP").is_some() {
        println!("cargo:rerun-if-env-changed=ROCM_PATH");
        println!("cargo:rerun-if-env-changed=KAGI_HIP_ARCH");
        println!("cargo:rerun-if-env-changed=KAGI_HIP_DEVICE_LIB_PATH");
        let rocm = std::env::var("ROCM_PATH").unwrap_or_else(|_| "/opt/rocm".into());
        let mut build = cc::Build::new();
        build
            .cpp(true)
            .compiler(format!("{rocm}/bin/hipcc"))
            .files(["hip/erasure.hip.cpp", "hip/montecarlo.hip.cpp"])
            .flag("-O3")
            .flag("-fPIC");
        if let Ok(path) = std::env::var("KAGI_HIP_DEVICE_LIB_PATH") {
            build.flag(format!("--rocm-device-lib-path={path}"));
        }
        if let Ok(arch) = std::env::var("KAGI_HIP_ARCH") {
            for arch in arch.split(',') {
                assert!(arch.starts_with("gfx") && arch.bytes().all(|b| b.is_ascii_alphanumeric()));
                build.flag(format!("--offload-arch={arch}"));
            }
        }
        build.compile("kagi_hip");
        println!("cargo:rerun-if-changed=hip/erasure.hip.cpp");
        println!("cargo:rerun-if-changed=hip/montecarlo.hip.cpp");
        println!("cargo:rustc-link-search=native={rocm}/lib");
        println!("cargo:rustc-link-lib=amdhip64");
    }
    if std::env::var_os("CARGO_FEATURE_OPENCL").is_some() {
        cc::Build::new()
            .cpp(true)
            .file("native/opencl.cpp")
            .flag("-O3")
            .compile("kagi_opencl");
        println!("cargo:rerun-if-changed=native/opencl.cpp");
        println!("cargo:rustc-link-lib=OpenCL");
    }
}
