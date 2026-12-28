"""Owned local controls for the fixed supervisor and direct evidence contract."""
import copy
import json
from pathlib import Path
import re
import sys
import tempfile
import time
import unittest
from unittest import mock

import v2_probe_supervisor as supervisor
import v2_probe_evidence as evidence


ROOT = None
SHARED = ('scripts/v2_probe_supervisor.py', 'scripts/v2_probe_evidence.py',
          'scripts/v2_probe_evidence_tests.py')


def dump(path, value):
    Path(path).write_text(json.dumps(value, indent=2) + '\n')


def control_root(args):
    assert len(args) == 1 and isinstance(args[0], str)
    root = Path(args[0])
    assert str(root) == args[0] and re.fullmatch(r'target/wp[1-9][0-9]*', args[0])
    roles = evidence.read(root / 'roles.json')
    assert roles['root'] == str(root)
    evidence.authenticate_current_checkpoint(roles, root)
    return root


class DirectEvidenceControls(unittest.TestCase):
    def setUp(self):
        self.roles = json.loads((ROOT / 'roles.json').read_text())

    def test_fixed_role_schema_counts_and_introduction(self):
        evidence.validate_roles(self.roles)
        for key, value in (('extra_owner', 'invented'), ('owner_test_introduction_root', 'target/wp1132'),
                           ('historical_compile_root', 'target/wp1134'), ('last_actual_native_root', 'target/wp1133'),
                           ('prior', 'target/wp1133'), ('prior_receipt', 'thoughts/shared/plans/slug-v2-subplans/wp1133-invented.json'),
                           ('core_counts', {**self.roles['core_counts'], 'current': 52}),
                           ('loading_counts', {'current': 29}), ('loading_counts', {'current': 32}), ('loading_counts', {'current': 34}), ('syntax_counts', {'current': 11}), ('bzlmod_counts', {'current': 6}), ('loading_test_selector', 'bzl_module::invented'),
                           ('source_counts', {**self.roles['source_counts'], 'current': 54}),
                           ('source_counts', {**self.roles['source_counts'], 'current': 59}),
                           ('source_counts', {**self.roles['source_counts'], 'current': 60}),
                           ('source_counts', {**self.roles['source_counts'], 'current': 61}),
                           ('source_counts', {**self.roles['source_counts'], 'current': 65}),
                           ('source_counts', {**self.roles['source_counts'], 'current': 66}),
                           ('source_counts', {**self.roles['source_counts'], 'current': 67}),
                           ('source_counts', {**self.roles['source_counts'], 'current': 68}),
                           ('source_counts', {**self.roles['source_counts'], 'current': 69}),
                           ('source_counts', {**self.roles['source_counts'], 'current': 70}),
                           ('source_counts', {**self.roles['source_counts'], 'current': 71}),
                           ('source_counts', {**self.roles['source_counts'], 'current': 72}),
                           ('source_counts', {**self.roles['source_counts'], 'current': 73}),
                           ('source_counts', {**self.roles['source_counts'], 'current': 74}),
                           ('source_counts', {**self.roles['source_counts'], 'current': 75}), ('source_counts', {**self.roles['source_counts'], 'current': 76}),
                           ('source_counts', {**self.roles['source_counts'], 'unchanged': 48}), ('source_counts', {**self.roles['source_counts'], 'unchanged': 47}),
                           ('native_time_policy', {**self.roles['native_time_policy'], 'native_outer_seconds': 33})):
            changed = copy.deepcopy(self.roles)
            changed[key] = value
            with self.assertRaises((AssertionError, KeyError, ValueError)):
                evidence.validate_roles(changed)

    def test_current_root_seam_and_escape_refusal(self):
        changed = copy.deepcopy(self.roles)
        alternate = Path('target/wp9999999999999999999')
        assert alternate != ROOT and not alternate.exists()
        changed['root'] = str(alternate)
        self.assertEqual(evidence.validate_roles(changed, alternate), alternate)
        with self.assertRaises(AssertionError):
            evidence.validate_roles(changed, ROOT)
        changed['root'] = str(ROOT) + '/../wp9999999999999999999'
        with self.assertRaises(AssertionError):
            evidence.validate_roles(changed)
        self.assertEqual(control_root([str(ROOT)]), ROOT)
        for args in ([], [str(ROOT), str(ROOT)], ['./' + str(ROOT)], [str(ROOT) + '/../wp1']):
            with self.assertRaises(AssertionError):
                control_root(args)
        changed = copy.deepcopy(self.roles); changed['root'] = str(alternate)
        with self.replaced_record(ROOT / 'roles.json', changed), self.assertRaises(AssertionError):
            control_root([str(ROOT)])
        cp = evidence.read(ROOT / self.roles['checkpoint_name']); cp['verdict'] = 'REJECT'
        with self.replaced_record(ROOT / self.roles['checkpoint_name'], cp), self.assertRaises(AssertionError):
            control_root([str(ROOT)])
        freeze = evidence.read(ROOT / 'source-freeze.json')
        freeze['helper_pins'][str(ROOT / 'roles.json')] = '0' * 64
        with self.replaced_record(ROOT / 'source-freeze.json', freeze), self.assertRaises(AssertionError):
            evidence.authenticate_current_checkpoint(self.roles, ROOT)

        # Different spellings in separate maps must agree before any file hashing.
        source = 'scripts/v2_test_preflight.py'
        alias = str(Path(source).absolute())
        cp = evidence.read(ROOT / self.roles['checkpoint_name'])
        freeze = evidence.read(ROOT / 'source-freeze.json')
        expected = cp['source_pins'][source]
        del freeze['helper_pins'][source]
        freeze['helper_pins'][alias] = expected
        original_read = evidence.read
        def with_alias(path):
            if Path(path) == ROOT / self.roles['checkpoint_name']:
                return cp
            if Path(path) == ROOT / 'source-freeze.json':
                return freeze
            return original_read(path)
        with mock.patch.object(evidence, 'read', side_effect=with_alias):
            evidence.authenticate_current_checkpoint(self.roles, ROOT)
            self.assertIn(source, cp['source_pins'])
            self.assertNotIn(source, freeze['helper_pins'])
            self.assertIn(alias, freeze['helper_pins'])
            with self.assertRaises(KeyError):
                evidence.authenticate_current_checkpoint(self.roles, ROOT, cp['source_pins'])
            freeze['helper_pins'][alias] = '0' * 64
            with mock.patch.object(evidence, '_actual_digest') as physical, self.assertRaises(AssertionError):
                evidence.authenticate_current_checkpoint(self.roles, ROOT)
            physical.assert_not_called()
            del freeze['helper_pins'][alias]
            freeze['helper_pins'][source] = '0' * 64
            with mock.patch.object(evidence, '_actual_digest') as physical, self.assertRaises(AssertionError):
                evidence.authenticate_current_checkpoint(self.roles, ROOT)
            physical.assert_not_called()

    def test_direct_pin_missing_and_wrong_alias_digest(self):
        changed = copy.deepcopy(self.roles)
        path = 'target/wp1131/source-freeze.json'
        del changed['direct_pins'][path]
        with self.assertRaises((AssertionError, KeyError, ValueError)):
            evidence.validate_roles(changed)
        changed = copy.deepcopy(self.roles)
        changed['direct_pins'][str(Path(path).absolute())] = '0' * 64
        with self.assertRaises((AssertionError, KeyError, ValueError)):
            evidence.validate_roles(changed)
        changed = copy.deepcopy(self.roles)
        changed['direct_pins'][path] = '0' * 64
        with self.assertRaises((AssertionError, KeyError, ValueError)):
            evidence.validate_roles(changed)

    def test_native_policy_count_order_and_environment_are_exact(self):
        config = json.loads((ROOT / 'native-policy-prototype.json').read_text())
        evidence.native_policy_equivalent(self.roles, config)
        for key, value in (('expected_count', 2), ('native_output_bytes', 64 << 20),
                           ('sources', list(reversed(config['sources']))),
                           ('command', config['command'] + ['--ignored']),
                           ('environment', {**config['environment'], 'RUST_BACKTRACE': '1'}),
                           ('native_time_policy', {**config['native_time_policy'], 'qualified_work_seconds': 27})):
            changed = copy.deepcopy(config)
            changed[key] = value
            with self.assertRaises((AssertionError, KeyError, ValueError)):
                evidence.native_policy_equivalent(self.roles, changed)
        for path in ('target/wp1131/source-freeze.json', str(evidence.COMPILE_FREEZE), str(evidence.READER_FREEZE), str(evidence.LOADING_FREEZE), 'scripts/v2_probe_evidence.py',
                     str(ROOT / 'loading-artifact-binding.json'), str(ROOT / 'loading-selectors.json'),
                     str(ROOT / 'loading-tests/operation.json'),
                     str(ROOT / 'syntax-artifact-binding.json'), str(ROOT / 'syntax-tests/operation.json'),
                     str(ROOT / 'bzlmod-artifact-binding.json'), str(ROOT / 'bzlmod-tests/operation.json'),
                     str(ROOT / 'fresh-artifact-policy.json'), str(ROOT / 'additional-code-before.json'),
                     str(ROOT / 'root-source-checkpoint.json')):
            changed = copy.deepcopy(config)
            changed['pins'].remove(path)
            with self.assertRaises((AssertionError, KeyError, ValueError)):
                evidence.native_policy_equivalent(self.roles, changed)


    def replaced_record(self, path, value):
        original = evidence.read
        return mock.patch.object(evidence, 'read', side_effect=lambda p: copy.deepcopy(value) if Path(p) == Path(path) else original(p))

    def test_literal_transition_rejects_extra_missing_and_false_after(self):
        freeze = evidence.read(ROOT / 'source-freeze.json')
        evidence.validate_transition(self.roles, freeze)
        third = next(p for p in freeze['before'] if p not in evidence.CURRENT_CHANGED)
        for field, key, value in [('after_format', third, '0' * 64), ('after_format', evidence.CHANGED[0], freeze['before'][evidence.CHANGED[0]])]:
            bad = copy.deepcopy(freeze); bad[field][key] = value
            with self.assertRaises(AssertionError):
                evidence.validate_transition(self.roles, bad)
        for key, value in [('changed', evidence.CURRENT_CHANGED[:1]), ('changed', list(reversed(evidence.CURRENT_CHANGED))), ('unchanged', 53), ('unchanged', 52), ('known_validation_sources_before', {third: '0' * 64}), ('new_gate_sources', {evidence.READER: evidence.READER_BEFORE}), ('new_gate_sources', {evidence.LOADING_TEST: evidence.LOADING_TEST_BEFORE})]:
            bad = copy.deepcopy(freeze); bad[key] = value
            with self.assertRaises(AssertionError):
                evidence.validate_transition(self.roles, bad)
        bad = copy.deepcopy(freeze); bad['after_format'][evidence.CHANGED[0]] = '0' * 64
        with self.replaced_record(ROOT / 'source-freeze.json', bad), self.assertRaises(AssertionError):
            evidence.authenticate_current_checkpoint(self.roles)
        original = evidence.digest
        for path in evidence.CURRENT_CHANGED:
            with mock.patch.object(evidence, 'digest', side_effect=lambda p, changed=path: freeze['before'][str(p)] if str(p) == changed else original(p)), self.assertRaises(AssertionError):
                evidence.authenticate_current_checkpoint(self.roles)
        for path in evidence.CURRENT_CHANGED:
            bad = copy.deepcopy(freeze); bad['after_format'][path] = bad['before'][path]
            with self.assertRaises(AssertionError):
                evidence.validate_transition(self.roles, bad)
        for path, old in ((evidence.MEMORY, evidence.MEMORY_BEFORE), (evidence.READER, evidence.READER_BEFORE),
                          (evidence.LOADING, evidence.LOADING_BEFORE), (evidence.LOADING_TEST, evidence.LOADING_TEST_BEFORE)):
            bad = copy.deepcopy(freeze); bad['after_format'][path] = old
            if path in evidence.CURRENT_CHANGED:
                self.assertEqual(evidence.validate_transition(self.roles, bad), bad['after_format'])
                with self.replaced_record(ROOT / 'source-freeze.json', bad), self.assertRaises(AssertionError):
                    evidence.authenticate_current_checkpoint(self.roles)
            else:
                with self.assertRaises(AssertionError):
                    evidence.validate_transition(self.roles, bad)
            bad_roles = copy.deepcopy(self.roles); bad_roles['current_before'][path] = old
            with self.assertRaises(AssertionError):
                evidence.validate_roles(bad_roles)
        for key in ('known_validation_sources_before', 'current_before', 'existing_current_only_sources'):
            bad_roles = copy.deepcopy(self.roles); bad_roles[key][evidence.LOADING_TEST] = '0' * 64
            with self.assertRaises(AssertionError):
                evidence.validate_roles(bad_roles)
        for path in evidence.CODE_BEFORE:
            for field in ('before', 'after_format', 'known_validation_sources_before', 'new_gate_sources'):
                bad = copy.deepcopy(freeze); del bad[field][path]
                with self.assertRaises((AssertionError, KeyError)):
                    evidence.validate_transition(self.roles, bad)
            bad = copy.deepcopy(freeze); bad['before'][path] = '0' * 64
            with self.assertRaises(AssertionError):
                evidence.validate_transition(self.roles, bad)
            bad_roles = copy.deepcopy(self.roles); bad_roles['known_validation_sources_before'][path] = '0' * 64
            with self.assertRaises(AssertionError):
                evidence.validate_roles(bad_roles)
            bad = copy.deepcopy(freeze); bad['after_format'][path] = bad['new_gate_sources'][path] = '0' * 64
            bad_roles = copy.deepcopy(self.roles); bad_roles['new_gate_sources'][path] = '0' * 64
            with self.replaced_record(ROOT / 'source-freeze.json', bad), self.assertRaises(AssertionError):
                evidence.authenticate_current_checkpoint(bad_roles)

        introduced = 'starlark-rust/starlark/src/values/layout/heap/allocator/alloc/per_thread.rs'
        writer = 'starlark-rust/starlark/src/eval/bc/writer.rs'
        chunk_part = 'starlark-rust/starlark/src/values/layout/heap/allocator/alloc/chunk_part.rs'
        for path in ('starlark-rust/starlark/src/eval/compiler/stmt.rs', introduced, writer, chunk_part, *list(evidence.CODE_BEFORE)[-3:]):
            for field in ('before', 'after_format', 'known_validation_sources_before', 'new_gate_sources'):
                bad = copy.deepcopy(freeze); bad[field][path + '.invented'] = bad[field].pop(path)
                with self.assertRaises(AssertionError):
                    evidence.validate_transition(self.roles, bad)
        declaration_path = ROOT / 'additional-code-before.json'
        declaration = evidence.read(declaration_path)
        for path in (introduced, writer, chunk_part, *list(evidence.CODE_BEFORE)[-3:]):
            for mutation in ('missing', 'extra', 'wrong'):
                bad = copy.deepcopy(declaration)
                if mutation == 'missing':
                    del bad['sha256'][path]
                elif mutation == 'extra':
                    bad['sha256'][path + '.invented'] = evidence.CODE_BEFORE[path]
                else:
                    bad['sha256'][path] = '0' * 64
                with self.replaced_record(declaration_path, bad), self.assertRaises(AssertionError):
                    evidence._code_declarations(self.roles, ROOT)

        for field in ('before', 'after_format', 'known_validation_sources_before', 'new_gate_sources'):
            bad = copy.deepcopy(freeze); bad[field] = dict(reversed(list(bad[field].items())))
            with self.assertRaises(AssertionError):
                evidence.validate_transition(self.roles, bad)
        bad_roles = copy.deepcopy(self.roles); bad_roles['current_before'][evidence.LOADING] = '0' * 64
        with self.assertRaises(AssertionError):
            evidence.validate_roles(bad_roles)
        after = freeze['after_format']
        callers_path = ROOT / 'caller-source-pins.json'; callers = evidence._current_callers(self.roles, ROOT, after)
        for row, field, value in [('1', 'sha256', '0' * 64), ('2', 'path', callers['1']['path']),
                                  ('2', 'sha256', evidence.MEMORY_BEFORE), ('2', 'bytes', callers['2']['bytes'] + 1), ('5', 'sha256', self.roles['current_before'][evidence.CURRENT_OWNER_CHANGED[0]])]:
            bad = copy.deepcopy(callers); bad[row][field] = value
            with self.replaced_record(callers_path, bad), self.assertRaises(AssertionError):
                evidence._current_callers(self.roles, ROOT, after)
        selectors_path = ROOT / 'core-selectors.json'; evidence._current_selectors(self.roles, ROOT)
        for index in (0, 52, 59, 60):
            bad = evidence.read(selectors_path); bad['ordinary'][index] = 'invented::selector'
            with self.replaced_record(selectors_path, bad), self.assertRaises(AssertionError):
                evidence._current_selectors(self.roles, ROOT)
        loading_path = ROOT / 'loading-selectors.json'
        evidence._current_loading_selectors(self.roles, ROOT)
        for index in (0, 29, 30, 31, 34, 35):
            bad = evidence.read(loading_path); bad['ordinary'][index] = 'invented::selector'
            with self.replaced_record(loading_path, bad), self.assertRaises(AssertionError):
                evidence._current_loading_selectors(self.roles, ROOT)

    def test_fresh_compile_profile_features_and_old_artifact_refuse(self):
        source = 'starlark-rust/starlark/src/eval/compiler/stmt.rs'
        artifact = evidence.read(ROOT / 'slug_core_v2-executable.json')['path']
        original_digest, original_actual = evidence.digest, evidence._actual_digest
        counts, memos = {}, []
        def counted(path):
            key = str(path)
            if key in (source, artifact):
                counts[key] = counts.get(key, 0) + 1
            return original_digest(path)
        def observed_actual(path, actual):
            if not any(actual is previous for previous in memos):
                memos.append(actual)
            return original_actual(path, actual)
        with mock.patch.object(evidence, 'digest', side_effect=counted), mock.patch.object(evidence, '_actual_digest', side_effect=observed_actual):
            evidence.authenticate_current_compile(self.roles)
        self.assertEqual(counts, {source: 1, artifact: 1})
        self.assertEqual(len(memos), 1)
        operation_path = ROOT / 'production-check/operation.json'
        bad_operation = evidence.read(operation_path)
        for field in ('pins_before', 'pins_after'):
            bad_operation[field][source] = '0' * 64
        with self.replaced_record(operation_path, bad_operation), mock.patch.object(evidence, '_actual_digest', side_effect=observed_actual), self.assertRaises(AssertionError) as conflict:
            evidence.authenticate_current_compile(self.roles)
        self.assertEqual(conflict.exception.args, (source,))
        self.assertIsNot(memos[0], memos[-1])
        self.assertIn(source, memos[-1])
        self.assertEqual(memos[-1][source], original_digest(source))
        with mock.patch.object(evidence, 'digest', side_effect=lambda path: '0' * 64 if str(path) == source else original_digest(path)), self.assertRaises(AssertionError):
            evidence.authenticate_current_checkpoint(self.roles)
        failed = {}
        with mock.patch.object(evidence, 'digest', side_effect=OSError('digest failed')), self.assertRaises(OSError):
            evidence._actual_digest(source, failed)
        self.assertEqual(failed, {})
        paths = [ROOT / 'slug_core_v2-executable.json', ROOT / 'artifact-binding.json']
        old = evidence.read(Path(self.roles['prior']) / 'slug_core_v2-executable.json')
        with self.replaced_record(paths[0], old), self.assertRaises(AssertionError):
            evidence.authenticate_current_compile(self.roles)
        binding = evidence.read(paths[1])
        for field, value in [('features', ['default']), ('profile', {**binding['cargo_artifact']['profile'], 'opt_level': '0'})]:
            bad = copy.deepcopy(binding); bad['cargo_artifact'][field] = value
            with self.replaced_record(paths[1], bad), self.assertRaises(AssertionError):
                evidence.authenticate_current_compile(self.roles)
        bad = copy.deepcopy(binding); bad['checkpoint_sha256'] = '0' * 64
        with self.replaced_record(paths[1], bad), self.assertRaises(AssertionError):
            evidence.authenticate_current_compile(self.roles)
        # Core artifact staging does not read the not-yet-published Loading binding.
        original_read = evidence.read
        def without_loading_binding(path):
            assert Path(path) != ROOT / 'loading-artifact-binding.json'
            return original_read(path)
        with mock.patch.object(evidence, 'read', side_effect=without_loading_binding), mock.patch.object(evidence, 'digest', side_effect=counted), mock.patch.object(evidence, '_actual_digest', side_effect=observed_actual):
            evidence.authenticate_current_compile(self.roles, include_production=False)
        self.assertEqual(counts, {source: 2, artifact: 2})
        self.assertIsNot(memos[-1], memos[-2])
        evidence._authenticate_current_loading(self.roles, include_tests=False)
        loading_descriptor = ROOT / 'slug_loading_v2-executable.json'
        old_loading = evidence.read(Path(evidence.ROOTS['L']) / 'slug_loading_v2-executable.json')
        with self.replaced_record(loading_descriptor, old_loading), self.assertRaises(AssertionError):
            evidence._authenticate_current_loading(self.roles, include_tests=False)
        loading_binding = ROOT / 'loading-artifact-binding.json'
        for field, value in [('features', ['default']), ('profile', {**evidence.read(loading_binding)['cargo_artifact']['profile'], 'opt_level': '1'})]:
            bad = evidence.read(loading_binding); bad['cargo_artifact'][field] = value
            with self.replaced_record(loading_binding, bad), self.assertRaises(AssertionError):
                evidence._authenticate_current_loading(self.roles, include_tests=False)
        bad = evidence.read(loading_binding); bad['checkpoint_sha256'] = '0' * 64
        with self.replaced_record(loading_binding, bad), self.assertRaises(AssertionError):
            evidence._authenticate_current_loading(self.roles, include_tests=False)
        for family, label, count in [('starlark_syntax', 'syntax', 12), ('slug_bzlmod_v2', 'bzlmod', 7)]:
            original_read = evidence.read
            def without_family_bodies(path):
                assert Path(path) not in {ROOT / (label + '-tests/operation.json'), ROOT / (label + '-list/operation.json')}
                return original_read(path)
            with mock.patch.object(evidence, 'read', side_effect=without_family_bodies):
                evidence._authenticate_current_parser_family(self.roles, ROOT, family, include_tests=False)
            policy_path = ROOT / 'compile-command-policy.json'
            bad = evidence.read(policy_path); bad['compile-' + label]['command'].append('--release')
            with self.replaced_record(policy_path, bad), self.assertRaises(AssertionError):
                evidence._authenticate_current_parser_family(self.roles, ROOT, family, include_tests=False)
            descriptor = ROOT / (family + '-executable.json')
            binding_path = ROOT / (label + '-artifact-binding.json')
            binding = evidence.read(binding_path)
            for field, value in [('features', ['default']), ('profile', {**binding['cargo_artifact']['profile'], 'opt_level': '1'}),
                                 ('target', {**binding['cargo_artifact']['target'], 'name': 'slug_loading_v2'})]:
                bad = copy.deepcopy(binding); bad['cargo_artifact'][field] = value
                with self.replaced_record(binding_path, bad), self.assertRaises(AssertionError):
                    evidence._authenticate_current_parser_family(self.roles, ROOT, family, include_tests=False)
            old = evidence.read(Path(evidence.ROOTS['Q']) / 'slug_bzlmod_v2-executable.json')
            with self.replaced_record(descriptor, old), self.assertRaises(AssertionError):
                evidence._authenticate_current_parser_family(self.roles, ROOT, family, include_tests=False)
            original = evidence.digest; artifact = evidence.read(descriptor)
            with mock.patch.object(evidence, 'digest', side_effect=lambda p: '0' * 64 if str(p) == artifact['path'] else original(p)), self.assertRaises(AssertionError):
                evidence._authenticate_current_parser_family(self.roles, ROOT, family, include_tests=False)
            selectors_path = ROOT / (label + '-selectors.json')
            for bad_names in ([], ['invented::selector'] * count, list(reversed(evidence.read(selectors_path)['ordinary']))):
                with self.replaced_record(selectors_path, {'ordinary': bad_names}), self.assertRaises(AssertionError):
                    evidence._authenticate_current_parser_family(self.roles, ROOT, family)
            operation_path = ROOT / (label + '-tests/operation.json')
            for missing in (next(iter(evidence.CODE_BEFORE)), 'starlark-rust/starlark/src/eval/compiler/stmt.rs'):
                bad = evidence.read(operation_path)
                del bad['pins_before'][missing]; del bad['pins_after'][missing]
                with self.replaced_record(operation_path, bad), self.assertRaises(AssertionError):
                    evidence._authenticate_current_parser_family(self.roles, ROOT, family)


    def test_historical_complete_map_and_protected_artifact_stay_strict(self):
        freeze = evidence.read(ROOT / 'source-freeze.json')
        gate = dict(root=str(evidence.HISTORY), stem='compile-core', count=0, kind='current-core', supervisor=str(evidence.HISTORY / 'run_gate.py'))
        package_path = evidence.PACKAGE_ATTEMPT_TEST
        package_gates = [gate, *[g for g in self.roles['gates'] if g['stem'] in ('compile-bzlmod', 'compile-loading')]]
        for package_gate in package_gates:
            operation_path = Path(package_gate['root']) / package_gate['stem'] / 'operation.json'
            for replacement in (None, freeze['after_format'][package_path]):
                altered = evidence.read(operation_path)
                for mapping in ('pins_before', 'pins_after'):
                    if replacement is None:
                        del altered[mapping][package_path]
                    else:
                        altered[mapping][package_path] = replacement
                with self.replaced_record(operation_path, altered), self.assertRaises((AssertionError, KeyError)):
                    evidence.authenticate_operation(self.roles, package_gate, freeze)
            original_digest = evidence.digest
            with mock.patch.object(evidence, 'digest', side_effect=lambda p: evidence.PACKAGE_ATTEMPT_TEST_BEFORE if str(p) == package_path else original_digest(p)), self.assertRaises(AssertionError):
                evidence.authenticate_operation(self.roles, package_gate, freeze)
        path = evidence.HISTORY / 'compile-core/operation.json'; bad = evidence.read(path)
        missing = evidence.CHANGED[0]
        del bad['pins_before'][missing]; del bad['pins_after'][missing]
        with self.replaced_record(path, bad), self.assertRaises(AssertionError):
            evidence.authenticate_operation(self.roles, gate, freeze)
        bad = evidence.read(path)
        bad['pins_before'][evidence.LOADING] = bad['pins_after'][evidence.LOADING] = freeze['after_format'][evidence.LOADING]
        with self.replaced_record(path, bad), self.assertRaises(AssertionError):
            evidence.authenticate_operation(self.roles, gate, freeze)
        bad = evidence.read(path)
        for p in evidence.CHANGED + [evidence.MEMORY, evidence.LOADING]:
            bad['pins_before'][p] = bad['pins_after'][p] = self.roles['current_before'][p]
        with self.replaced_record(path, bad), self.assertRaises(AssertionError):
            evidence.authenticate_operation(self.roles, gate, freeze)
        original = evidence.digest
        with mock.patch.object(evidence, 'digest', side_effect=lambda p: '0' * 64 if Path(p) == evidence.COMPILE_FREEZE else original(p)), self.assertRaises(AssertionError):
            evidence.historical_compile_sources(self.roles)
        cp_path = ROOT / self.roles['checkpoint_name']
        for required in (evidence.COMPILE_FREEZE, evidence.READER_FREEZE, evidence.LOADING_FREEZE):
            bad = evidence.read(cp_path); del bad['source_pins'][str(required)]
            with self.replaced_record(cp_path, bad), self.assertRaises((AssertionError, KeyError)):
                evidence.authenticate_current_checkpoint(self.roles)
        with mock.patch.object(evidence, 'digest', side_effect=lambda p: '0' * 64 if Path(p) == evidence.READER_FREEZE else original(p)), self.assertRaises(AssertionError):
            evidence.historical_compile_sources(self.roles)
        for field, mapping in [('known_validation_sources_before', {evidence.READER: evidence.READER_CURRENT}),
                               ('new_gate_sources', {evidence.READER: evidence.READER_BEFORE})]:
            bad = evidence.read(evidence.READER_FREEZE); bad[field] = mapping
            with self.replaced_record(evidence.READER_FREEZE, bad), self.assertRaises(AssertionError):
                evidence.authenticate_current_checkpoint(self.roles)
        with mock.patch.object(evidence, 'digest', side_effect=lambda p: '0' * 64 if Path(p) == evidence.LOADING_FREEZE else original(p)), self.assertRaises(AssertionError):
            evidence.authenticate_current_checkpoint(self.roles)
        for field, value in [('changed', evidence.CHANGED), ('unchanged', 54),
                             ('known_validation_sources_before', {}), ('new_gate_sources', {evidence.LOADING_TEST: evidence.LOADING_TEST_BEFORE})]:
            bad = evidence.read(evidence.LOADING_FREEZE); bad[field] = value
            with self.replaced_record(evidence.LOADING_FREEZE, bad), self.assertRaises(AssertionError):
                evidence.authenticate_current_checkpoint(self.roles)
        for path, value in ((evidence.LOADING, evidence.LOADING_BEFORE), (evidence.LOADING_TEST, evidence.LOADING_TEST_BEFORE)):
            bad = evidence.read(evidence.LOADING_FREEZE); bad['after_format'][path] = value
            with self.replaced_record(evidence.LOADING_FREEZE, bad), self.assertRaises(AssertionError):
                evidence.authenticate_current_checkpoint(self.roles)
        bad = evidence.read(evidence.COMPILE_FREEZE); bad['after_format'][evidence.MEMORY] = evidence.MEMORY_CURRENT
        with self.replaced_record(evidence.COMPILE_FREEZE, bad), self.assertRaises(AssertionError):
            evidence.historical_compile_sources(self.roles)
        bad = evidence.read(evidence.COMPILE_FREEZE); bad['after_format'][evidence.LOADING] = freeze['after_format'][evidence.LOADING]
        with self.replaced_record(evidence.COMPILE_FREEZE, bad), self.assertRaises(AssertionError):
            evidence.historical_compile_sources(self.roles)
        prior = Path(self.roles['last_actual_native_root'])
        native_path = prior / 'native/operation.json'
        evidence.authenticate_last_native(self.roles, freeze['after_format'])
        supervisor_path = self.roles['supervisor_path']
        supervisor_aliases = (supervisor_path, str(Path(supervisor_path).resolve()))
        current_cp = ROOT / self.roles['checkpoint_name']
        helper_records = [
            (native_path, ('pins_before', 'pins_after'), alias) for alias in supervisor_aliases
        ] + [
            (prior / 'source-freeze.json', ('helper_pins',), supervisor_path),
            (prior / self.roles['checkpoint_name'], ('source_pins',), supervisor_path),
        ] + [
            (current_cp, ('source_pins',), alias) for alias in supervisor_aliases
        ]
        for record, fields, alias in helper_records:
            for replacement in (None, '0' * 64):
                bad = evidence.read(record)
                for field in fields:
                    if replacement is None:
                        del bad[field][alias]
                    else:
                        bad[field][alias] = replacement
                with self.subTest(record=str(record), alias=alias, replacement=replacement), \
                        self.replaced_record(record, bad), self.assertRaises((AssertionError, KeyError)):
                    evidence.authenticate_last_native(self.roles, freeze['after_format'])
        original_digest = evidence.digest
        for alias in supervisor_aliases:
            with self.subTest(physical_alias=alias), mock.patch.object(
                    evidence, 'digest', side_effect=lambda p, alias=alias:
                    '0' * 64 if str(p) == alias else original_digest(p)), self.assertRaises(AssertionError):
                evidence.authenticate_last_native(self.roles, freeze['after_format'])
        old_loading = evidence.read(Path(evidence.ROOTS['L']) / 'slug_loading_v2-executable.json')
        with self.replaced_record(prior / 'slug_loading_v2-executable.json', old_loading), self.assertRaises(AssertionError):
            evidence.authenticate_last_native(self.roles, freeze['after_format'])
        prior_binding = prior / 'loading-artifact-binding.json'
        for field, value in [('profile', {**evidence.read(prior_binding)['cargo_artifact']['profile'], 'opt_level': '1'}), ('features', ['default'])]:
            bad = evidence.read(prior_binding); bad['cargo_artifact'][field] = value
            with self.replaced_record(prior_binding, bad), self.assertRaises(AssertionError):
                evidence.authenticate_last_native(self.roles, freeze['after_format'])
        bad = evidence.read(prior_binding); bad['compile_operation_sha256'] = '0' * 64
        with self.replaced_record(prior_binding, bad), self.assertRaises(AssertionError):
            evidence.authenticate_last_native(self.roles, freeze['after_format'])
        for p in (evidence.CHANGED[0], str(Path(self.roles['supervisor_path']).resolve())):
            bad = evidence.read(native_path)
            del bad['pins_before'][p]; del bad['pins_after'][p]
            with self.replaced_record(native_path, bad), self.assertRaises(AssertionError):
                evidence.authenticate_last_native(self.roles, freeze['after_format'])
        for record, field, p in [(prior / self.roles['checkpoint_name'], 'source_pins', 'scripts/v2_probe_evidence.py'),
                                 (prior / 'source-freeze.json', 'helper_pins', 'scripts/v2_probe_evidence_tests.py')]:
            bad = evidence.read(record); bad[field][p] = '0' * 64
            with self.replaced_record(record, bad), self.assertRaises(AssertionError):
                evidence.authenticate_last_native(self.roles, freeze['after_format'])
        # No arbitrary third source/helper exception, even when the recorded maps agree.
        third = 'scripts/v2_test_preflight.py'; bad = evidence.read(native_path)
        bad['pins_before'][third] = bad['pins_after'][third] = '0' * 64
        cp = evidence.read(prior / self.roles['checkpoint_name']); cp['source_pins'][third] = '0' * 64
        original_read = evidence.read
        replacements = {native_path: bad, prior / self.roles['checkpoint_name']: cp}
        with mock.patch.object(evidence, 'read', side_effect=lambda p: copy.deepcopy(replacements[Path(p)]) if Path(p) in replacements else original_read(p)), self.assertRaises(AssertionError):
            evidence.authenticate_last_native(self.roles, freeze['after_format'])
        bad = evidence.read(prior / 'slug_core_v2-executable.json'); bad['sha256'] = '0' * 64
        with self.replaced_record(prior / 'slug_core_v2-executable.json', bad), self.assertRaises(AssertionError):
            evidence.authenticate_last_native(self.roles, freeze['after_format'])
        receipt_path = Path(self.roles['prior_receipt'])
        for field, value in [('verdict', 'REJECT'), ('baseline', self.roles['baseline']),
                             ('contract_sha256', self.roles['contract_sha256']), ('source_pins', {})]:
            bad = evidence.read(receipt_path); bad[field] = value
            with self.replaced_record(receipt_path, bad), self.assertRaises(AssertionError):
                evidence.authenticate_last_native(self.roles, freeze['after_format'])
        bad = evidence.read(receipt_path); bad['native']['operation_sha256'] = '0' * 64
        with self.replaced_record(receipt_path, bad), self.assertRaises(AssertionError):
            evidence.authenticate_last_native(self.roles, freeze['after_format'])
        bad_roles = copy.deepcopy(self.roles); bad_roles['immediate_pins'][str(receipt_path)] = '0' * 64
        with self.assertRaises(AssertionError):
            evidence.authenticate_last_native(bad_roles, freeze['after_format'])
        config_path = prior / 'native-config.json'; config = evidence.read(config_path)
        for extra in (config['pins'][0], str(config_path), str(Path(self.roles['supervisor_path']).resolve())):
            bad = copy.deepcopy(config); bad['pins'].append(extra)
            with self.replaced_record(config_path, bad), self.assertRaises(AssertionError):
                evidence.authenticate_last_native(self.roles, freeze['after_format'])
        gate = next(g for g in self.roles['gates'] if g['kind'] == 'loading' and g['stem'] == 'loading-tests')
        artifact = evidence.read(Path(evidence.ROOTS['L']) / 'slug_loading_v2-executable.json')
        original = evidence.digest
        # The old Loading executable is metadata only, even if that physical path is replaced.
        with mock.patch.object(evidence, 'digest', side_effect=lambda p: '0' * 64 if str(p) == artifact['path'] else original(p)):
            evidence.authenticate_operation(self.roles, gate, freeze)
            evidence.authenticate_last_native(self.roles, freeze['after_format'])
        fresh = evidence.read(ROOT / 'slug_loading_v2-executable.json')
        with mock.patch.object(evidence, 'digest', side_effect=lambda p: '0' * 64 if str(p) == fresh['path'] else original(p)), self.assertRaises(AssertionError):
            evidence._authenticate_current_loading(self.roles, include_tests=False)
        operation_path = Path(evidence.ROOTS['L']) / 'loading-tests/operation.json'
        bad = evidence.read(operation_path); bad['pins_before'][evidence.LOADING] = bad['pins_after'][evidence.LOADING] = freeze['after_format'][evidence.LOADING]
        with self.replaced_record(operation_path, bad), self.assertRaises(AssertionError):
            evidence.authenticate_operation(self.roles, gate, freeze)
        old_q_gate = next(g for g in self.roles['gates'] if g['kind'] == 'bzlmod' and g['stem'] == 'bzlmod-tests')
        old_q = evidence.read(Path(evidence.ROOTS['Q']) / 'slug_bzlmod_v2-executable.json')
        with mock.patch.object(evidence, 'digest', side_effect=lambda p: '0' * 64 if str(p) == old_q['path'] else original(p)):
            evidence.authenticate_operation(self.roles, old_q_gate, freeze)
        history_gate = dict(root=str(evidence.HISTORY), stem='compile-core', count=0,
                            kind='current-core', supervisor=str(evidence.HISTORY / 'run_gate.py'))
        fixture_gate = next(g for g in self.roles['gates'] if g['kind'] == 'fixture')
        for changed_owner in evidence.CURRENT_OWNER_CHANGED:
            for historical_gate in (old_q_gate, gate, history_gate, fixture_gate):
                historical_path = Path(historical_gate['root']) / historical_gate['stem'] / 'operation.json'
                for replacement in (None, freeze['after_format'][changed_owner]):
                    bad = evidence.read(historical_path)
                    for field in ('pins_before', 'pins_after'):
                        if replacement is None:
                            del bad[field][changed_owner]
                        else:
                            bad[field][changed_owner] = replacement
                    with self.replaced_record(historical_path, bad), self.assertRaises((AssertionError, KeyError)):
                        evidence.authenticate_operation(self.roles, historical_gate, freeze)
                with mock.patch.object(evidence, 'digest', side_effect=lambda p, owner=changed_owner: self.roles['current_before'][owner] if str(p) == owner else original(p)), self.assertRaises(AssertionError):
                    evidence.authenticate_operation(self.roles, historical_gate, freeze)
        for historical_gate in (old_q_gate, gate, history_gate, fixture_gate):
            saved_path = Path(historical_gate['root']) / historical_gate['stem'] / 'operation.json'
            for compiler in ('starlark-rust/starlark/src/eval/compiler/module.rs',
                             'starlark-rust/starlark/src/eval/compiler/expr.rs',
                             'starlark-rust/starlark/src/eval/bc/compiler/expr.rs',
                             'starlark-rust/starlark/src/eval/bc/instr_arg.rs',
                             'starlark-rust/starlark/src/eval/bc/instr_impl.rs',
                             'starlark-rust/starlark/src/tests/uncategorized.rs',
                             'starlark-rust/starlark/src/eval/compiler/stmt.rs'):
                bad = evidence.read(saved_path)
                self.assertNotIn(compiler, bad['pins_before'])
                self.assertNotIn(compiler, bad['pins_after'])
                bad['pins_before'][compiler] = bad['pins_after'][compiler] = freeze['after_format'][compiler]
                with self.replaced_record(saved_path, bad), self.assertRaises(AssertionError):
                    evidence.authenticate_operation(self.roles, historical_gate, freeze)
            bad = evidence.read(saved_path)
            del bad['pins_before']['Cargo.lock']; del bad['pins_after']['Cargo.lock']
            with self.replaced_record(saved_path, bad), self.assertRaises(AssertionError):
                evidence.authenticate_operation(self.roles, historical_gate, freeze)
            for source_path in [*evidence.ROOT_EXTERNAL_CHANGED, 'Cargo.lock']:
                # Saved frame hashes remain historical, even if both maps agree.
                bad = evidence.read(saved_path)
                bad['pins_before'][source_path] = bad['pins_after'][source_path] = freeze['after_format'][source_path]
                with self.subTest(root=historical_gate['root'], source=source_path, kind='saved-row'), self.replaced_record(saved_path, bad), self.assertRaises(AssertionError):
                    evidence.authenticate_operation(self.roles, historical_gate, freeze)
                # Historical routing never skips the current physical identity.
                with self.subTest(root=historical_gate['root'], source=source_path, kind='physical'), mock.patch.object(evidence, 'digest', side_effect=lambda p, source_path=source_path: '0' * 64 if str(p) == source_path else original(p)), self.assertRaises(AssertionError):
                    evidence.authenticate_operation(self.roles, historical_gate, freeze)
            for value in ('0' * 64, self.roles['current_before']['Cargo.lock']):
                bad = evidence.read(saved_path)
                bad['pins_before']['Cargo.lock'] = bad['pins_after']['Cargo.lock'] = value
                if value != self.roles['current_before']['Cargo.lock']:
                    with self.replaced_record(saved_path, bad), self.assertRaises(AssertionError):
                        evidence.authenticate_operation(self.roles, historical_gate, freeze)
                with mock.patch.object(evidence, 'digest', side_effect=lambda p, value=value: value if str(p) == 'Cargo.lock' else original(p)), self.assertRaises(AssertionError):
                    evidence.authenticate_operation(self.roles, historical_gate, freeze)
        protected = evidence.read(ROOT / 'slug_bzlmod_v2-executable.json')
        prototype = evidence.read(ROOT / 'native-policy-prototype.json')
        with mock.patch.object(evidence, 'digest', side_effect=lambda p: '0' * 64 if str(p) == protected['path'] else original(p)), self.assertRaises(AssertionError):
            evidence.native_policy_equivalent(self.roles, prototype)
        # Named physical-source replacements never expand to an unrelated source.
        third = next(p for p in self.roles['current_before'] if p not in evidence.CURRENT_CHANGED and p not in self.roles['loading_private_before'])
        with mock.patch.object(evidence, 'digest', side_effect=lambda p: '0' * 64 if str(p) == third else original(p)), self.assertRaises(AssertionError):
            evidence.authenticate_operation(self.roles, gate, freeze)
        bad_roles = copy.deepcopy(self.roles); bad_roles['historical_pins']['target/wp1133/native/operation.json'] = '0' * 64
        with self.assertRaises(AssertionError):
            evidence.validate_roles(bad_roles)


class SupervisorControls(unittest.TestCase):
    def setUp(self):
        self.scratch = tempfile.TemporaryDirectory(prefix='owned-control-', dir=ROOT)
        self.addCleanup(self.scratch.cleanup)
        self.root = Path(self.scratch.name)
        self.program = self.root / 'child.py'
        self.program.write_text("print('owned local child')\n")
        self.executable = str(Path(sys.executable).resolve())
        self.roles = dict(root=str(self.root), supervisor_path=SHARED[0],
                          baseline='owned fixture', contract_sha256='owned fixture')
        dump(self.root / 'roles.json', self.roles)
        self.checkpoint = dict(verdict='ACCEPT', baseline=self.roles['baseline'],
                               contract_sha256=self.roles['contract_sha256'], source_pins={})
        self.config = dict(mode='list', stem='child', command=[self.executable, str(self.program)],
                           environment={'RUST_BACKTRACE': '0'}, executable=self.executable,
                           executable_sha256=supervisor.digest(self.executable), pins=[])
        self.seal()

    def seal(self):
        dump(self.root / 'roles.json', self.roles)
        pins = {path: supervisor.digest(path) for path in SHARED}
        pins[str(self.root / 'roles.json')] = supervisor.digest(self.root / 'roles.json')
        pins[str(self.program)] = supervisor.digest(self.program)
        self.checkpoint['source_pins'] = pins
        dump(self.root / 'root-source-checkpoint.json', self.checkpoint)
        dump(self.root / 'source-freeze.json', dict(helper_pins=pins))
        self.config['pins'] = list(pins) + [str(self.root / 'root-source-checkpoint.json'),
                                          str(self.root / 'source-freeze.json'), self.executable]
        self.config_path = self.root / 'config.json'
        dump(self.config_path, self.config)

    def reject(self):
        dump(self.config_path, self.config)
        with self.assertRaises((AssertionError, KeyError, ValueError)):
            supervisor.validate_config(self.config_path)
        self.assertFalse((self.root / self.config['stem']).exists())

    def test_aliases_preserve_spelling_and_reject_conflicting_digest(self):
        alias = str(Path(SHARED[0]).absolute())
        self.checkpoint['source_pins'][alias] = supervisor.digest(alias)
        self.config['pins'].append(alias)
        dump(self.root / 'root-source-checkpoint.json', self.checkpoint)
        dump(self.config_path, self.config)
        actual = supervisor.validate_config(self.config_path)[3]
        self.assertEqual(actual[alias], actual[SHARED[0]])
        self.checkpoint['source_pins'][alias] = '0' * 64
        dump(self.root / 'root-source-checkpoint.json', self.checkpoint)
        self.reject()

    def test_required_source_and_checkpoint_pins(self):
        for path in (SHARED[1], str(self.root / 'root-source-checkpoint.json')):
            original = list(self.config['pins'])
            self.config['pins'].remove(path)
            self.reject()
            self.config['pins'] = original

    def test_policy_mode_environment_count_and_root_refuse_before_dispatch(self):
        original = copy.deepcopy(self.config)
        for changes in ({'mode': 'unknown'}, {'rss_bytes': 1 << 30},
                        {'preparation_seconds': 30}, {'expected_count': 0},
                        {'expected_count': True}, {'environment': {'RUST_BACKTRACE': '0',
                                                                   'SLUG_NATIVE_TEST': '1'}},
                        {'native_output_bytes': 64 << 20}):
            self.config = {**copy.deepcopy(original), **changes}
            self.reject()
        self.config = original
        self.roles['root'] = str(self.root / 'other')
        self.seal()
        self.reject()
        self.roles['root'] = str(self.root)
        self.config = copy.deepcopy(original)
        self.seal()
        self.assertEqual(supervisor.validate_config(self.config_path)[4], 10)
        helper_groups = {
            'helper-direct-basic-tests': 'direct-basic',
            'helper-direct-artifact-profile-tests': 'direct-artifact-profile',
            'helper-direct-artifact-history-tests': 'direct-artifact-history',
            'helper-direct-transition-literal-tests': 'direct-transition-literal',
            'helper-direct-transition-native-policy-tests': 'direct-transition-native-policy',
            'helper-supervisor-tests': 'supervisor',
        }
        for stem, group in helper_groups.items():
            valid = {**copy.deepcopy(original), 'mode': 'preflight', 'stem': stem,
                     'helper_seconds': 30,
                     'command': ['python3', 'scripts/v2_probe_evidence_tests.py',
                                 str(self.root), group]}
            self.config = copy.deepcopy(valid)
            dump(self.config_path, self.config)
            with self.subTest(stem=stem, kind='valid'):
                self.assertEqual(supervisor.validate_config(self.config_path)[4], 30)
                self.assertFalse((self.root / stem).exists())
            for cap in (None, True, 30.0, '30', 29, 31):
                self.config = {**copy.deepcopy(valid), 'helper_seconds': cap}
                with self.subTest(stem=stem, cap=cap):
                    self.reject()
            self.config = copy.deepcopy(valid)
            del self.config['helper_seconds']
            with self.subTest(stem=stem, kind='missing-cap'):
                self.reject()
            commands = [
                [self.executable, *valid['command'][1:]],
                ['python3', str(self.program), *valid['command'][2:]],
                [*valid['command'][:2], str(self.root / 'other'), group],
                [*valid['command'][:3], 'supervisor' if group != 'supervisor' else 'direct-basic'],
                [*valid['command'], 'extra'],
            ]
            for command in commands:
                self.config = {**copy.deepcopy(valid), 'command': command}
                with self.subTest(stem=stem, command=command):
                    self.reject()
            for mode in ('list', 'ordinary', 'native', 'preparation'):
                self.config = {**copy.deepcopy(valid), 'mode': mode}
                with self.subTest(stem=stem, kind='wrong-mode', mode=mode):
                    self.reject()
        for changes in ({}, {'mode': 'preflight', 'stem': 'helper-unregistered-tests'},
                        *({'mode': mode} for mode in ('ordinary', 'native', 'preparation', 'preflight'))):
            self.config = {**copy.deepcopy(original), **changes, 'helper_seconds': 30}
            self.reject()
        self.config = copy.deepcopy(original)
        dump(self.config_path, self.config)
        self.assertEqual(supervisor.validate_config(self.config_path)[4], 10)

    def test_real_join_and_current_before_after_pins(self):
        supervisor.main(self.config_path)
        operation = json.loads((self.root / 'child/operation.json').read_text())
        self.assertEqual(operation['exit_code'], 0)
        self.assertIsNone(operation['stop_reason'])
        self.assertTrue(operation['joined'] and operation['owned_group_empty'])
        self.assertEqual(operation['pins_before'], operation['pins_after'])
        self.assertEqual(operation['pass_count'], 0)  # This fixture grants no Rust credit.

    def held_source(self, mutate):
        source = self.root / 'source.txt'
        source.write_text('owned small source\n')
        self.roles['source_owner_pins'] = {path: supervisor.digest(path) for path in
                                          ('target/wp1117/fd_source_r7.py', 'target/wp933/read.py')}
        self.config['sources'] = [dict(path=str(source.absolute()), bytes=source.stat().st_size,
                                       sha256=supervisor.digest(source))]
        if mutate:
            self.program.write_text("from pathlib import Path\nPath(" + repr(str(source)) +
                                    ").write_text('owned changed data\\n')\n")
        self.seal()
        self.config['pins'] += list(self.roles['source_owner_pins'])
        dump(self.config_path, self.config)
        if mutate:
            with self.assertRaises(AssertionError):
                supervisor.main(self.config_path)
        else:
            supervisor.main(self.config_path)
        operation = json.loads((self.root / 'child/operation.json').read_text())
        self.assertTrue(operation['joined'] and operation['owned_group_empty'])
        self.assertEqual(operation['pass_count'], 0)
        self.assertFalse(operation['source_bindings'][0]['fd_inherited'])
        if mutate:
            self.assertIsNotNone(operation['stop_reason'])
            self.assertIsNone(operation['source_bindings'][0]['after'])
        else:
            self.assertIsNone(operation['stop_reason'])
            self.assertEqual(operation['source_bindings'][0]['before'],
                             operation['source_bindings'][0]['after'])

    def test_owned_held_fd_before_after(self):
        self.held_source(False)

    def test_owned_held_fd_change_refuses_after_join(self):
        self.held_source(True)


DIRECT_GROUPS = {
    'direct-basic': ['test_current_root_seam_and_escape_refusal',
                     'test_direct_pin_missing_and_wrong_alias_digest',
                     'test_fixed_role_schema_counts_and_introduction'],
    'direct-artifact-profile': ['test_fresh_compile_profile_features_and_old_artifact_refuse'],
    'direct-artifact-history': ['test_historical_complete_map_and_protected_artifact_stay_strict'],
    'direct-transition-literal': ['test_literal_transition_rejects_extra_missing_and_false_after'],
    'direct-transition-native-policy': ['test_native_policy_count_order_and_environment_are_exact'],
}


if __name__ == '__main__':
    args = sys.argv[1:]
    assert len(args) in (1, 2)
    group = args[1] if len(args) == 2 else None
    assert group is None or group in ('direct', 'supervisor', *DIRECT_GROUPS)
    ROOT = control_root(args[:1])
    started = time.monotonic()
    if group is None:
        suite = unittest.defaultTestLoader.loadTestsFromModule(sys.modules[__name__])
    else:
        cls = SupervisorControls if group == 'supervisor' else DirectEvidenceControls
        names = DIRECT_GROUPS[group] if group in DIRECT_GROUPS else unittest.defaultTestLoader.getTestCaseNames(cls)
        assert names == sorted(names) and all(name in unittest.defaultTestLoader.getTestCaseNames(cls) for name in names)
        suite = unittest.TestSuite(cls(name) for name in names)
        methods = [cls.__name__ + '.' + name for name in names]
    result = unittest.TextTestRunner(verbosity=2).run(suite)
    record = dict(selected=result.testsRun, passed=result.testsRun - len(result.errors) - len(result.failures),
                  errors=len(result.errors), failures=len(result.failures), elapsed_seconds=time.monotonic() - started,
                  scope='owned local fixtures and metadata; no native/protected Rust credit')
    if group is not None:
        record.update(group=group, methods=methods)
    name = 'helper-controls.json' if group is None else 'helper-controls-' + group + '.json'
    with (ROOT / name).open('x') as stream:
        stream.write(json.dumps(record, indent=2) + '\n')
    raise SystemExit(0 if result.wasSuccessful() else 1)
