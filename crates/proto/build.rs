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
    // Which fields hold a number and which a message, for `within_bounds`.
    let files = descriptors.file.iter();
    let messages: Vec<_> = files.flat_map(|file| &file.message_type).collect();
    let mut table = String::from("pub(crate) static MESSAGES: &[(&str, &[(u32, Holds)])] = &[\n");
    for message in &messages {
        assert!(
            message.nested_type.is_empty(),
            "no number in it is looked at"
        );
        table += &format!("(\"{}\", &[", message.name());
        for field in &message.field {
            let of = field.type_name().trim_start_matches(".moose.v1.");
            let holds = match field.r#type.unwrap_or_default() {
                4 => "Holds::Number".to_owned(),
                11 => {
                    let at = messages.iter().position(|m| m.name() == of);
                    format!("Holds::Message({})", at.expect("a message of this package"))
                }
                _ => continue,
            };
            table += &format!("({}, {holds}), ", field.number());
        }
        table += "]),\n";
    }
    table += "];\n";
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR")?);
    std::fs::write(out.join("numbers.rs"), table)?;
    prost_build::Config::new()
        // Much larger than the other answers.
        .boxed(".moose.v1.Response.result.host_state")
        // Nearly every frame is an answer: boxed, each would cost an allocation.
        .enum_attribute(
            ".moose.v1.ServerFrame.frame",
            "#[allow(clippy::large_enum_variant)]",
        )
        // Nearly every content is a text, by far the largest: likewise.
        .enum_attribute(
            ".moose.v1.Content.kind",
            "#[allow(clippy::large_enum_variant)]",
        )
        .compile_fds(descriptors)?;
    Ok(())
}
