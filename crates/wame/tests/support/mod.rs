pub mod fixture;

// Each integration-test binary compiles this module. Workflow tests call it;
// binaries that do not would otherwise fail `-D dead_code`.
#[allow(dead_code)]
pub mod repo_files;
