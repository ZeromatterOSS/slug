"""Finite, read-only probe evidence authentication; no dispatch or source acquisition.

Raw operation maps retain their original spellings and historical source brackets.
Only the named Q/L source exceptions are replaced by current source identity.
"""
import hashlib
import json
from pathlib import Path
import re

METADATA_LIMIT = 2 << 20
TIME_POLICY = dict(qualified_work_seconds=26, qualified_cleanup_seconds=29,
                   native_outer_seconds=32, default_work_seconds=5,
                   default_cleanup_seconds=8, ordinary_outer_seconds=10)
CHANGED = ['app/slug_core_v2/src/runtime/tests/platforms_module_preparation_tests.rs',
           'app/slug_core_v2/src/runtime/tests/platforms_module_preparation_tests/public_probe_preparation_tests.rs']
MEMORY = 'app/slug_core_v2/src/runtime/source_service/regular_file.rs'
READER = 'app/slug_core_v2/src/runtime/source_service/regular_file_tests.rs'
MEMORY_BEFORE = '04413bdc878b65224556f24a8d8b56dc9fe289041bd3704f866035323394d48f'
READER_BEFORE = '6da02db74f164389b00cb5c296cfeb84a644843481ffc724004bcadb8b536a55'
LOADING = 'app/slug_loading_v2/src/bzl_module.rs'
LOADING_TEST = 'app/slug_loading_v2/src/bzl_source_memory_tests.rs'
PACKAGE_ATTEMPT_TEST = 'app/slug_loading_v2/src/host_package_attempt_tests.rs'
PACKAGE_ATTEMPT_TEST_BEFORE = '7834cd7716a180b12783035b88c8a7b75986c3411eb0385d9a0e89df4494d918'
LOADING_BEFORE = '95305bdf2fafc8440c0aa5ae17f46dc98314ff6448b84f39c58886bb9a1ac0b0'
LOADING_TEST_BEFORE = 'ddc4136ed6e690045646499830bf0d3376cb95eb14bf52aaa1fbe4125e9faee4'
LOADING_SELECTOR = 'bzl_module::bzl_source_memory_tests::host_load_keys_preserve_raw_alias_order_and_retained_exports'
HOST_SOURCE_SELECTORS = [
    'bzl_module::host_package_load_tests::host_source_memory_tests::host_source_view_shares_bytes_and_parser_owns_diagnostics',
    'bzl_module::host_package_load_tests::host_source_memory_tests::host_source_encoding_error_retains_the_logical_path',
]
CODE_BEFORE = {
    'starlark-rust/starlark_syntax/src/codemap.rs': '3a98f3653798953eed3c862f782045f6215f25e579e4f35f092fe1216176ce71',
    'starlark-rust/starlark_syntax/src/syntax/module.rs': 'aefb8488367e517a443cc74ed137f8e5d06d75e1040c5ee4efe720d2a7fa8495',
    'app/slug_loading_v2/src/host_source_memory_tests.rs': 'fba46e7f9065f25362456e10b59b92c73edf1a0b4fd4ded2171075971e512b32',
    'starlark-rust/starlark/src/eval/compiler/module.rs': '8f73049a0418b705a8a8c68726c59c37d6577a438577a8ea0b50c9688f2246c7',
    'starlark-rust/starlark/src/eval/compiler/expr.rs': '107abcab4bf6698d99c1a7fc50978dd4055178393a48e39d63690c5177cd44c4',
    'starlark-rust/starlark/src/eval/bc/compiler/expr.rs': '3ffbdbc852339751c4d09710727b443b794539b7342bd5290398e5b9b40a2b62',
    'starlark-rust/starlark/src/eval/bc/instr_arg.rs': 'eddd82d03a72ea33ef0a6e37e3a0fd09b5c6589b6418f7c7c9de059112ec9151',
    'starlark-rust/starlark/src/eval/bc/instr_impl.rs': '4383dcd577e48846e9f1e067eae078033589c49cfd7d68f9b6e01210c45936eb',
    'starlark-rust/starlark/src/tests/uncategorized.rs': 'c5d4ade888eb8eabee0b4b679ef8bf2382c5ac2107c46f3a1eb5ef2a804578fe',
    'starlark-rust/starlark/src/eval/compiler/stmt.rs': 'e9a6632484694923ce0e7ca3a733334a17f42fc952b3672bccebce82e5c9760b',
    'starlark-rust/starlark/src/environment/globals.rs': 'bddee3abe36b43411e6949861060bde945fda35ceca2f62c2e1572e03f3283bc',
    'starlark-rust/starlark/src/values/layout/heap/heap_type.rs': '704c26dee697ca2c453b0a10314d5b071d8274b4303c75b0f04ab80ba2e110c5',
    'starlark-rust/starlark/src/collections/symbol/symbol.rs': '8301dd1d265979baffdae5660ca89628e7ed4b4dd7c228fde7735c2f7d895453',
    'starlark-rust/starlark/src/collections/symbol/map.rs': '421dbc838e7a35ddfe29033a43a456376499058b9f3824dc94cb5ca3c1b19216',
    'app/slug_loading_v2/src/manifest_label_memory_tests.rs': '7f1b6725be9f7f08309ac79abc5a8f7fc9493ed9eee465bf726f1fc6c943ce50',
    'app/slug_loading_v2/src/bzl_module/rust_toolchain_helper/tests.rs': '63c3de94e1357d936d7554474c94a37a700168a58ab53724de9747bfa9a560fb',
    'starlark-rust/starlark/Cargo.toml': '1aee590006684fde395f91a74df4f4ace2db2c6ecc3f0f7afe564a76eabac660',
    'starlark-rust/starlark/src/values/layout/heap/allocator/alloc/per_thread.rs': 'c3553a379e572b42a7b607dbf024b7d3f2c4c717a55e0f4c13982a3201f9dbd3',
    'starlark-rust/starlark/src/eval/bc/writer.rs': '968ba07f58f55ef5ec3d9b8bd1cef47d0f20d5bc30226c3e2d67b6a9194fbd26',
    'starlark-rust/starlark/src/values/layout/heap/allocator/alloc/chunk_part.rs': '8ba47079d4f99b9ff04a6854687dfa62f37233d557728b4ea5ac419e1d23937e',
    'dice/dice/src/api/data.rs': '6bf26ec65815626269ccd7f1d28385c54f896090a13c231eac9151e8c16467d2',
    'app/slug_loading_v2/src/lib.rs': '85b15b8a36fcc2eea1b9908056d64060b92cc704ac4f5b194d0fc897fc249406',
    'app/slug_loading_v2/src/module_arena_observation.rs': 'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855',
}
ROOT_EXTERNAL_CHANGED = [
    'app/slug_loading_v2/src/bzl_module/external_bzl_syntax.rs',
    'app/slug_loading_v2/src/bzl_module/root_package_syntax.rs',
    'app/slug_loading_v2/src/host_package_load_tests/root_package_syntax_tests.rs',
]
ROOT_EXTERNAL_SELECTORS = [
    'bzl_module::external_bzl_syntax::tests::syntax_metadata_shares_bytes_and_has_exact_pure_identity',
    'bzl_module::host_package_load_tests::external_bzl_frontier_tests::external_bzl_synopsis_preserves_source_identity_encoding_and_error_order',
]
CURRENT_OWNER_CHANGED = ['app/slug_core_v2/src/runtime/dice.rs', 'app/slug_loading_v2/src/host_package_load_tests.rs']
CORE_ARENA_SELECTORS = ['runtime::dice::tests::runtime_user_data_factory_installs_one_passive_or_eventful_tracker', 'runtime::dice::tests::rules_rust_public_source_prerequisite_tests::platforms_module_preparation_tests::module_arena_sampler_drains_and_retires']
ARENA_SELECTORS = ['module_arena_observation::tests::bounded_phase_records_are_scalar_and_domain_local', 'module_arena_observation::tests::request_userdata_omits_cached_coalesced_and_cancelled_work']
CURRENT_CHANGED = CHANGED + [LOADING, ROOT_EXTERNAL_CHANGED[0], *CURRENT_OWNER_CHANGED, *ROOT_EXTERNAL_CHANGED[1:], PACKAGE_ATTEMPT_TEST, 'Cargo.lock', LOADING_TEST] + list(CODE_BEFORE)
CODE_BASELINE = '765d09e3b342b1e45bd2e720ee16285cff5aad25'
DECLARATION_SHA = {
    'compile-command-policy.json': '950f6dc5f98f0161740aa2b056cbac68c28cc5fc7c5a4aeaae2a7f72c22bd2d3',
    'additional-code-before.json': '53c3ac86e423a4b786d7cdf65e3d6575d68c0e9fd0d6518450c1376689663d7f',
    'syntax-selectors.json': '14a59286e4a7cf142ca3c8d31c881b30e097d53c94965b4121fdc1a5cc475f2e',
    'loading-selectors.json': 'a4f4e009d3ac3e9f59935ab642efa8bfcb50818203a3247c81ceda2597b8b6e5',
    'fresh-artifact-policy.json': '453f04af4fb9dacbcfcb166cb639932ba8cebd37dd986fde259411926f5f0741',
}
LOADING_CURRENT = '661ce7bebe20ba946f5323d36635ac651435c53cc6cc0f50fcdefd6b4ff43801'
LOADING_TEST_CURRENT = '3633acfc20153924142ac272832220a9b1ee55e127cb8173e93d6129433616b9'
LOADING_FREEZE = Path('target/wp1145/source-freeze.json')
LOADING_FREEZE_SHA = '6a7fcbb96ea455bc714bffb9300c4e7ddc08d699e10c34d4fc55cd35e8531d0e'
MEMORY_CURRENT = '5929faf89f78a2556a312636f8cc53fb703272c1ba281092866e4d4649227462'
READER_CURRENT = 'ff2983bb5f0a00b34505d1deb3ec207c640e77b64af8048c33f00898b23892d1'
READER_FREEZE = Path('target/wp1137/source-freeze.json')
READER_FREEZE_SHA = 'e95bde703eec48c14652ad67e00ef05041171a45804c151911836d00c48bca0c'
HISTORY = Path('target/wp1132')
COMPILE_FREEZE = HISTORY / 'source-freeze.json'
COMPILE_FREEZE_SHA = '915501cdb77e419ed592c03e7f26bd6221f8166bb3b3d9cadd84b315b8525510'
ROOTS = dict(Q='target/wp1119', L='target/wp1128', S='target/wp1130',
             H='target/wp1129', O='target/wp1124', E='target/wp1125', I='target/wp1131')


def digest(path):
    value = hashlib.sha256()
    with Path(path).open('rb') as stream:
        while block := stream.read(65536):
            value.update(block)
    return value.hexdigest()


def encoded(path):
    with Path(path).open('rb') as stream:
        value = stream.read(METADATA_LIMIT + 1)
    assert len(value) <= METADATA_LIMIT, str(path)
    return value


def read(path):
    return json.loads(encoded(path))


def sha_map(value):
    assert isinstance(value, dict)
    for path, expected in value.items():
        assert isinstance(path, str) and path and isinstance(expected, str)
        assert re.fullmatch('[0-9a-f]{64}', expected), path
    return value


def equal_aliases(pins):
    resolved = {}
    for path, expected in sha_map(pins).items():
        canonical = str(Path(path).resolve())
        assert canonical not in resolved or resolved[canonical] == expected, path
        resolved[canonical] = expected
    return resolved


def validate_roles(roles, root=None):
    """Validate declarations without opening any donor body, archive or executable."""
    assert set(roles) == set(('authority_schema', 'baseline', 'bzlmod_counts', 'changed_allowlist', 'checkpoint_name', 'contract_sha256', 'copy_count_selectors', 'core_counts', 'current_authorities', 'current_before', 'current_private_before', 'direct_groups', 'direct_pins', 'evidence_path', 'existing_current_only_sources', 'fixture_counts', 'gates', 'historical_private_paths', 'historical_vector_pins', 'historical_vector_root', 'historical_pins', 'historical_compile_root', 'last_actual_native_root', 'immediate_pins', 'inherited_pins', 'known_validation_sources_before', 'loading_counts', 'loading_test_selector', 'loading_private_before', 'loading_root', 'mandatory_projection_selectors', 'mandatory_skylib_selector', 'mandatory_time_profile_selectors', 'native_time_policy', 'new_authorities', 'new_gate_sources', 'original_vector_root', 'owner_test_introduction_root', 'prior', 'prior_receipt', 'reader_test_selectors', 'private_core_before', 'protected_diagnostic_before', 'protected_diagnostic_paths', 'protected_loading_before', 'protected_loading_paths', 'protected_root', 'root', 'rust_source_evidence_root', 'rust_source_policy', 'source_counts', 'source_evidence_pins', 'source_evidence_root', 'source_owner_pins', 'source_vector_policy', 'supervisor_path', 'syntax_counts'))
    root = Path(roles['root'] if root is None else root)
    assert str(root) == roles['root'] and re.fullmatch(r'target/wp[1-9][0-9]*', roles['root'])
    assert roles['authority_schema'] == 'finite-probe-evidence-v1'
    assert roles['prior'] == roles['last_actual_native_root'] and roles['prior'] != roles['root']
    assert re.fullmatch(r'target/wp[1-9][0-9]*', roles['prior'])
    assert isinstance(roles['prior_receipt'], str) and re.fullmatch(r'thoughts/shared/plans/slug-v2-subplans/' + Path(roles['prior']).name + r'-[a-z0-9-]+\.json', roles['prior_receipt'])
    assert roles['historical_compile_root'] == str(HISTORY)
    assert roles['protected_root'] == ROOTS['Q'] and roles['loading_root'] == ROOTS['L']
    assert roles['owner_test_introduction_root'] == ROOTS['I']
    assert roles['source_evidence_root'] == ROOTS['E']
    assert roles['original_vector_root'] == ROOTS['O']
    assert roles['historical_vector_root'] == ROOTS['H']
    assert roles['rust_source_evidence_root'] == ROOTS['S']
    assert roles['supervisor_path'] == 'scripts/v2_probe_supervisor.py'
    assert roles['evidence_path'] == 'scripts/v2_probe_evidence.py'
    assert roles['checkpoint_name'] == 'root-source-checkpoint.json'
    assert re.fullmatch('[0-9a-f]{40}', roles['baseline'])
    assert re.fullmatch('[0-9a-f]{64}', roles['contract_sha256'])
    assert roles['changed_allowlist'] == CURRENT_CHANGED
    assert roles['known_validation_sources_before'] == CODE_BEFORE
    assert set(sha_map(roles['new_gate_sources'])) == set(CODE_BEFORE)
    assert roles['loading_test_selector'] == LOADING_SELECTOR
    assert len(roles['reader_test_selectors']) == len(set(roles['reader_test_selectors'])) == 7
    assert all(isinstance(s, str) for s in roles['reader_test_selectors'])
    assert roles['source_counts'] == dict(current=79, unchanged=45, vector=361, callers=8, environment=18, backings=6)
    assert roles['core_counts'] == dict(donor=59, extra=2, current=61, protected=7, focused=104)
    assert roles['loading_counts'] == dict(current=36)
    assert roles['syntax_counts'] == dict(current=12) and roles['bzlmod_counts'] == dict(current=7)
    assert roles['fixture_counts'] == dict(selected=31, passed=31, deselected=3, objects=35, bytes=32440662)
    assert roles['native_time_policy'] == TIME_POLICY
    for key in ('direct_pins', 'historical_pins', 'immediate_pins', 'current_before', 'current_authorities',
                'source_evidence_pins', 'source_owner_pins', 'historical_vector_pins',
                'private_core_before', 'current_private_before', 'protected_diagnostic_before',
                'protected_loading_before', 'loading_private_before', 'existing_current_only_sources'):
        sha_map(roles[key])
    assert len(roles['current_before']) == 79 and len(roles['current_authorities']) == 6
    assert list(roles['current_authorities']) == roles['new_authorities']
    assert len(roles['existing_current_only_sources']) == 27
    assert all(roles['current_before'][p] == roles['existing_current_only_sources'][p] == h for p, h in CODE_BEFORE.items())
    assert roles['existing_current_only_sources'][LOADING_TEST] == roles['current_before'][LOADING_TEST] == LOADING_TEST_CURRENT
    assert roles['current_before'][LOADING] == LOADING_CURRENT
    assert roles['existing_current_only_sources'][READER] == roles['current_before'][READER] == READER_CURRENT
    assert roles['current_before'][MEMORY] == MEMORY_CURRENT
    for paths, mapping, count in [('historical_private_paths', 'private_core_before', 3),
                                  ('protected_diagnostic_paths', 'protected_diagnostic_before', 2),
                                  ('protected_loading_paths', 'protected_loading_before', 2)]:
        assert len(roles[paths]) == len(set(roles[paths])) == count
        assert set(roles[paths]) == set(roles[mapping])
    exceptions = roles['historical_private_paths'] + roles['protected_diagnostic_paths'] + roles['protected_loading_paths']
    assert len(set(exceptions)) == 7
    assert set(roles['current_private_before']) == set(roles['historical_private_paths'])
    assert set(roles['loading_private_before']) == set(roles['historical_private_paths']) - {roles['historical_private_paths'][1]}
    assert set(roles['direct_groups']) == {'Q', 'L', 'S', 'H', 'O', 'E', 'I', 'S-dependencies', 'E-dependencies', 'owners', 'runtime-supervisors'}
    assert set(roles['direct_pins']) == {p for paths in roles['direct_groups'].values() for p in paths}
    assert roles['direct_pins'][ROOTS['I'] + '/source-freeze.json'] == 'bc7c2ada61f722a437fc1ddcefaf694c0b8d549cdee4f3a754750f36d8492816'
    owner_test = 'app/slug_core_v2/src/runtime/path_observation/scoped_directory/tests.rs'
    assert roles['existing_current_only_sources'][owner_test] == '8f922912cb3e433c2ceb5772b41cdffec9ef7813d73f903b1a99d1435ff1bb27'
    assert roles['inherited_pins'] == {ROOTS['O'] + '/source-vector.json': roles['direct_pins'][ROOTS['O'] + '/source-vector.json']}
    expected = {(ROOTS['Q'], s, n, k) for s, n, k in [
        ('compile-bzlmod', 0, 'bzlmod'), ('bzlmod-list', 0, 'bzlmod'),
        ('bzlmod-preflight', 0, 'bzlmod'), ('bzlmod-tests', 7, 'bzlmod'), ('fixture-tests', 31, 'fixture')]}
    expected |= {(ROOTS['L'], s, n, 'loading') for s, n in [
        ('compile-loading', 0), ('loading-list', 0), ('loading-preflight', 0), ('loading-tests', 29)]}
    expected |= {(ROOTS['S'], s, 0, 'source') for s in ('inspection', 'qualification')}
    assert {(g['root'], g['stem'], g['count'], g['kind']) for g in roles['gates']} == expected
    assert len(roles['gates']) == 11
    for gate in roles['gates']:
        assert gate['supervisor'] == (ROOTS['H'] if gate['kind'] == 'source' else gate['root']) + '/run_gate.py'
        for name in [gate['stem'] + '-config.json', *[gate['stem'] + '/' + s for s in ('operation.json', 'stdout', 'stderr')]]:
            assert str(Path(gate['root']) / name) in roles['direct_pins']
    p = Path(roles['prior'])
    immediate = {'source-freeze.json', 'caller-source-pins.json', 'core-selectors.json', 'source-vector.json',
                 'native-config.json', 'slug_core_v2-executable.json', 'artifact-binding.json',
                 'root-source-checkpoint.json', 'root-gate-results.json', 'qualification.json', 'final-evidence-review.md'}
    receipt = roles['prior_receipt']
    assert set(roles['immediate_pins']) == {str(p / name) for name in immediate} | {receipt}
    compile_names = {'slug_core_v2-executable.json'} | {s + '-config.json' for s in ('compile-core', 'production-check')}
    compile_names |= {s + '/' + n for s in ('compile-core', 'production-check') for n in ('operation.json', 'stdout', 'stderr')}
    native_names = {'native-config.json', 'root-native-facts.json', 'next-frontier.json', 'native/operation.json', 'native/stdout', 'native/stderr'}
    assert set(roles['historical_pins']) == {str(HISTORY / n) for n in compile_names} | {str(p / n) for n in native_names}
    equal_aliases({**roles['direct_pins'], **roles['immediate_pins'], **roles['historical_pins']})
    return root


def validate_transition(roles, freeze):
    assert digest(Path(roles['prior']) / 'source-freeze.json') == roles['immediate_pins'][str(Path(roles['prior']) / 'source-freeze.json')]
    before, after = sha_map(freeze['before']), sha_map(freeze['after_format'])
    accepted = read(Path(roles['prior']) / 'source-freeze.json')['after_format']
    assert len(accepted) == 56 and not set(accepted) & set(CODE_BEFORE)
    assert before == roles['current_before'] == {**accepted, **CODE_BEFORE}
    assert list(before) == list(accepted) + list(CODE_BEFORE)
    assert len(before) == 79 and list(after) == list(before)
    assert roles['changed_allowlist'] == CURRENT_CHANGED
    assert [p for p in before if before[p] != after[p]] == freeze['changed'] == CURRENT_CHANGED
    assert freeze['unchanged'] == 45
    assert freeze['new_authorities'] == roles['current_authorities'] == read(Path(roles['prior']) / 'source-freeze.json')['new_authorities']
    assert freeze['known_validation_sources_before'] == roles['known_validation_sources_before'] == CODE_BEFORE
    assert freeze['new_gate_sources'] == roles['new_gate_sources'] == {p: after[p] for p in CODE_BEFORE}
    assert list(freeze['known_validation_sources_before']) == list(freeze['new_gate_sources']) == list(CODE_BEFORE)
    return after


def _actual_digest(path, actual):
    key = str(path)
    if key not in actual:
        actual[key] = digest(path)
    return actual[key]


def authenticate_current_checkpoint(roles, root=None, config_pins=None):
    return _authenticate_current_checkpoint(roles, root, config_pins, {})


def _authenticate_current_checkpoint(roles, root, config_pins, actual):
    root = validate_roles(roles, root)
    checkpoint = read(root / roles['checkpoint_name'])
    freeze = read(root / 'source-freeze.json')
    assert checkpoint['verdict'] == 'ACCEPT'
    assert checkpoint['baseline'] == roles['baseline'] and checkpoint['contract_sha256'] == roles['contract_sha256']
    mandatory = {str(root / 'roles.json'), roles['supervisor_path'], roles['evidence_path'], str(COMPILE_FREEZE), str(READER_FREEZE), str(LOADING_FREEZE)}
    mandatory |= {str(root / name) for name in DECLARATION_SHA}
    assert mandatory <= checkpoint['source_pins'].keys() and mandatory <= freeze['helper_pins'].keys()
    checked = {}
    for mapping in (checkpoint['source_pins'], freeze['helper_pins']):
        assert mapping[str(COMPILE_FREEZE)] == COMPILE_FREEZE_SHA
        for path, expected in sha_map(mapping).items():
            assert path not in checked or checked[path] == expected, path
            checked[path] = expected
    equal_aliases(checked)
    for path, expected in checked.items():
        assert _actual_digest(path, actual) == expected, path
        if config_pins is not None:
            assert config_pins[path] == expected, path
    assert digest(root / 'packet-contract.md') == roles['contract_sha256']
    design = read(root / 'design-binding.json')
    assert design['verdict'] == 'ACCEPT' and design['baseline'] == roles['baseline']
    assert design['contract_sha256'] == roles['contract_sha256']
    assert digest(root / 'design-review.md') == design['design_review_sha256']
    _code_declarations(roles, root)
    _reader_introduction(roles, checkpoint, freeze)
    after = validate_transition(roles, freeze)
    assert all(checkpoint['source_pins'][path] == after[path] for path in CURRENT_CHANGED)
    return checkpoint


def _code_declarations(roles, root):
    for name, expected in DECLARATION_SHA.items():
        assert digest(root / name) == expected
    declaration = read(root / 'additional-code-before.json')
    assert declaration['baseline'] == roles['baseline'] == CODE_BASELINE
    assert declaration['sha256'] == roles['known_validation_sources_before'] == CODE_BEFORE
    policy = read(root / 'fresh-artifact-policy.json')
    assert policy['counts'] == dict(core=61, loading=36, bzlmod=7, focused=104, syntax=12, total_fresh=116, current_gates=22)
    for family in ('starlark_syntax', 'slug_bzlmod_v2'):
        assert policy[family] == dict(features=[], opt_level='0', debuginfo=0, test=True)
    assert set(policy) == {'starlark_syntax', 'slug_bzlmod_v2', 'counts'}
    commands = read(root / 'compile-command-policy.json')
    assert set(commands) == {'compile-syntax', 'compile-bzlmod'}
    loading = read(Path(ROOTS['L']) / 'compile-loading-config.json')
    bzlmod = read(Path(ROOTS['Q']) / 'compile-bzlmod-config.json')
    syntax_command = list(loading['command'])
    assert syntax_command[syntax_command.index('-p') + 1] == 'slug_loading_v2'
    syntax_command[syntax_command.index('-p') + 1] = 'starlark_syntax'
    syntax_command += ['--config', 'profile.dev.package.starlark_syntax.opt-level=0',
                       '--config', 'profile.dev.package.starlark_syntax.debug=0']
    bzlmod_command = list(bzlmod['command'])
    old = 'profile.dev.package.slug_bzlmod_v2.opt-level=1'
    assert bzlmod_command.count(old) == 1
    bzlmod_command[bzlmod_command.index(old)] = 'profile.dev.package.slug_bzlmod_v2.opt-level=0'
    for stem, command, donor in [('compile-syntax', syntax_command, loading), ('compile-bzlmod', bzlmod_command, bzlmod)]:
        assert commands[stem] == dict(command=command, environment=donor['environment'])
        tools = read(root / 'toolchain-resolution.json')
        assert command[0] == tools['resolved']['cargo']
        assert donor['environment']['RUSTC'] == tools['resolved']['rustc']
        assert donor['environment']['RUSTDOC'] == tools['resolved']['rustdoc']
    return policy


def _reader_introduction(roles, checkpoint, freeze):
    _loading_introduction(roles, checkpoint, freeze)
    for mapping in (checkpoint['source_pins'], freeze['helper_pins']):
        assert mapping[str(READER_FREEZE)] == READER_FREEZE_SHA
    assert digest(READER_FREEZE) == READER_FREEZE_SHA
    intro = read(READER_FREEZE)
    before, after = sha_map(intro['before']), sha_map(intro['after_format'])
    assert len(before) == len(after) == 55 and set(before) == set(after)
    assert intro['changed'] == [p for p in before if before[p] != after[p]] == CHANGED + [MEMORY, READER]
    assert intro['unchanged'] == 51 and intro['new_authorities'] == roles['current_authorities']
    assert intro['known_validation_sources_before'] == {READER: READER_BEFORE} and before[READER] == READER_BEFORE
    assert intro['new_gate_sources'] == {READER: READER_CURRENT} and after[READER] == READER_CURRENT
    assert before[MEMORY] == MEMORY_BEFORE and after[MEMORY] == MEMORY_CURRENT
    assert roles['current_before'][READER] == after[READER] and roles['current_before'][MEMORY] == after[MEMORY]
    assert after[LOADING] == LOADING_BEFORE and roles['current_before'][LOADING] == LOADING_CURRENT
    assert all(roles['current_before'][p] == h for p, h in after.items() if p not in CHANGED + [LOADING])
    return intro


def _loading_introduction(roles, checkpoint, freeze):
    for mapping in (checkpoint['source_pins'], freeze['helper_pins']):
        assert mapping[str(LOADING_FREEZE)] == LOADING_FREEZE_SHA
    assert digest(LOADING_FREEZE) == LOADING_FREEZE_SHA
    intro = read(LOADING_FREEZE)
    before, after = sha_map(intro['before']), sha_map(intro['after_format'])
    assert len(before) == len(after) == 56 and set(before) == set(after)
    assert intro['changed'] == [p for p in before if before[p] != after[p]] == CHANGED + [LOADING, LOADING_TEST]
    assert intro['unchanged'] == 52 and intro['new_authorities'] == roles['current_authorities']
    assert intro['known_validation_sources_before'] == {LOADING_TEST: LOADING_TEST_BEFORE} and before[LOADING_TEST] == LOADING_TEST_BEFORE
    assert intro['new_gate_sources'] == {LOADING_TEST: LOADING_TEST_CURRENT} and after[LOADING_TEST] == LOADING_TEST_CURRENT
    assert before[LOADING] == LOADING_BEFORE and after[LOADING] == LOADING_CURRENT
    assert set(roles['current_before']) == set(after) | set(CODE_BEFORE)
    assert all(roles['current_before'][p] == h for p, h in after.items() if p not in CHANGED)
    return intro


def historical_compile_sources(roles):
    assert roles['historical_compile_root'] == str(HISTORY)
    checkpoint, freeze = read(Path(roles['root']) / roles['checkpoint_name']), read(Path(roles['root']) / 'source-freeze.json')
    assert checkpoint['source_pins'][str(COMPILE_FREEZE)] == freeze['helper_pins'][str(COMPILE_FREEZE)] == COMPILE_FREEZE_SHA
    assert digest(COMPILE_FREEZE) == COMPILE_FREEZE_SHA
    original = read(COMPILE_FREEZE)
    before = sha_map(original['after_format'])
    accepted = {p: h for p, h in roles['current_before'].items() if p not in (READER, LOADING_TEST) and p not in CODE_BEFORE}
    _reader_introduction(roles, checkpoint, freeze)
    assert len(before) == 54 and set(before) == set(accepted)
    assert before[MEMORY] == MEMORY_BEFORE and accepted[MEMORY] == MEMORY_CURRENT
    assert before[LOADING] == LOADING_BEFORE and accepted[LOADING] == LOADING_CURRENT
    assert original['new_authorities'] == roles['current_authorities']
    assert [p for p in before if before[p] != accepted[p]] == CHANGED + [LOADING, MEMORY]
    return before


def authenticate_operation(roles, gate, current_freeze=None):
    """Preserve the complete saved map, including automatic config/self identities."""
    return _authenticate_operation(roles, gate, current_freeze, {})


def _authenticate_operation(roles, gate, current_freeze, actual):
    """Preserve the complete saved map, including automatic config/self identities."""
    compile_gate = gate['stem'] in ('compile-core', 'production-check') and gate['kind'] == 'current-core'
    loading_gate = gate['kind'] == 'current-loading' and (gate['stem'], gate['count']) in (
        ('compile-loading', 0), ('loading-list', 0), ('loading-preflight', 0), ('loading-tests', 36))
    parser_gate = gate['kind'] in ('current-syntax', 'current-bzlmod')
    if parser_gate:
        family, count = ('syntax', 12) if gate['kind'] == 'current-syntax' else ('bzlmod', 7)
        assert (gate['stem'], gate['count']) in ((f'compile-{family}', 0), (f'{family}-list', 0), (f'{family}-preflight', 0), (f'{family}-tests', count))
    assert (parser_gate and gate['root'] == roles['root']) or gate in roles['gates'] or (compile_gate and gate['root'] in (str(HISTORY), roles['root'])) or (loading_gate and gate['root'] == roles['root'])
    if str(gate['root']) == roles['root']:
        assert gate['supervisor'] == roles['supervisor_path']
    assert current_freeze == read(Path(roles['root']) / 'source-freeze.json')
    current = validate_transition(roles, current_freeze)
    root, stem = Path(gate['root']), gate['stem']
    config_path, operation_path = root / (stem + '-config.json'), root / stem / 'operation.json'
    declared = roles['historical_pins'] if root == HISTORY else roles['direct_pins']
    for path in (config_path, operation_path, root / stem / 'stdout', root / stem / 'stderr'):
        if str(root) != roles['root']:
            assert digest(path) == declared[str(path)], str(path)
    config, operation = read(config_path), read(operation_path)
    assert operation['exit_code'] == 0 and operation['stop_reason'] is None
    assert operation['joined'] and operation['owned_group_empty']
    assert operation['pins_before'] == operation['pins_after']
    assert operation['command'] == config['command'] and operation['environment'] == config['environment']
    expected_count = 0 if gate['kind'] == 'fixture' else gate['count']
    assert operation['selected_count'] == operation['pass_count'] == expected_count
    assert operation['observed_test_passes'] == expected_count
    mode = ('preparation' if stem.startswith('compile-') or stem == 'production-check' else
            'ordinary' if stem.endswith('-tests') and gate['kind'] != 'fixture' else
            'preflight' if stem.endswith('-preflight') or gate['kind'] == 'fixture' else 'list')
    assert config['mode'] == operation['mode'] == mode
    config_count = {'bzlmod': 7, 'loading': 29, 'current-loading': 36, 'current-syntax': 12, 'current-bzlmod': 7}[gate['kind']] if stem.endswith(('-preflight', '-tests')) and gate['kind'] in ('bzlmod', 'loading', 'current-loading', 'current-syntax', 'current-bzlmod') else expected_count
    assert config.get('expected_count', 0) == config_count
    assert operation['source_bindings'] == []
    assert operation['file_size_bytes'] == (32 << 20 if gate['kind'] == 'fixture' else 16 << 20)
    if mode != 'preparation':
        assert operation['deadline_seconds'] == 10 and 0 <= operation['elapsed_seconds'] <= 10
        assert 0 <= operation['monitored_rss_kib'] <= 262144
        assert 0 <= operation['child_rusage_peak_kib'] <= 262144
    else:
        assert operation['deadline_seconds'] == config['preparation_seconds']
    if mode == 'ordinary':
        assert config['environment'] == {'RUST_BACKTRACE': '0'}
    if gate['kind'] == 'fixture':
        assert config['fixture_output_bytes'] == 32 << 20
    pins = operation['pins_before']
    self_path = str(Path(gate['supervisor']).resolve())
    assert set(pins) == set(config['pins']) | {str(config_path), self_path}
    equal_aliases(pins)
    assert pins[str(config_path)] == digest(config_path)
    assert pins[self_path] == digest(gate['supervisor'])
    assert operation['stdout_sha256'] == digest(root / stem / 'stdout')
    assert operation['stderr_sha256'] == digest(root / stem / 'stderr')
    exceptions = {}
    if gate['kind'] in ('bzlmod', 'fixture'):
        exceptions = {**roles['private_core_before'], **roles['protected_diagnostic_before'], **roles['protected_loading_before']}
    elif gate['kind'] == 'loading':
        exceptions = {**roles['loading_private_before'], MEMORY: MEMORY_BEFORE, LOADING: LOADING_BEFORE}
    elif root == HISTORY:
        historical = historical_compile_sources(roles)
        assert all(pins[p] == expected for p, expected in historical.items())
        assert all(pins[p] == expected for p, expected in roles['current_authorities'].items())
        exceptions = {p: historical[p] for p in CHANGED + [MEMORY, LOADING]}
    old_loading = None
    old_q = None
    if gate['kind'] in ('bzlmod', 'fixture', 'loading'):
        historical = read(root / 'source-freeze.json')['after_format']
        assert all(pins[path] == expected for path, expected in historical.items())
        obsolete = {read(Path(ROOTS['Q']) / 'native-config.json')['executable'],
                    read(Path(ROOTS['Q']) / 'slug_loading_v2-executable.json')['path'],
                    read(Path(roles['prior']) / 'slug_core_v2-executable.json')['path']}
        if gate['kind'] == 'loading':
            descriptor = root / 'slug_loading_v2-executable.json'
            assert digest(descriptor) == roles['direct_pins'][str(descriptor)]
            old_loading = read(descriptor)
            assert old_loading['features'] == [] and old_loading['compile_stem'] == 'compile-loading'
            assert old_loading['compile_operation_sha256'] == digest(root / 'compile-loading/operation.json')
            obsolete.discard(old_loading['path'])
            if stem != 'compile-loading':
                assert config['executable'] == old_loading['path'] and config['executable_sha256'] == old_loading['sha256']
                assert pins[old_loading['path']] == old_loading['sha256']
        if root == Path(ROOTS['Q']):
            descriptor = root / 'slug_bzlmod_v2-executable.json'
            assert digest(descriptor) == roles['direct_pins'][str(descriptor)]
            old_q = read(descriptor)
            assert old_q['compile_stem'] == 'compile-bzlmod' and old_q['features'] == []
            if stem.startswith('bzlmod-'):
                assert config['executable'] == old_q['path'] and config['executable_sha256'] == old_q['sha256']
                assert pins[old_q['path']] == old_q['sha256']
        assert not obsolete & pins.keys()
    if gate['kind'] in ('bzlmod', 'fixture', 'loading') or root == HISTORY:
        # Only the named existing leaves use their own authenticated historical
        # frame; overlapping protected exceptions retain their original value.
        for path in ROOT_EXTERNAL_CHANGED:
            exceptions.setdefault(path, historical[path])
        for path in CURRENT_OWNER_CHANGED:
            assert pins[path] == historical[path] == roles['current_before'][path]
            exceptions[path] = historical[path]
        if root in (Path(ROOTS['Q']), Path(ROOTS['L']), HISTORY):
            assert pins[PACKAGE_ATTEMPT_TEST] == historical[PACKAGE_ATTEMPT_TEST]
            assert historical[PACKAGE_ATTEMPT_TEST] == roles['current_before'][PACKAGE_ATTEMPT_TEST] == PACKAGE_ATTEMPT_TEST_BEFORE
            exceptions[PACKAGE_ATTEMPT_TEST] = PACKAGE_ATTEMPT_TEST_BEFORE
        assert pins['Cargo.lock'] == historical['Cargo.lock'] == roles['current_before']['Cargo.lock']
        exceptions['Cargo.lock'] = historical['Cargo.lock']
    for path, expected in pins.items():
        if path in exceptions:
            assert expected == exceptions[path] == historical[path]
            assert _actual_digest(path, actual) == current[path], path
        elif old_q is not None and path == old_q['path']:
            assert expected == old_q['sha256']  # Saved Q artifact identity, metadata only.
        elif old_loading is not None and path == old_loading['path']:
            assert expected == old_loading['sha256']  # Exact saved L executable, no physical/runtime credit.
        else:
            assert _actual_digest(path, actual) == expected, path
    if gate['kind'] == 'source':
        assert config['environment'] == {} and config['mode'] == 'list'
        assert config['command'] == [read(root / 'inspection-source-checkpoint.json')['supervisor']['python_executable'], str(root / ('inspect_rust_build.py' if stem == 'inspection' else 'qualify_rust_build.py'))]
        assert config['stem'] == str((root / stem).resolve())
    if str(root) == roles['root']:
        checkpoint = read(root / roles['checkpoint_name'])
        required = {**current, **roles['current_authorities'], **checkpoint['source_pins']}
        required.update({str(root / name): digest(root / name) for name in ('source-freeze.json', roles['checkpoint_name'])})
        assert all(pins[path] == expected for path, expected in required.items())
    return operation


def native_policy_equivalent(roles, config):
    prior = Path(roles['prior']) / 'native-config.json'
    assert digest(prior) == roles['immediate_pins'][str(prior)]
    previous = read(prior)
    assert set(config) == set(previous)
    assert config['native_time_policy'] == roles['native_time_policy'] == TIME_POLICY
    assert config['command'][1:] == previous['command'][1:]
    assert config['command'][0] == config['executable']
    for key in previous.keys() - {'command', 'executable', 'executable_sha256', 'pins'}:
        assert config[key] == previous[key], key
    assert len(config['environment']) == 18 and len(config['sources']) == 361
    assert config['native_output_bytes'] == 32 << 20
    assert isinstance(config['pins'], list) and len(config['pins']) == len(set(config['pins']))
    root = validate_roles(roles)
    required = set(roles['historical_pins']) | (set(roles['direct_pins']) - set(roles['historical_vector_pins'])) | set(roles['immediate_pins'])
    required |= set(roles['source_owner_pins']) | set(roles['source_evidence_pins'])
    required |= set(roles['current_before']) | set(roles['current_authorities'])
    required |= {str(root / name) for name in ('roles.json', roles['checkpoint_name'], 'source-freeze.json',
                    'source-vector.json', 'core-selectors.json', 'caller-source-pins.json', 'slug_core_v2-executable.json', 'artifact-binding.json')}
    protected_artifacts = [read(root / 'slug_bzlmod_v2-executable.json'),
                          read(root / 'starlark_syntax-executable.json'),
                          read(root / 'slug_loading_v2-executable.json')]
    required |= {str(root / name) for name in ('loading-selectors.json', 'slug_loading_v2-executable.json', 'loading-artifact-binding.json')}
    required |= {str(root / (stem + suffix)) for stem in ('compile-loading', 'loading-list', 'loading-preflight', 'loading-tests')
                 for suffix in ('-config.json', '/operation.json', '/stdout', '/stderr')}
    for family, stem in [('slug_bzlmod_v2', 'bzlmod'), ('starlark_syntax', 'syntax')]:
        required |= {str(root / name) for name in (family + '-executable.json', stem + '-artifact-binding.json', stem + '-selectors.json')}
        required |= {str(root / (gate + suffix)) for gate in ('compile-' + stem, stem + '-list', stem + '-preflight', stem + '-tests')
                     for suffix in ('-config.json', '/operation.json', '/stdout', '/stderr')}
    required |= {a['path'] for a in protected_artifacts}
    required |= {roles['supervisor_path'], roles['evidence_path'], str(COMPILE_FREEZE), str(READER_FREEZE), str(LOADING_FREEZE), config['executable']}
    assert required <= set(config['pins']), sorted(required - set(config['pins']))
    assert not set(roles['historical_vector_pins']) & set(config['pins'])
    assert digest(config['executable']) == config['executable_sha256']
    pin_hashes = {path: digest(path) for path in config['pins']}
    after = validate_transition(roles, read(root / 'source-freeze.json'))
    declared = {**roles['direct_pins'], **roles['immediate_pins'], **roles['historical_pins'], **after, **roles['current_authorities'], str(COMPILE_FREEZE): COMPILE_FREEZE_SHA, str(READER_FREEZE): READER_FREEZE_SHA, str(LOADING_FREEZE): LOADING_FREEZE_SHA}
    for path in pin_hashes.keys() & declared.keys():
        assert pin_hashes[path] == declared[path], path
    assert all(pin_hashes[a['path']] == a['sha256'] for a in protected_artifacts)
    equal_aliases(pin_hashes)
    actual = dict(pin_hashes)
    _authenticate_current_checkpoint(roles, root, pin_hashes, actual)
    assert read(root / 'source-vector.json') == config['sources']
    compiled = _authenticate_current_compile(roles, root, True, actual)
    artifact = compiled['artifact']
    assert all(artifact == compiled[family]['artifact'] for artifact, family in zip(protected_artifacts, ('bzlmod', 'syntax', 'loading')))
    assert (artifact['path'], artifact['sha256']) == (config['executable'], config['executable_sha256'])
    return previous


def qualified_sources(roles, root):
    """Authenticate saved source prerequisites; never reobserve a Host leaf."""
    O, H, E, S, P, R = [Path(p) for p in (ROOTS['O'], ROOTS['H'], ROOTS['E'], ROOTS['S'], roles['prior'], str(root))]
    ROLES = roles
    sha = digest
    policy = ROLES['source_vector_policy']
    original, sources = read(O / 'source-vector.json'), read(H / 'source-vector.json')
    assert policy['original_rows'] == len(original) == 359
    assert policy['current_rows'] == len(sources) == 360
    assert sha(O / 'source-vector.json') == policy['original_sha256'] == ROLES['inherited_pins'][str(O / 'source-vector.json')]
    assert sha(H / 'source-vector.json') == policy['current_sha256']
    assert sources == read(H / 'native-config.json')['sources']
    assert sha(H / 'source-vector.json') == policy['current_sha256'] == ROLES['direct_pins'][str(H / 'source-vector.json')]
    root = read(P / 'native-config.json')['environment']['SLUG_NATIVE_BAZEL_SKYLIB_ROOT']
    row = dict(path=str(Path(root) / 'lib/collections.bzl'), bytes=2176,
               sha256='89533929b5b22427531df5505aef56b9e6876bd91b4a56df56b94f0d9c33a1de')
    assert policy['relative'] == 'lib/collections.bzl' and policy['appended_row'] == row
    assert sources[:359] == original and sources[359:] == [row]
    assert not any(item['path'] == row['path'] for item in original)
    assert encoded(H / 'source-vector.json').startswith(encoded(O / 'source-vector.json').rstrip()[:-1])
    for path, expected in ROLES['source_evidence_pins'].items():
        assert sha(path) == expected, path
    evidence, host = read(E / 'skylib-closure-evidence.json'), read(E / 'host-source-qualification.json')
    assert evidence['seed'] == policy['relative'] and evidence['edges'] == 0
    assert len(evidence['existing_rows']) == len(set(evidence['existing_rows'])) == 14
    assert len(evidence['source_records']) == 1
    member = evidence['source_records'][0]
    assert {key: member[key] for key in ('path', 'bytes', 'sha256', 'loads')} == dict(
        path=policy['relative'], bytes=row['bytes'], sha256=row['sha256'], loads=[])
    assert {key: evidence['archive'][key] for key in ('bytes', 'sha256')} == dict(
        bytes=44667, sha256='6e78f0e57de26801f6f564fa7c4a48dc8b36873e416257a92bbb0937eeac8446')
    assert host['original_vector'] == str(O / 'source-vector.json') and host['original_sha256'] == policy['original_sha256']
    assert host['evidence_sha256'] == sha(E / 'skylib-closure-evidence.json') and host['root'] == root
    assert host['original_rows'] == 359 and host['rows'] == 360 and host['appended_rows'] == [row]
    assert host['original_encoded_prefix_preserved'] and not host['atomic_collection'] and not host['source_certificate']
    assert len(host['qualifications']) == 1
    proof = host['qualifications'][0]
    assert proof['relative'] == policy['relative'] and proof['row'] == row and proof['archive_member_equal']
    assert proof['lease']['status'] == 'observed' and proof['lease']['bytes'] == row['bytes']
    checkpoint = read(E / 'inspection-source-checkpoint.json')
    assert checkpoint['verdict'] == 'ACCEPT'
    assert all(sha(E / name) == expected for name, expected in checkpoint['source_pins'].items())
    assert encoded(E / 'cohort-review.md').decode().startswith('ACCEPT')
    design = read(R / 'design-binding.json')
    assert design['verdict'] == 'ACCEPT' and design['baseline'] == ROLES['baseline']
    assert design['contract_sha256'] == ROLES['contract_sha256']
    assert sha(R / 'design-review.md') == design['design_review_sha256']
    leaf_policy = ROLES['rust_source_policy']
    assert leaf_policy['binding_state'] == 'accepted_actual_cohort'
    assert leaf_policy['relative'] == 'rust/BUILD.bazel'
    assert leaf_policy['inherited_rows'] == len(sources) == 360 and leaf_policy['current_rows'] == 361
    assert leaf_policy['body_limit_bytes'] == 65536
    binding_path = S / 'rust-source-binding.json'
    assert re.fullmatch('[0-9a-f]{64}', leaf_policy['binding_sha256'])
    assert sha(binding_path) == leaf_policy['binding_sha256']
    binding = read(binding_path)
    assert binding['verdict'] == 'ACCEPT'
    expected_paths = {str(S / name) for name in leaf_policy['evidence_names']}
    assert set(binding['evidence_sha256']) == expected_paths
    for path, expected in binding['evidence_sha256'].items():
        assert re.fullmatch('[0-9a-f]{64}', expected) and sha(path) == expected
        assert Path(path).stat().st_size <= 2 << 20
    checkpoint = read(S / 'inspection-source-checkpoint.json')
    assert checkpoint['verdict'] == 'ACCEPT'
    assert all(sha(path) == expected for path, expected in checkpoint['source_pins'].items())
    assert encoded(S / 'cohort-review.md').decode().startswith('ACCEPT')
    capture = read(S / 'rust-build-capture.json')
    qualified = read(S / 'host-source-qualification.json')
    rust_root = read(P / 'native-config.json')['environment']['SLUG_NATIVE_RULES_RUST_ROOT']
    row = binding['row']
    assert set(row) == {'path', 'bytes', 'sha256'}
    assert row['path'] == str(Path(rust_root) / leaf_policy['relative'])
    assert type(row['bytes']) is int and 0 <= row['bytes'] <= 65536
    assert re.fullmatch('[0-9a-f]{64}', row['sha256'])
    assert (capture['root'], capture['relative'], capture['path']) == (rust_root, leaf_policy['relative'], row['path'])
    observed = capture['observation']
    assert observed['status'] == 'observed' and (observed['bytes'], observed['sha256']) == (row['bytes'], row['sha256'])
    assert capture['atomic_collection'] is capture['source_certificate'] is False
    assert capture['caps'] == dict(body=65536, aggregate=65536, scratch=65536, seconds=10,
        nodes=100000, edges=512, labels=256, expression=1024, report=2 << 20)
    assert capture['elapsed_seconds'] <= 10 and qualified['elapsed_seconds'] <= 10
    assert qualified['original_vector'] == str(H / 'source-vector.json')
    assert qualified['original_sha256'] == sha(H / 'source-vector.json')
    assert (qualified['original_rows'], qualified['rows'], qualified['appended_rows'], qualified['root']) == (360, 361, [row], rust_root)
    assert qualified['capture_sha256'] == sha(S / 'rust-build-capture.json')
    assert qualified['held_before'] == qualified['held_after'] == dict(bytes=row['bytes'], sha256=row['sha256'], eof=True)
    lease = qualified['lease']
    assert lease['status'] == 'observed' and lease['source_certificate'] is False
    assert lease['expected_bytes'] == lease['bytes'] == lease['shared_offset'] == row['bytes']
    assert lease['file_identity'] == observed['identity'] and lease['parent_chain'] == observed['ancestors']
    assert qualified['activated'] is qualified['atomic_collection'] is qualified['source_certificate'] is False
    assert qualified['original_encoded_prefix_preserved'] is True
    for report in (capture, qualified):
        assert report['pins_before'] == report['pins_after']
        for path, expected in report['pins_before'].items():
            assert sha(path) == expected
    current_raw = encoded(R / 'source-vector.json')
    prior_prefix = encoded(H / 'source-vector.json').rstrip()[:-1]
    assert len(current_raw) <= 2 << 20 and current_raw.startswith(prior_prefix)
    assert qualified['original_encoded_prefix_sha256'] == hashlib.sha256(prior_prefix).hexdigest()
    assert qualified['candidate_vector'] == str(S / 'candidate-source-vector.json')
    assert qualified['candidate_sha256'] == sha(S / 'candidate-source-vector.json') == sha(R / 'source-vector.json') == binding['source_vector_sha256']
    assert current_raw == encoded(P / 'source-vector.json') == encoded(S / 'source-vector.json')
    assert read(P / 'native-config.json')['sources'] == read(P / 'source-vector.json')
    current_sources = read(R / 'source-vector.json')
    assert current_sources == read(S / 'candidate-source-vector.json') == sources + [row]
    assert len(current_sources) == len({item['path'] for item in current_sources}) == 361
    return current_sources



def authenticate_current_compile(roles, root=None, include_production=True):
    return _authenticate_current_compile(roles, root, include_production, {})


def _authenticate_current_compile(roles, root, include_production, actual):
    assert type(include_production) is bool
    root = validate_roles(roles, root)
    _authenticate_current_checkpoint(roles, root, None, actual)
    freeze = read(root / 'source-freeze.json')
    artifact, binding = read(root / 'slug_core_v2-executable.json'), read(root / 'artifact-binding.json')
    paths = dict(source_freeze=root / 'source-freeze.json', checkpoint=root / roles['checkpoint_name'],
                 compile_config=root / 'compile-core-config.json', compile_operation=root / 'compile-core/operation.json',
                 compile_stdout=root / 'compile-core/stdout', compile_stderr=root / 'compile-core/stderr',
                 artifact_descriptor=root / 'slug_core_v2-executable.json')
    assert set(binding) == {k + '_sha256' for k in paths} | {'artifact_sha256', 'cargo_artifact', 'build_finished'}
    assert all(binding[k + '_sha256'] == digest(path) for k, path in paths.items())
    rows = [json.loads(line) for line in encoded(root / 'compile-core/stdout').splitlines() if line.startswith(b'{')]
    selected = [row for row in rows if row.get('reason') == 'compiler-artifact' and row.get('executable') == artifact['path']]
    assert len(selected) == 1 and selected[0] == binding['cargo_artifact']
    row = selected[0]
    assert row['target']['name'] == 'slug_core_v2' and row['target']['kind'] == ['lib']
    assert row['profile'] == dict(opt_level='1', debuginfo=0, debug_assertions=True, overflow_checks=True, test=True)
    assert row['features'] == artifact['features'] == ['default', 'native-probe-observer']
    assert [r for r in rows if r.get('reason') == 'build-finished'] == [binding['build_finished']] == [dict(reason='build-finished', success=True)]
    assert artifact['compile_stem'] == 'compile-core' and artifact['compile_operation_sha256'] == digest(paths['compile_operation'])
    stems = ('compile-core', 'production-check') if include_production else ('compile-core',)
    operations = {}
    for stem in stems:
        config, template = read(root / (stem + '-config.json')), read(HISTORY / (stem + '-config.json'))
        assert digest(HISTORY / (stem + '-config.json')) == roles['historical_pins'][str(HISTORY / (stem + '-config.json'))]
        assert set(config) == set(template) and all(config[k] == template[k] for k in config.keys() - {'pins'})
        gate = dict(root=str(root), stem=stem, count=0, kind='current-core', supervisor=roles['supervisor_path'])
        operations[stem] = _authenticate_operation(roles, gate, freeze, actual)
    assert binding['artifact_sha256'] == artifact['sha256'] == _actual_digest(artifact['path'], actual)
    if include_production:
        rows = [json.loads(line) for line in encoded(root / 'production-check/stdout').splitlines() if line.startswith(b'{')]
        assert [r for r in rows if r.get('reason') == 'build-finished'] == [dict(reason='build-finished', success=True)]
        for family in ('slug_core_v2', 'slug'):
            selected = [r for r in rows if r.get('reason') == 'compiler-artifact' and r['target']['name'] == family]
            profile = dict(opt_level='1', debuginfo=0 if family == 'slug_core_v2' else 2, debug_assertions=True, overflow_checks=True, test=False)
            assert selected and all(r['features'] == ['default'] and r['profile'] == profile and r['executable'] is None for r in selected)
    result = dict(artifact=artifact, operations=operations, artifact_binding_sha256=digest(root / 'artifact-binding.json'))
    if include_production:
        result['loading'] = _authenticate_current_loading(roles, root, _actual=actual)
        result['bzlmod'] = _authenticate_current_parser_family(roles, root, 'slug_bzlmod_v2', _actual=actual)
        result['syntax'] = _authenticate_current_parser_family(roles, root, 'starlark_syntax', _actual=actual)
    return result


def _current_loading_selectors(roles, root):
    prior = Path(ROOTS['L']) / 'loading-selectors.json'
    assert digest(prior) == roles['direct_pins'][str(prior)]
    donor, current = read(prior), read(root / 'loading-selectors.json')
    assert set(current) == set(donor) == {'ordinary'}
    assert len(donor['ordinary']) == len(set(donor['ordinary'])) == 29
    assert current['ordinary'] == donor['ordinary'] + [roles['loading_test_selector']] + HOST_SOURCE_SELECTORS + ROOT_EXTERNAL_SELECTORS + ARENA_SELECTORS
    assert len(current['ordinary']) == len(set(current['ordinary'])) == 36
    assert digest(root / 'loading-selectors.json') == DECLARATION_SHA['loading-selectors.json']
    return current['ordinary']


def _authenticate_current_loading(roles, root=None, include_tests=True, _actual=None):
    """Authenticate the single fresh Loading family, independently of Core staging."""
    actual = {} if _actual is None else _actual
    assert type(include_tests) is bool
    root = validate_roles(roles, root)
    freeze = read(root / 'source-freeze.json')
    artifact, binding = read(root / 'slug_loading_v2-executable.json'), read(root / 'loading-artifact-binding.json')
    paths = dict(source_freeze=root / 'source-freeze.json', checkpoint=root / roles['checkpoint_name'],
                 compile_config=root / 'compile-loading-config.json', compile_operation=root / 'compile-loading/operation.json',
                 compile_stdout=root / 'compile-loading/stdout', compile_stderr=root / 'compile-loading/stderr',
                 artifact_descriptor=root / 'slug_loading_v2-executable.json')
    assert set(binding) == {k + '_sha256' for k in paths} | {'artifact_sha256', 'cargo_artifact', 'build_finished'}
    assert all(binding[k + '_sha256'] == digest(path) for k, path in paths.items())
    rows = [json.loads(line) for line in encoded(root / 'compile-loading/stdout').splitlines() if line.startswith(b'{')]
    selected = [r for r in rows if r.get('reason') == 'compiler-artifact' and r.get('executable') == artifact['path']]
    assert len(selected) == 1 and selected[0] == binding['cargo_artifact']
    row = selected[0]
    assert row['target']['name'] == 'slug_loading_v2' and row['target']['kind'] == ['lib']
    assert row['profile'] == dict(opt_level='0', debuginfo=0, debug_assertions=True, overflow_checks=True, test=True)
    assert row['features'] == artifact['features'] == []
    assert [r for r in rows if r.get('reason') == 'build-finished'] == [binding['build_finished']] == [dict(reason='build-finished', success=True)]
    assert artifact['compile_stem'] == 'compile-loading' and artifact['compile_operation_sha256'] == digest(paths['compile_operation'])
    template_path = Path(ROOTS['L']) / 'compile-loading-config.json'
    assert digest(template_path) == roles['direct_pins'][str(template_path)]
    config, template = read(root / 'compile-loading-config.json'), read(template_path)
    assert set(config) == set(template) and all(config[k] == template[k] for k in config.keys() - {'pins'})
    _authenticate_current_checkpoint(roles, root, None, actual)
    gate = dict(root=str(root), stem='compile-loading', count=0, kind='current-loading', supervisor=roles['supervisor_path'])
    operations = {'compile-loading': _authenticate_operation(roles, gate, freeze, actual)}
    assert binding['artifact_sha256'] == artifact['sha256'] == _actual_digest(artifact['path'], actual)
    if include_tests:
        ordinary = _current_loading_selectors(roles, root)
        commands = {'loading-list': [artifact['path'], '--list'],
                    'loading-preflight': ['python3', 'scripts/v2_test_preflight.py', artifact['path'], '--exact', *ordinary],
                    'loading-tests': [artifact['path'], '--exact', *ordinary, '--nocapture', '--test-threads=1']}
        for stem, command in commands.items():
            config = read(root / (stem + '-config.json'))
            saved_path = Path(ROOTS['L']) / (stem + '-config.json')
            assert digest(saved_path) == roles['direct_pins'][str(saved_path)]
            saved = read(saved_path)
            assert set(config) == set(saved)
            assert all(config[k] == saved[k] for k in saved.keys() - {'pins', 'command', 'executable', 'executable_sha256', 'expected_count'})
            assert config['command'] == command and config['environment'] == {'RUST_BACKTRACE': '0'}
            assert config['executable'] == artifact['path'] and config['executable_sha256'] == artifact['sha256']
            gate = dict(root=str(root), stem=stem, count=36 if stem == 'loading-tests' else 0,
                        kind='current-loading', supervisor=roles['supervisor_path'])
            operations[stem] = _authenticate_operation(roles, gate, freeze, actual)
            required = {str(root / name): digest(root / name) for name in ('slug_loading_v2-executable.json', 'loading-artifact-binding.json', 'loading-selectors.json')}
            required[artifact['path']] = artifact['sha256']
            assert all(operations[stem]['pins_before'][p] == h for p, h in required.items())
    return dict(artifact=artifact, operations=operations, artifact_binding_sha256=digest(root / 'loading-artifact-binding.json'))


def _authenticate_current_parser_family(roles, root, family, include_tests=True, _actual=None):
    """Authenticate only the two declared fresh parser-dependent families."""
    actual = {} if _actual is None else _actual
    assert type(include_tests) is bool and family in ('starlark_syntax', 'slug_bzlmod_v2')
    root = validate_roles(roles, root)
    label, count = ('syntax', 12) if family == 'starlark_syntax' else ('bzlmod', 7)
    stem = 'compile-' + label
    freeze = read(root / 'source-freeze.json')
    config = read(root / (stem + '-config.json'))
    policy = read(root / 'compile-command-policy.json')[stem]
    template_path = Path(ROOTS['L'] if label == 'syntax' else ROOTS['Q']) / ('compile-loading-config.json' if label == 'syntax' else 'compile-bzlmod-config.json')
    assert digest(template_path) == roles['direct_pins'][str(template_path)]
    template = read(template_path)
    assert set(config) == set(template)
    assert all(config[k] == template[k] for k in template.keys() - {'command', 'stem', 'pins'})
    assert config['stem'] == stem and config['command'] == policy['command'] and config['environment'] == policy['environment']
    descriptor = family + '-executable.json'
    artifact, binding = read(root / descriptor), read(root / (label + '-artifact-binding.json'))
    paths = dict(source_freeze=root / 'source-freeze.json', checkpoint=root / roles['checkpoint_name'],
                 compile_config=root / (stem + '-config.json'), compile_operation=root / stem / 'operation.json',
                 compile_stdout=root / stem / 'stdout', compile_stderr=root / stem / 'stderr', artifact_descriptor=root / descriptor)
    assert set(binding) == {k + '_sha256' for k in paths} | {'artifact_sha256', 'cargo_artifact', 'build_finished'}
    assert all(binding[k + '_sha256'] == digest(path) for k, path in paths.items())
    rows = [json.loads(line) for line in encoded(paths['compile_stdout']).splitlines() if line.startswith(b'{')]
    selected = [row for row in rows if row.get('reason') == 'compiler-artifact' and row.get('executable') == artifact['path']]
    assert len(selected) == 1 and selected[0] == binding['cargo_artifact']
    row = selected[0]
    assert row['target']['name'] == family and row['target']['kind'] == ['lib']
    assert row['features'] == artifact['features'] == []
    assert row['profile'] == dict(opt_level='0', debuginfo=0, debug_assertions=True, overflow_checks=True, test=True)
    assert [r for r in rows if r.get('reason') == 'build-finished'] == [binding['build_finished']] == [dict(reason='build-finished', success=True)]
    assert artifact['compile_stem'] == stem and artifact['compile_operation_sha256'] == digest(paths['compile_operation'])
    assert artifact['sha256'] == binding['artifact_sha256']
    if include_tests:
        selectors = read(root / (label + '-selectors.json'))
        assert set(selectors) == {'ordinary'}
        names = selectors['ordinary']
        assert len(names) == len(set(names)) == count
        if label == 'syntax':
            assert digest(root / 'syntax-selectors.json') == DECLARATION_SHA['syntax-selectors.json']
        else:
            saved = Path(ROOTS['Q']) / 'bzlmod-selectors.json'
            assert digest(saved) == roles['direct_pins'][str(saved)] and selectors == read(saved)
        commands = {label + '-list': [artifact['path'], '--list'],
                    label + '-preflight': ['python3', 'scripts/v2_test_preflight.py', artifact['path'], '--exact', *names],
                    label + '-tests': [artifact['path'], '--exact', *names, '--nocapture', '--test-threads=1']}
        for test_stem, command in commands.items():
            config = read(root / (test_stem + '-config.json'))
            saved_path = Path(ROOTS['L'] if label == 'syntax' else ROOTS['Q']) / ((test_stem.replace('syntax', 'loading')) + '-config.json')
            assert digest(saved_path) == roles['direct_pins'][str(saved_path)]
            template = read(saved_path)
            assert set(config) == set(template)
            assert all(config[k] == template[k] for k in template.keys() - {'stem', 'pins', 'command', 'executable', 'executable_sha256', 'expected_count'})
            assert config['stem'] == test_stem and config['command'] == command and config['environment'] == {'RUST_BACKTRACE': '0'}
            assert config['executable'] == artifact['path'] and config['executable_sha256'] == artifact['sha256']
            # Reject an incomplete declared source map before physical authentication.
            candidate = read(root / test_stem / 'operation.json')
            assert set(freeze['after_format']) <= candidate['pins_before'].keys()
            assert set(freeze['after_format']) <= candidate['pins_after'].keys()
    # Early metadata can only reject. Every accepted path still authenticates all
    # physical checkpoint/source/operation/artifact identities and stream records.
    _authenticate_current_checkpoint(roles, root, None, actual)
    gate = dict(root=str(root), stem=stem, count=0, kind='current-' + label, supervisor=roles['supervisor_path'])
    operations = {stem: _authenticate_operation(roles, gate, freeze, actual)}
    assert artifact['sha256'] == _actual_digest(artifact['path'], actual)
    if include_tests:
        for test_stem in commands:
            gate = dict(root=str(root), stem=test_stem, count=count if test_stem.endswith('-tests') else 0,
                        kind='current-' + label, supervisor=roles['supervisor_path'])
            operation = _authenticate_operation(roles, gate, freeze, actual)
            required = {str(root / name): digest(root / name) for name in (descriptor, label + '-artifact-binding.json', label + '-selectors.json')}
            required[artifact['path']] = artifact['sha256']
            assert all(operation['pins_before'][path] == expected for path, expected in required.items())
            if test_stem.endswith('-list'):
                lines = encoded(root / test_stem / 'stdout').decode().splitlines()
                assert all(lines.count(name + ': test') == 1 for name in names)
            elif test_stem.endswith('-preflight'):
                assert encoded(root / test_stem / 'stdout') == f'Verified {count} exact nonignored test(s); no tests executed.\n'.encode()
            operations[test_stem] = operation
    return dict(artifact=artifact, binding=binding, operations=operations,
                artifact_binding_sha256=digest(root / (label + '-artifact-binding.json')))


def _prior_loading_artifact(roles, prior, pins):
    """Read only the exact prior native's authenticated Loading compilation metadata."""
    paths = dict(source_freeze=prior / 'source-freeze.json', checkpoint=prior / roles['checkpoint_name'],
                 compile_config=prior / 'compile-loading-config.json', compile_operation=prior / 'compile-loading/operation.json',
                 compile_stdout=prior / 'compile-loading/stdout', compile_stderr=prior / 'compile-loading/stderr',
                 artifact_descriptor=prior / 'slug_loading_v2-executable.json')
    toolchain_path = prior / 'toolchain-resolution.json'
    for path in [*paths.values(), prior / 'loading-artifact-binding.json', toolchain_path]:
        assert digest(path) == pins[str(path)], str(path)  # Authority precedes every parse below.
    artifact, binding = read(paths['artifact_descriptor']), read(prior / 'loading-artifact-binding.json')
    assert set(binding) == {k + '_sha256' for k in paths} | {'artifact_sha256', 'cargo_artifact', 'build_finished'}
    assert all(binding[k + '_sha256'] == pins[str(path)] for k, path in paths.items())
    config, operation = read(paths['compile_config']), read(paths['compile_operation'])
    template_path = Path(ROOTS['L']) / 'compile-loading-config.json'
    assert digest(template_path) == roles['direct_pins'][str(template_path)]
    template = read(template_path)
    assert set(config) == set(template) and all(config[k] == template[k] for k in config.keys() - {'pins'})
    assert operation['exit_code'] == 0 and operation['stop_reason'] is None and operation['joined'] and operation['owned_group_empty']
    assert operation['mode'] == config['mode'] == 'preparation' and operation['file_size_bytes'] == 16 << 20
    assert operation['selected_count'] == operation['pass_count'] == operation['observed_test_passes'] == 0
    assert operation['source_bindings'] == [] and operation['deadline_seconds'] == config['preparation_seconds']
    assert operation['command'] == config['command'] and operation['environment'] == config['environment']
    saved = operation['pins_before']
    assert saved == operation['pins_after'] and set(saved) == set(config['pins']) | {str(paths['compile_config']), str(Path(roles['supervisor_path']).resolve())}
    equal_aliases(saved)
    toolchain = read(toolchain_path)
    assert toolchain['channel'] == 'nightly-2025-09-14'
    assert set(toolchain['resolved']) == set(toolchain['sha256']) == {'cargo', 'rustc', 'rustdoc', 'rustfmt'}
    tools = {toolchain['resolved'][name]: toolchain['sha256'][name] for name in toolchain['resolved']}
    assert len(tools) == 4 and saved.keys() - pins.keys() == tools.keys()
    assert (config['command'][0], config['environment']['RUSTC'], config['environment']['RUSTDOC']) == tuple(toolchain['resolved'][name] for name in ('cargo', 'rustc', 'rustdoc'))
    assert all(h == pins[p] for p, h in saved.items() if p in pins)
    assert all(digest(p) == saved[p] == h for p, h in tools.items())
    assert all(saved[p] == h for mapping in (read(paths['source_freeze'])['after_format'], roles['current_authorities']) for p, h in mapping.items())
    assert operation['stdout_sha256'] == pins[str(paths['compile_stdout'])] and operation['stderr_sha256'] == pins[str(paths['compile_stderr'])]
    rows = [json.loads(line) for line in encoded(paths['compile_stdout']).splitlines() if line.startswith(b'{')]
    selected = [r for r in rows if r.get('reason') == 'compiler-artifact' and r.get('executable') == artifact['path']]
    assert len(selected) == 1 and selected[0] == binding['cargo_artifact']
    row = selected[0]
    assert row['target']['name'] == 'slug_loading_v2' and row['target']['kind'] == ['lib']
    assert row['profile'] == dict(opt_level='0', debuginfo=0, debug_assertions=True, overflow_checks=True, test=True)
    assert row['features'] == artifact['features'] == []
    assert [r for r in rows if r.get('reason') == 'build-finished'] == [binding['build_finished']] == [dict(reason='build-finished', success=True)]
    assert artifact['compile_stem'] == 'compile-loading' and artifact['compile_operation_sha256'] == pins[str(paths['compile_operation'])]
    assert binding['artifact_sha256'] == artifact['sha256'] == pins[artifact['path']]
    return artifact


def authenticate_last_native(roles, after):
    """Saved actual native maps are historical metadata, never old helper execution."""
    prior = Path(roles['last_actual_native_root'])
    validate_roles(roles)
    assert prior == Path(roles['prior'])
    for name in ('native-config.json', 'native/operation.json', 'native/stdout', 'native/stderr', 'root-native-facts.json', 'next-frontier.json'):
        assert digest(prior / name) == roles['historical_pins'][str(prior / name)]
    for name in ('source-freeze.json', roles['checkpoint_name'], 'slug_core_v2-executable.json', 'artifact-binding.json'):
        assert digest(prior / name) == roles['immediate_pins'][str(prior / name)]
    freeze, checkpoint = read(prior / 'source-freeze.json'), read(prior / roles['checkpoint_name'])
    original, native = freeze['after_format'], read(prior / 'native-config.json')
    assert checkpoint['verdict'] == 'ACCEPT' and len(original) == 56
    assert roles['current_before'] == {**original, **CODE_BEFORE}
    assert original[MEMORY] == MEMORY_CURRENT and original[READER] == READER_CURRENT
    receipt_path = Path(roles['prior_receipt'])
    assert digest(receipt_path) == roles['immediate_pins'][str(receipt_path)]
    receipt = read(receipt_path)
    assert receipt['verdict'] == 'ACCEPT'
    assert receipt['baseline'] == checkpoint['baseline'] == freeze['baseline']
    assert receipt['contract_sha256'] == checkpoint['contract_sha256'] == digest(prior / 'packet-contract.md')
    assert receipt['source_pins'] == checkpoint['source_pins']
    assert all(receipt['source_pins'][p] == h for mapping in (original, freeze['new_authorities'], freeze['helper_pins']) for p, h in mapping.items())
    facts = read(prior / 'root-native-facts.json')
    assert receipt['native'] == facts
    for field, name in [('operation_sha256', 'native/operation.json'), ('config_sha256', 'native-config.json'), ('stdout_sha256', 'native/stdout')]:
        assert facts[field] == digest(prior / name) == receipt['evidence_sha256'][str(prior / name)]
    artifact, binding = read(prior / 'slug_core_v2-executable.json'), read(prior / 'artifact-binding.json')
    assert binding['source_freeze_sha256'] == digest(prior / 'source-freeze.json')
    assert binding['checkpoint_sha256'] == digest(prior / roles['checkpoint_name'])
    assert binding['artifact_descriptor_sha256'] == digest(prior / 'slug_core_v2-executable.json')
    assert binding['artifact_sha256'] == artifact['sha256'] and binding['compile_operation_sha256'] == artifact['compile_operation_sha256']
    assert artifact['features'] == ['default', 'native-probe-observer'] and artifact['compile_stem'] == 'compile-core'
    assert native['executable'] == artifact['path'] and native['executable_sha256'] == artifact['sha256']
    operation = read(prior / 'native/operation.json')
    assert operation['exit_code'] == 0 and operation['stop_reason'] is None and operation['joined'] and operation['owned_group_empty']
    assert operation['pins_before'] == operation['pins_after'] and operation['selected_count'] == operation['pass_count'] == 1
    assert operation['command'] == native['command'] and operation['environment'] == native['environment']
    pins = operation['pins_before']
    self_path = str(Path(roles['supervisor_path']).resolve())
    automatic = {str(prior / 'native-config.json'), self_path}
    assert isinstance(native['pins'], list) and len(native['pins']) == len(set(native['pins']))
    assert len(automatic) == 2 and not automatic & set(native['pins'])
    assert set(pins) == set(native['pins']) | automatic and len(pins) == len(native['pins']) + 2
    equal_aliases(pins)
    assert all(pins[p] == expected for p, expected in original.items())
    assert all(pins[p] == expected for p, expected in roles['current_authorities'].items())
    current_checkpoint = read(Path(roles['root']) / roles['checkpoint_name'])
    historical_helpers = ('scripts/v2_probe_evidence.py', 'scripts/v2_probe_evidence_tests.py', roles['supervisor_path'])
    for p in historical_helpers:
        assert pins[p] == freeze['helper_pins'][p] == checkpoint['source_pins'][p]
        assert digest(p) == current_checkpoint['source_pins'][p]
    assert pins[self_path] == pins[roles['supervisor_path']]
    assert digest(self_path) == current_checkpoint['source_pins'][self_path] == current_checkpoint['source_pins'][roles['supervisor_path']]
    assert all(pins[p] == expected for p, expected in checkpoint['source_pins'].items())
    old_loading = _prior_loading_artifact(roles, prior, pins)
    assert pins[old_loading['path']] == old_loading['sha256']
    for p, expected in pins.items():
        if p in CURRENT_CHANGED:
            assert expected == original[p] and digest(p) == after[p]
        elif p == artifact['path']:
            assert expected == artifact['sha256']  # Superseded Core executable is saved metadata only.
        elif p == old_loading['path']:
            assert expected == old_loading['sha256']  # Superseded Loading executable is metadata only.
        elif p not in historical_helpers and p != self_path:
            assert digest(p) == expected, p
    assert len(operation['source_bindings']) == len(native['sources']) == 361
    assert all(r['before'] == r['after'] == {k: row[k] for k in ('bytes', 'sha256')} and r['path'] == row['path'] for r, row in zip(operation['source_bindings'], native['sources']))
    assert operation['stdout_sha256'] == digest(prior / 'native/stdout') and operation['stderr_sha256'] == digest(prior / 'native/stderr')
    assert native['native_time_policy'] == TIME_POLICY and len(native['environment']) == 18
    return native


def _current_callers(roles, root, after):
    prior = Path(roles['prior']) / 'caller-source-pins.json'
    assert digest(prior) == roles['immediate_pins'][str(prior)]
    old, callers = read(prior), read(root / 'caller-source-pins.json')
    assert set(callers) == set(old) == {str(i) for i in range(1, 9)}
    assert old['2'] == dict(path=MEMORY, sha256=MEMORY_CURRENT, bytes=19055)
    assert roles['current_before'][MEMORY] == old['2']['sha256']
    core = CURRENT_OWNER_CHANGED[0]
    assert old['5']['path'] == core and old['5']['sha256'] == roles['current_before'][core]
    assert callers == {**old, '5': dict(path=core, sha256=after[core], bytes=Path(core).stat().st_size)}
    assert callers['2']['path'] == old['2']['path'] == MEMORY
    for row in callers.values():
        assert set(row) == {'path', 'sha256', 'bytes'}
        assert row['sha256'] == after[row['path']] == digest(row['path'])
        assert row['bytes'] == Path(row['path']).stat().st_size
    return callers


def _current_selectors(roles, root):
    prior = Path(roles['prior']) / 'core-selectors.json'
    assert digest(prior) == roles['immediate_pins'][str(prior)]
    donor, current = read(prior), read(root / 'core-selectors.json')
    assert set(current) == set(donor)
    assert all(current[k] == donor[k] for k in donor if k != 'ordinary')
    assert current['ordinary'] == donor['ordinary'] + CORE_ARENA_SELECTORS
    assert len(donor['ordinary']) == len(set(donor['ordinary'])) == 59
    ordinary = current['ordinary']
    assert ordinary[52:59] == roles['reader_test_selectors']
    assert len(ordinary) == len(set(ordinary)) == 61
    return ordinary


def qualify_direct_evidence(roles, root=None, current_freeze=None):
    """Authenticate fixed donors and current identity; do not execute or publish."""
    root = validate_roles(roles, root)
    for mapping in (roles['direct_pins'], roles['immediate_pins'], roles['historical_pins']):
        for path, expected in mapping.items():
            assert digest(path) == expected, path
    P, Q, L, I = [Path(p) for p in (roles['prior'], ROOTS['Q'], ROOTS['L'], ROOTS['I'])]
    previous = read(P / 'source-freeze.json')
    current, historical = roles['current_before'], read(Q / 'source-freeze.json')['after_format']
    assert current == {**previous['after_format'], **CODE_BEFORE}
    assert len(previous['after_format']) == 56 and len(current) == 79 and len(historical) == 52
    authenticate_current_checkpoint(roles, root)
    freeze = read(root / 'source-freeze.json')
    assert current_freeze is None or current_freeze == freeze
    after = validate_transition(roles, freeze)
    compiled = authenticate_current_compile(roles, root)
    assert previous['new_authorities'] == roles['current_authorities']
    assert read(Q / 'source-freeze.json')['new_authorities'] == previous['new_authorities']
    assert set(current) == set(historical) | set(roles['existing_current_only_sources'])
    assert not set(historical) & set(roles['existing_current_only_sources'])
    assert roles['existing_current_only_sources'] == {p: current[p] for p in roles['existing_current_only_sources']}
    owner_test = 'app/slug_core_v2/src/runtime/path_observation/scoped_directory/tests.rs'
    intro = read(I / 'source-freeze.json')
    assert intro['known_validation_sources_before'] == {owner_test: '8f922912cb3e433c2ceb5772b41cdffec9ef7813d73f903b1a99d1435ff1bb27'}
    assert intro['after_format'][owner_test] == current[owner_test] == intro['known_validation_sources_before'][owner_test]
    assert roles['current_before'][READER] == READER_CURRENT  # Introduction is separately fixed and pinned.
    exceptions = {**roles['private_core_before'], **roles['protected_diagnostic_before'], **roles['protected_loading_before']}
    assert exceptions == {p: historical[p] for p in exceptions}
    assert roles['current_private_before'] == {p: current[p] for p in roles['historical_private_paths']}
    assert roles['loading_private_before'] == {p: read(L / 'source-freeze.json')['after_format'][p] for p in roles['loading_private_before']}
    assert all(current[p] == expected for p, expected in historical.items() if p not in exceptions)
    for mapping in (after, roles['current_authorities']):
        for path, expected in mapping.items():
            assert digest(path) == expected, path
    _current_callers(roles, root, after)
    ordinary = _current_selectors(roles, root)
    required = roles['mandatory_projection_selectors'] + roles['mandatory_time_profile_selectors'] + roles['copy_count_selectors'] + [roles['mandatory_skylib_selector']]
    assert len(required) == len(set(required)) == 7 and all(ordinary.count(s) == 1 for s in required)
    assert read(L / 'loading-selectors.json')['ordinary'][:26] == read(Q / 'loading-selectors.json')['ordinary']
    assert len(read(L / 'loading-selectors.json')['ordinary']) == 29
    operations = {g['root'] + '/' + g['stem']: authenticate_operation(roles, g, freeze) for g in roles['gates']}
    for family in ('loading', 'bzlmod', 'syntax'):
        operations.update({str(root / stem): operation for stem, operation in compiled[family]['operations'].items()})
    for stem in ('compile-core', 'production-check'):
        gate = dict(root=str(HISTORY), stem=stem, count=0, kind='current-core', supervisor=str(HISTORY / 'run_gate.py'))
        operation = authenticate_operation(roles, gate, freeze)
        assert all(operation['pins_before'][p] == expected for p, expected in historical_compile_sources(roles).items())
        assert all(operation['pins_before'][p] == expected for p, expected in roles['current_authorities'].items())
        operations[str(HISTORY / stem)] = operation
    artifacts = [('slug_loading_v2', L, 'compile-loading', []), ('slug_bzlmod_v2', Q, 'compile-bzlmod', [])]
    for family, donor_root, stem, features in artifacts:
        artifact = read(donor_root / (family + '-executable.json'))
        assert artifact['features'] == features and artifact['compile_stem'] == stem
        assert artifact['compile_operation_sha256'] == digest(donor_root / stem / 'operation.json')
        # Both old Q/L descriptors and complete operation maps are metadata only.
    native = authenticate_last_native(roles, after)
    sources = qualified_sources(roles, root)
    assert sources == native['sources'] and len(sources) == 361
    fixture = read(Q / 'fixture-results.json')
    assert (fixture['selected'], fixture['passed'], fixture['deselected']) == (31, 31, 3)
    assert (fixture['object_count'], fixture['source_bytes']) == (35, 32440662)
    assert fixture['operation_sha256'] == digest(Q / 'fixture-tests/operation.json')
    assert fixture['stdout_sha256'] == digest(Q / 'fixture-tests/stdout')
    assert fixture['inventory_sha256'] == '6895d4ffee1075659d9db5709bf4a1418b0cc772ac7d95cbeaf472c14c669538'
    return dict(schema=roles['authority_schema'], direct_pins=dict(roles['direct_pins']),
                immediate_pins=dict(roles['immediate_pins']), source_paths=79, source_rows=361,
                compile_evidence='fresh-Core-Loading-Bzlmod-and-syntax-after79; historical-P1132-Q-L-metadata-only',
                historical_pins=dict(roles['historical_pins']), artifact=compiled['artifact'], last_actual_native_root=roles['last_actual_native_root'],
                loading_artifact=compiled['loading']['artifact'], bzlmod_artifact=compiled['bzlmod']['artifact'],
                syntax_artifact=compiled['syntax']['artifact'], syntax_binding_sha256=compiled['syntax']['artifact_binding_sha256'],
                bzlmod_binding_sha256=compiled['bzlmod']['artifact_binding_sha256'], current_loading_tests=36, current_bzlmod_tests=7, syntax_tests=12, focused_tests=104, total_fresh_tests=116,
                native_template_root=str(P),
                protected_tests=0, current_bzlmod_fresh=7, fixture_tests=31, portable_unproved=3,
                operation_sha256={path: digest(Path(path) / 'operation.json') for path in operations},
                private_core_before=roles['private_core_before'], private_core_after={p: after[p] for p in roles['historical_private_paths']},
                protected_diagnostic_before=roles['protected_diagnostic_before'],
                protected_diagnostic_after={p: after[p] for p in roles['protected_diagnostic_paths']},
                protected_loading_before=roles['protected_loading_before'],
                protected_loading_after={p: after[p] for p in roles['protected_loading_paths']},
                old_core_and_q_loading='metadata-only-no-physical-runtime-credit',
                old_l_loading='metadata-only-no-physical-runtime-credit',
                atomic_collection=False, source_certificate=False)
