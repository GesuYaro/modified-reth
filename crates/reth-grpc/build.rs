//! Build script for compiling reth gRPC protobuf definitions.

fn main() {
    let descriptor_path =
        std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("descriptor.bin");

    tonic_prost_build::configure()
        .build_server(true)
        .build_client(true)
        .file_descriptor_set_path(descriptor_path)
        .compile_protos(&["src/proto/node.proto"], &["src/proto"])
        .unwrap();
}
