use slug_build_api_v2::AnalysisValueType;
use slug_build_api_v2::published_value::PublishedNode;
use slug_build_api_v2::published_value::PublishedScalar;
use slug_build_api_v2::published_value::PublishedValueRef;
use slug_build_api_v2::published_value::SealedOccurrenceResolver;

use super::*;

const PROVIDERS: &str = "@@rules_rust+//rust/private:providers.bzl";
const RUSTC: &str = "@@rules_rust+//rust/private:rustc.bzl";

const RULE: &str = r#"
load("//rust/private:common.bzl", "rust_common")
load("//rust/private:rustc.bzl", "collect_deps")
load("//rust/private:utils.bzl", "transform_deps")

def _impl(ctx):
    deps = transform_deps(ctx.attr.deps)
    output = ctx.actions.declare_file(ctx.label.name + ".rlib")
    ctx.actions.write(output, "fixture")
    crate = rust_common.create_crate_info(
        owner = ctx.label,
        name = ctx.label.name,
        type = "rlib",
        edition = "2021",
        root = ctx.file.src,
        output = output,
        aliases = ctx.attr.aliases,
        compile_data = depset(),
        compile_data_targets = depset(),
        deps = depset(deps),
        is_test = False,
        proc_macro_deps = depset(),
        rustc_env = {},
        srcs = depset([ctx.file.src]),
    )
    dep_info, _, _ = collect_deps(deps, [], ctx.attr.aliases)
    return [crate, dep_info, DefaultInfo(files = depset([output]))]

subject = rule(implementation = _impl, attrs = {
    "src": attr.label(allow_single_file = True, default = "@@//:lib.rs"),
    "deps": attr.label_list(),
    "aliases": attr.label_keyed_string_dict(),
})
"#;

fn provider(value: &PublishedValueRef, source: &str, name: &str) {
    let PublishedNode::Provider(row) = value.node() else {
        panic!("expected sealed {name}");
    };
    let identity = row.identity.as_ref().user_id().unwrap();
    assert_eq!(identity.source_label(), source);
    assert_eq!(identity.exported_name(), name);
    assert!(row.has_schema && row.files_to_run.is_none());
}

fn selected(result: &ConfiguredNodeResult, name: &str) -> PublishedValueRef {
    result
        .providers()
        .occurrences()
        .find(|value| {
            value.identity().user_id().is_some_and(|identity| {
                identity.source_label() == PROVIDERS && identity.exported_name() == name
            })
        })
        .unwrap()
        .original_origin()
        .unwrap()
        .clone()
}

fn field(value: &PublishedValueRef, name: &str) -> PublishedValueRef {
    let PublishedNode::Provider(row) = value.node() else {
        panic!("expected a sealed provider with {name}");
    };
    let edges = value.arena().edges(row.values).unwrap();
    assert_eq!(row.names.len(), edges.len());
    let (_, edge) = row
        .names
        .iter()
        .zip(edges.iter())
        .find(|(key, _)| key.as_str() == name)
        .unwrap();
    value.arena().resolve(edge).unwrap()
}

fn members<const N: usize>(
    set: &PublishedValueRef,
    transitive: [bool; N],
) -> [PublishedValueRef; N] {
    let PublishedNode::Depset(row) = set.node() else {
        panic!("expected a sealed provider depset");
    };
    assert_eq!(row.element_type, AnalysisValueType::Struct);
    let inputs = set.arena().depset_inputs(row).unwrap();
    assert_eq!(inputs.len(), N);
    std::array::from_fn(|index| {
        let edge = inputs.get(index).unwrap();
        assert_eq!(edge.is_transitive(), transitive[index]);
        set.arena().resolve(edge.edge()).unwrap()
    })
}

#[tokio::test]
async fn genuine_rules_rust_dependencies_retain_joint_provider_aliases() {
    let root = workspace_with(
        RULE,
        "subject(name = 'leaf')\n\
         subject(name = 'other')\n\
         subject(name = 'middle', deps = [':leaf', ':other'])\n\
         subject(name = 'subject', deps = [':middle'], aliases = {':middle': 'renamed_middle'})\n",
    );
    let dice = Arc::new(Dice::builder().build(DetectCycles::Enabled));
    let result = request(&dice, &root).await.unwrap();

    let top_crate = selected(&result, "CrateInfo");
    let top_dep = selected(&result, "DepInfo");
    let [variant] = members(&field(&top_crate, "deps"), [false]);
    provider(&variant, PROVIDERS, "DepVariantInfo");
    let middle_crate = field(&variant, "crate_info");
    let middle_dep = field(&variant, "dep_info");
    provider(&middle_crate, PROVIDERS, "CrateInfo");
    provider(&middle_dep, PROVIDERS, "DepInfo");

    let [alias] = members(&field(&top_dep, "direct_crates"), [false]);
    provider(&alias, RUSTC, "AliasableDepInfo");
    let name = field(&alias, "name");
    let PublishedNode::Leaf(name) = name.node() else {
        panic!("expected sealed alias text");
    };
    assert!(matches!(
        name.scalar(),
        Some(PublishedScalar::String("renamed_middle"))
    ));

    let transitive = field(&top_dep, "transitive_crates");
    // A singleton transitive child becomes a direct leaf in depset().
    // Middle has two children to keep its transitive_crates edge here.
    let [continued, direct] = members(&transitive, [true, false]);
    let variants = members(&field(&middle_crate, "deps"), [false, false]);
    let leaves = members(&continued, [false, false]);

    let mut occurrences = SealedOccurrenceResolver::new(128, 65_536, 512 << 10).unwrap();
    let mut original = |value: &PublishedValueRef| occurrences.identify(value).unwrap().unwrap();
    let middle = original(&middle_crate);
    assert_eq!(original(&field(&alias, "dep")), middle);
    assert_eq!(original(&direct), middle);
    assert_eq!(
        original(&continued),
        original(&field(&middle_dep, "transitive_crates"))
    );
    let leaf_ordinals = variants.each_ref().map(|variant| {
        provider(variant, PROVIDERS, "DepVariantInfo");
        original(&field(variant, "crate_info"))
    });
    assert_eq!(leaves.each_ref().map(&mut original), leaf_ordinals);
    assert_ne!(leaf_ordinals[0], leaf_ordinals[1]);
    assert!(!leaf_ordinals.contains(&middle));
    assert_ne!(original(&middle_dep), original(&top_dep));

    fs::remove_dir_all(root).unwrap();
}
