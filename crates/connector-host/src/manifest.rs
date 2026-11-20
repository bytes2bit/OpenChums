//! Manifest validation with the host's scanned package index (SPEC §11.3, ADR-0017).
use crate::errors::ValidationErrors;
use crate::package::{PackageEntry, PackageIndex};
use openchums_protocol::{ConnectorManifest, SemVer, manifest_validation};

pub use manifest_validation::parse_manifest;

/// Check manifest bytes, the package's files and this runtime's version.
pub fn validate_manifest(
    bytes: &[u8],
    package: &PackageIndex,
    runtime: &SemVer,
) -> Result<ConnectorManifest, ValidationErrors> {
    manifest_validation::validate_manifest_for_package(bytes, runtime, |path| match package.get(path) {
        Some(PackageEntry::File { executable, .. }) => Some(*executable),
        _ => None,
    })
}
