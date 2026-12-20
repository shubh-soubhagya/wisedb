//! `proto/wisedb.proto` se Rust code banata hai. `protoc` crate ke saath aata hai (system mein install nahi chahiye).

fn main() {
    let protoc = protoc_bin_vendored::protoc_bin_path().expect("vendored protoc nahi mila");
    // build script ka apna process: yahan env set karna surakshit hai (koi aur thread nahi).
    std::env::set_var("PROTOC", protoc);
    println!("cargo:rerun-if-changed=../../proto/wisedb.proto");
    tonic_prost_build::compile_protos("../../proto/wisedb.proto").expect("proto compile nahi hua");
}
