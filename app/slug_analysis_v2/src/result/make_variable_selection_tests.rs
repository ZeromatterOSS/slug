//! Selected provider content participates in existing context publication.
use slug_build_api_v2::ProviderIdentity;
use slug_configuration_v2::HostPathFlavor;
use slug_configuration_v2::SlugConfiguration;
use slug_configuration_v2::native::host::AutoCpuToken;
use slug_configuration_v2::native::host::HostConversionInputs;

use super::*;
use crate::key::ConfigurationKey;

fn configuration() -> ConfigurationKey {
    let inputs = HostConversionInputs::new(
        Some(AutoCpuToken::K8),
        Some(HostPathFlavor::Unix),
        None,
        Arc::from([]),
        Arc::from([]),
    )
    .unwrap()
    .with_action_environment_host(
        slug_configuration_v2::native::host::ActionEnvironmentHost::without_environment(
            slug_configuration_v2::native::host::ActionEnvironmentHostOs::Linux,
        ),
    );
    ConfigurationKey::from_slug(
        SlugConfiguration::default_target(&inputs)
            .unwrap()
            .to_exec()
            .unwrap(),
    )
}

fn context(values: Option<&[(&str, &str)]>) -> ConfiguredActionToolchainContext {
    let configuration = configuration();
    let key = |label: &str| {
        ConfiguredTargetKey::new(CanonicalLabel::parse(label).unwrap(), configuration.clone())
    };
    let platform = key("@@//platform:exec");
    let implementation = key("@@//impl:compiler")
        .with_toolchain_execution_platform(Arc::new(platform.label().clone()));
    let info = values.map(|values| {
        TemplateVariableInfo::new(
            values
                .iter()
                .map(|(key, value)| (CompactString::new(key), CompactString::new(value)))
                .collect(),
        )
    });
    let selection = ConfiguredToolchainSelection::new(
        CanonicalLabel::parse("@@//declaration:compiler").unwrap(),
        implementation.clone(),
        implementation,
        ProviderOccurrence::empty(ProviderIdentity::builtin("ToolchainInfo")),
    )
    .with_template_variable_info(info);
    ConfiguredActionToolchainContext::new(
        platform,
        vec![ConfiguredToolchainContextRow::new(
            key("@@//type:compiler"),
            key("@@//type:compiler"),
            true,
            Some(selection),
        )],
    )
    .unwrap()
}

#[test]
fn equal_fresh_template_occurrences_keep_context_equality() {
    let left = context(Some(&[("Z", "last"), ("λ", "雪")]));
    let right = context(Some(&[("Z", "last"), ("λ", "雪")]));
    let left_info = left.rows()[0]
        .selected()
        .unwrap()
        .template_variable_info()
        .unwrap();
    let right_info = right.rows()[0]
        .selected()
        .unwrap()
        .template_variable_info()
        .unwrap();
    assert_ne!(left_info, right_info);
    assert_eq!(left, right);
}

#[test]
fn provider_only_changes_and_restoration_change_context_equality() {
    let original = context(Some(&[("CC", "first"), ("MODE", "dbg")]));
    let changed = context(Some(&[("CC", "second"), ("MODE", "dbg")]));
    let restored = context(Some(&[("CC", "first"), ("MODE", "dbg")]));
    assert_ne!(original, changed);
    assert_ne!(changed, restored);
    assert_eq!(original, restored);
    assert_ne!(original, context(Some(&[("MODE", "dbg"), ("CC", "first")])));
    assert_ne!(context(None), context(Some(&[])));
}

#[test]
fn action_toolchain_receipt_keeps_order_and_one_context_alias_scope() {
    use std::any::Any;
    use std::num::NonZeroUsize;

    use slug_build_api_v2::AnalysisValue;
    use slug_build_api_v2::analysis_value::owner_witness::{WitnessBudget, WitnessError};
    use slug_build_api_v2::published_value::{
        PublishedEdge, PublishedNode, PublishedOriginalBinding, PublishedProvider, PublishedRootSlot,
        PublishedValueArena, PublishedValueArenaBuilder,
    };

    use crate::starlark_rule::{
        observe_action_toolchain_context, observe_shared_action_toolchain_contexts,
        observe_shared_action_toolchain_contexts_with_files,
        observe_shared_action_toolchain_contexts_with_parent_work_and_files,
    };

    #[derive(Debug)]
    struct AnchoredFixture;

    impl PublishedOriginalBinding for AnchoredFixture {
        fn as_any(&self) -> &dyn Any { self }
        fn root_count(&self) -> usize { 3 }
        fn imported_arenas(&self) -> &[PublishedValueArena] { &[] }
        fn anchored_occurrence(&self, slot: PublishedRootSlot) -> Option<NonZeroUsize> {
            NonZeroUsize::new(slot.index() + 1)
        }
    }

    let providers = |number: Option<AnalysisValue>| {
        let identity = ProviderIdentity::builtin("ToolchainInfo");
        let mut draft = PublishedValueArenaBuilder::new();
        let (value, body) = if let Some(value) = number {
            let atom = draft.native_atom(value.clone()).unwrap();
            (value, PublishedNode::Native(atom))
        } else {
            (AnalysisValue::boolean(true), draft.boolean_leaf(true).unwrap())
        };
        let leaf = draft.reserve().unwrap();
        draft.set_node(leaf, body).unwrap();
        draft.set_original_slot(leaf, PublishedRootSlot::new(0).unwrap()).unwrap();
        let nodes = [1, 2].map(|slot| {
            let values = draft.append_edges(&[PublishedEdge::Local(leaf)]).unwrap();
            let node = draft.reserve().unwrap();
            draft.set_node(node, PublishedNode::Provider(PublishedProvider {
                identity: identity.clone().into(),
                names: ["flag".into()].into(),
                has_schema: false,
                values,
                files_to_run: None,
            })).unwrap();
            draft.set_original_slot(node, PublishedRootSlot::new(slot).unwrap()).unwrap();
            node
        });
        let arena = draft.seal(Arc::new(AnchoredFixture)).unwrap();
        nodes.map(|node| arena.value(node).unwrap().project_provider([("flag", value.clone())]).unwrap())
    };
    let make = |infos: [ProviderOccurrence; 2], template: &[(&str, &str)], reverse| {
        let config = configuration();
        let key = |label: &str| {
            ConfiguredTargetKey::new(CanonicalLabel::parse(label).unwrap(), config.clone())
        };
        let platform = key("@@//platform:exec");
        let implementation = key("@@//impl:compiler")
            .with_toolchain_execution_platform(Arc::new(platform.label().clone()));
        let mut rows = infos.into_iter().zip(["@@//type:compiler", "@@//type:other"])
            .map(|(info, name)| {
                let selection = ConfiguredToolchainSelection::new(
                    CanonicalLabel::parse("@@//declaration:compiler").unwrap(),
                    implementation.clone(), implementation.clone(), info,
                ).with_template_variable_info(Some(TemplateVariableInfo::new(template.iter()
                    .map(|(name, value)| (CompactString::new(name), CompactString::new(value)))
                    .collect())));
                ConfiguredToolchainContextRow::new(key(name), key(name), true, Some(selection))
            }).collect::<Vec<_>>();
        if reverse {
            rows.reverse();
        }
        rows.push(ConfiguredToolchainContextRow::new(
            key("@@//type:optional"), key("@@//type:optional"), false, None,
        ));
        ConfiguredActionToolchainContext::new(platform, rows).unwrap()
    };

    let template = [("Z", "one"), ("A", "two")];
    let [one, independent] = providers(None);
    let baseline = make([one.clone(), one.clone()], &template, false);
    let [fresh, _] = providers(None);
    let equal = make([fresh.clone(), fresh], &template, false);
    let split = make([one.clone(), independent], &template, false);
    let reversed = make([one.clone(), one.clone()], &template, true);
    let changed_template = make([one.clone(), one], &[template[1], template[0]], false);
    let ample = || WitnessBudget::new(4096, 256 << 10);
    let mut budget = ample();
    let first = observe_action_toolchain_context(&baseline, &mut budget);
    let payload = first.payload.unwrap();
    assert_eq!((first.rows, first.visited_selected), (3, 2));
    assert!(first.payload_roots_bound());
    let unfinished = observe_action_toolchain_context(&baseline, &mut WitnessBudget::new(0, 0));
    assert_eq!(unfinished.metadata(), None);
    assert!(!unfinished.payload_roots_bound());
    assert_eq!(baseline, equal);
    let separate = observe_action_toolchain_context(&equal, &mut ample());
    assert_eq!(separate.metadata(), first.metadata());
    assert_eq!(separate.payload, Ok(payload));
    assert_ne!(baseline, split);
    let split = observe_action_toolchain_context(&split, &mut ample());
    assert_eq!(split.metadata(), first.metadata());
    assert_ne!(split.payload.unwrap(), payload);
    for changed in [&reversed, &changed_template] {
        let changed = observe_action_toolchain_context(changed, &mut ample());
        assert_ne!(changed.metadata(), first.metadata());
        assert_eq!(changed.payload, Ok(payload));
    }

    let (available_work, available_bytes) = budget.remaining();
    let (work, bytes) = (4096 - available_work, (256 << 10) - available_bytes);
    for (work, expected) in [(work, Ok(payload)), (work - 1, Err(WitnessError::Limit))] {
        assert_eq!(
            observe_action_toolchain_context(&baseline, &mut WitnessBudget::new(work, bytes)).payload,
            expected,
        );
    }
    let shared = Arc::new(baseline);
    let distinct = Arc::new(equal);
    let offer = (work - 1, bytes);
    let initial = (2 * offer.0, 2 * offer.1);
    let mut bank = WitnessBudget::new(initial.0, initial.1);
    assert!(observe_shared_action_toolchain_contexts([&shared, &distinct], offer, &mut bank)
        .unwrap().is_none());
    assert_eq!(bank.remaining(), initial);
    let mut short = WitnessBudget::new(initial.0 - 1, initial.1);
    assert!(observe_shared_action_toolchain_contexts([&shared, &shared], offer, &mut short)
        .unwrap().is_none());
    assert_eq!(short.remaining(), (initial.0 - 1, initial.1));
    let [(first_shared, first_spent), (second_shared, second_spent)] =
        observe_shared_action_toolchain_contexts([&shared, &shared], offer, &mut bank)
            .unwrap().unwrap();
    assert_eq!([first_shared.metadata(), second_shared.metadata()], [first.metadata(); 2]);
    assert!(first_spent[0] > offer.0);
    assert!(second_spent[0] > 0);
    assert_eq!(first_shared.payload, Ok(payload));
    assert_eq!(second_shared.payload, Ok(payload));
    assert_eq!(second_shared.payload_phase, "shared_complete");
    assert_eq!(bank.remaining(), (
        initial.0 - first_spent[0] - second_spent[0],
        initial.1 - first_spent[1] - second_spent[1],
    ));

    let large = [0, 1, 0, 0, 0, 0, 0, 0, 0, 0];
    let integer = |negative, magnitude: &[u8]| {
        let number = AnalysisValue::integer_from_magnitude(negative, magnitude);
        let [selected, _] = providers(Some(number));
        selected
    };
    let negative = integer(true, &large);
    let rebuilt = integer(true, &large[1..]);
    let positive = integer(false, &large);
    let signed = |infos| make(infos, &template, false);
    let observe = |context: &ConfiguredActionToolchainContext| {
        observe_action_toolchain_context(context, &mut ample())
    };
    let signed_payload = observe(&signed([negative.clone(), negative.clone()]))
        .payload.unwrap();
    let other_payload = observe(&signed([positive.clone(), positive.clone()]))
        .payload.unwrap();
    assert_ne!(signed_payload, other_payload);
    assert_ne!(signed_payload, payload);

    // These independently built descriptors claim the same frozen fixture slots.
    let equivalent = signed([negative.clone(), rebuilt]);
    let mut integer_budget = ample();
    assert_eq!(
        observe_action_toolchain_context(&equivalent, &mut integer_budget).payload,
        Ok(signed_payload),
    );
    let (work_left, bytes_left) = integer_budget.remaining();
    let used = (4096 - work_left, (256 << 10) - bytes_left);
    let mut exact = WitnessBudget::new(used.0, used.1);
    assert_eq!(
        observe_action_toolchain_context(&equivalent, &mut exact).payload,
        Ok(signed_payload),
    );
    assert_eq!(exact.remaining(), (0, 0));
    let mut short = WitnessBudget::new(used.0, used.1 - 1);
    assert_eq!(
        observe_action_toolchain_context(&equivalent, &mut short).payload,
        Err(WitnessError::Limit),
    );
    assert_eq!(
        observe(&signed([negative, positive])).payload,
        Err(WitnessError::Unsupported),
    );

    let native = || ProviderOccurrence::empty(ProviderIdentity::builtin("ToolchainInfo"));
    let native = make([native(), native()], &template, false);
    let native = observe_action_toolchain_context(&native, &mut ample());
    assert_eq!(native.metadata(), first.metadata());
    assert!(!native.payload_roots_bound());
    assert_eq!(native.payload, Err(WitnessError::Unsupported));
    assert_eq!(native.first_unproved, Some(("selection", 0, "provider_origin")));

    let unsupported = || make(providers(Some(AnalysisValue::float(-7.0))), &template, false);
    let opaque = observe_action_toolchain_context(&unsupported(), &mut ample());
    assert_eq!(opaque.metadata(), first.metadata());
    assert!(opaque.payload_roots_bound());
    assert_eq!(opaque.payload, Err(WitnessError::Unsupported));
    assert_eq!(opaque.first_unproved, Some(("definition", 2, "native")));

    let unsupported = Arc::new(unsupported());
    let [(attempt, _), (peer, _)] = observe_shared_action_toolchain_contexts(
        [&unsupported, &unsupported], (4096, 256 << 10), &mut WitnessBudget::new(8192, 512 << 10),
    ).unwrap().unwrap();
    assert!(attempt.payload_roots_bound());
    assert!(peer.payload_roots_bound());
    assert_eq!(attempt.payload, Err(WitnessError::Unsupported));
    assert_eq!(attempt.first_unproved, Some(("definition", 2, "native")));
    assert_eq!(peer.payload, Err(WitnessError::Unsupported));
    assert_eq!(peer.first_unproved, None);
    assert_eq!(peer.payload_phase, "shared_payload_unproved");

    let file = slug_build_api_v2::AnalysisArtifact::Source(CanonicalLabel::parse("@@//:sdk").unwrap());
    let context = Arc::new(make(providers(Some(AnalysisValue::artifact(file.clone()))), &template, false));
    for authorized in [true, false] {
        let mut visits = 0;
        let [(attempt, _), (peer, _)] = observe_shared_action_toolchain_contexts_with_files(
            [&context, &context], (4096, 256 << 10), &mut WitnessBudget::new(8192, 512 << 10),
            |actual, budget| {
                budget.charge(1, 0)?;
                visits += 1;
                assert_eq!(actual, &file);
                if authorized { Ok(()) } else { Err(WitnessError::Unsupported) }
            },
        ).unwrap().unwrap();
        assert_eq!(visits, 1);
        assert_eq!([attempt.metadata(), peer.metadata()], [first.metadata(); 2]);
        assert_eq!(attempt.payload, peer.payload);
        assert_eq!(attempt.payload.is_ok(), authorized);
        assert_eq!(peer.payload_phase, if authorized { "shared_complete" } else { "shared_payload_unproved" });
    }

    // A real File obligation needs more work than both ordinary windows can
    // offer, despite available enclosing work. The exact shared payload can
    // use that balance once, without enlarging its byte/scratch window.
    let offer = (4096, 256 << 10);
    let allowance = (32768, 2 * offer.1);
    let expensive = |actual: &slug_build_api_v2::AnalysisArtifact, budget: &mut WitnessBudget| {
        assert_eq!(actual, &file);
        budget.charge(8192, 0)
    };
    let mut old = WitnessBudget::new(allowance.0, allowance.1);
    let [(old_first, _), (old_peer, _)] = observe_shared_action_toolchain_contexts_with_files(
        [&context, &context], offer, &mut old, expensive,
    ).unwrap().unwrap();
    assert_eq!(old_first.payload, Err(WitnessError::Limit));
    assert_eq!(old_peer.payload_phase, "shared_payload_unproved");
    assert!(old.remaining().0 > 0);

    let mut bank = WitnessBudget::new(allowance.0, allowance.1);
    let [(first, first_spent), (peer, peer_spent)] = observe_shared_action_toolchain_contexts_with_parent_work_and_files(
        [&context, &context], offer, &mut bank, expensive,
    ).unwrap().unwrap();
    let digest = first.payload.unwrap();
    assert_eq!(peer.payload, Ok(digest));
    assert_eq!(first.metadata(), old_first.metadata());
    assert_eq!(peer.metadata(), old_peer.metadata());
    assert_eq!(peer.payload_phase, "shared_complete");
    let used = (first_spent[0] + peer_spent[0], first_spent[1] + peer_spent[1]);
    assert!(used.0 > 2 * offer.0);
    assert!(first_spent[1] <= offer.1 && peer_spent[1] <= offer.1);
    assert_eq!(bank.remaining(), (allowance.0 - used.0, allowance.1 - used.1));

    for (work, expected) in [(used.0, Ok(digest)), (used.0 - 1, Err(WitnessError::Limit))] {
        let mut exact = WitnessBudget::new(work, allowance.1);
        let [(attempt, a), (peer, b)] = observe_shared_action_toolchain_contexts_with_parent_work_and_files(
            [&context, &context], offer, &mut exact, expensive,
        ).unwrap().unwrap();
        assert_eq!(attempt.payload, expected);
        assert_eq!(peer.payload_phase, if expected.is_ok() { "shared_complete" } else { "shared_payload_unproved" });
        assert_eq!(exact.remaining(), (work - a[0] - b[0], allowance.1 - a[1] - b[1]));
        if expected.is_ok() { assert_eq!((a, b), (first_spent, peer_spent)); assert_eq!(exact.remaining().0, 0); }
    }

    // Both metadata frames fit exactly, leaving no first-window body bytes.
    // A larger parent byte balance must not lend even one payload byte.
    let mut byte_short = WitnessBudget::new(allowance.0, allowance.1);
    let [(attempt, _), (peer, _)] = observe_shared_action_toolchain_contexts_with_parent_work_and_files(
        [&context, &context], (offer.0, peer_spent[1]), &mut byte_short, expensive,
    ).unwrap().unwrap();
    assert!(attempt.payload_roots_bound() && peer.payload_roots_bound());
    assert_eq!(attempt.payload, Err(WitnessError::Limit));
    assert_eq!(peer.payload_phase, "shared_payload_unproved");
    let mut foreign = WitnessBudget::new(allowance.0, allowance.1);
    let other = Arc::new(make(providers(Some(AnalysisValue::artifact(file.clone()))), &template, false));
    assert!(observe_shared_action_toolchain_contexts_with_parent_work_and_files([&context, &other], offer, &mut foreign, expensive).unwrap().is_none());
    assert_eq!(foreign.remaining(), allowance);
    let missing = Arc::new(make([ProviderOccurrence::empty(ProviderIdentity::builtin("ToolchainInfo")),
        ProviderOccurrence::empty(ProviderIdentity::builtin("ToolchainInfo"))], &template, false));
    let mut unbound = WitnessBudget::new(allowance.0, allowance.1);
    let [(attempt, a), (peer, b)] = observe_shared_action_toolchain_contexts_with_parent_work_and_files([&missing, &missing], offer, &mut unbound,
        |_, _| panic!("unbound original root must not enter the payload")).unwrap().unwrap();
    assert!(!attempt.payload_roots_bound() && !peer.payload_roots_bound());
    assert!(a[0] <= offer.0 && b[0] <= offer.0);
    assert_eq!(unbound.remaining(), (allowance.0-a[0]-b[0], allowance.1-a[1]-b[1]));
}
