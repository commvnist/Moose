//! Compiles the .proto files with protox (pure Rust), so no protoc binary is
//! needed to build.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let protos: Vec<_> = std::fs::read_dir("proto/moose/v1")?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<Result<_, _>>()?;
    // Watch the folder too, so an added file triggers a rebuild.
    println!("cargo:rerun-if-changed=proto/moose/v1");
    for path in &protos {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    let descriptors = protox::compile(&protos, ["proto"])?;
    prost_build::Config::new()
        // Much larger than the other answers.
        .boxed(".moose.v1.Response.result.host_state")
        .compile_fds(descriptors)?;
    Ok(())
}
