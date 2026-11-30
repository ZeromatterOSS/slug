// Inputs shared by the registered source fixtures.
pub(crate) const EXTRA_MODULES: &[(&str, &str)] = &[
    ("bazel_skylib", "1.8.2"),
    ("cc_compatibility_proxy", "1.0"),
    ("bazel_features_globals", "1.0"),
    ("bazel_features_version", "1.0"),
];

pub(crate) const PLATFORM_CONSTRAINT_SOURCES: [(&str, &str); 2] = [
    ("cpu/BUILD", include_str!("../platforms/cpu/BUILD")),
    ("os/BUILD", include_str!("../platforms/os/BUILD")),
];

// The original winsdk_configure rule imports these names from MSVC_ENVVARS.
// The Linux fixtures observe every entry as absent.
pub(crate) const ABSENT_WINSDK_ENVIRONMENT: &[&str] = &[
    "BAZEL_VC",
    "BAZEL_VC_FULL_VERSION",
    "BAZEL_VS",
    "BAZEL_WINSDK_FULL_VERSION",
    "TEMP",
    "TMP",
    "VS100COMNTOOLS",
    "VS110COMNTOOLS",
    "VS120COMNTOOLS",
    "VS140COMNTOOLS",
    "VS150COMNTOOLS",
    "VS160COMNTOOLS",
    "VS90COMNTOOLS",
];

pub(crate) fn module_dependencies(name: &str) -> &'static str {
    match name {
        "rules_cc" => {
            "bazel_dep(name = \"platforms\", version = \"1.0.0\")\nbazel_dep(name = \"bazel_skylib\", version = \"1.8.2\")\nbazel_dep(name = \"protobuf\", version = \"33.4\", repo_name = \"com_google_protobuf\")\nbazel_dep(name = \"cc_compatibility_proxy\", version = \"1.0\")\n"
        }
        "cc_compatibility_proxy" => {
            "bazel_dep(name = \"rules_cc\", version = \"0.2.17\")\nbazel_dep(name = \"bazel_skylib\", version = \"1.8.2\")\n"
        }
        "protobuf" => {
            "bazel_dep(name = \"bazel_features\", version = \"1.42.1\", repo_name = \"proto_bazel_features\")\nbazel_dep(name = \"bazel_skylib\", version = \"1.8.2\")\n"
        }
        "bazel_features" => {
            "bazel_dep(name = \"bazel_features_globals\", version = \"1.0\")\nbazel_dep(name = \"bazel_features_version\", version = \"1.0\")\nbazel_dep(name = \"bazel_skylib\", version = \"1.8.2\")\n"
        }
        "bazel_features_globals" => "bazel_dep(name = \"bazel_skylib\", version = \"1.8.2\")\n",
        "bazel_features_version" => "bazel_dep(name = \"bazel_skylib\", version = \"1.8.2\")\n",
        "bazel_skylib" => "bazel_dep(name = \"rules_license\", version = \"1.0.0\")\n",
        "rules_shell" => "bazel_dep(name = \"platforms\", version = \"0.0.10\")\n",
        _ => "",
    }
}
