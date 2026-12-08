mod builder;
mod corpus;
mod layer_block_order;
mod malformed;
mod merged_recovery;
mod metadata_resources;
mod proptests;
mod resource_limits;
mod roundtrip;
mod tree;

#[cfg(feature = "corpus")]
fn corpus_dir(sub: &str) -> std::path::PathBuf {
    let root = std::env::var_os("CRAFT_PSD_CORPUS")
        .map_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus"), std::path::PathBuf::from);
    root.join(sub)
}

#[test]
fn tests_build_with_the_test_support_feature() {
    const { assert!(cfg!(feature = "test-support")) };
    let file = psd_format::testgen::small(psd_format::Version::Psd, psd_format::Compression::Raw);
    assert_eq!(file.header.version, psd_format::Version::Psd);
    let _sample: fn(u32, u32, u32, bool) -> u8 = psd_format::fixtures::sample;
}
