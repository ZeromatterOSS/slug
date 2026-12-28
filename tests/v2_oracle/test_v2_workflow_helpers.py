from __future__ import annotations

import hashlib
import importlib.util
import json
import os
import stat
from contextlib import contextmanager, nullcontext, redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest import mock

from tools.v2_oracle.scoped_run import scratch_directory


ROOT = Path(__file__).resolve().parents[2]


def load_script(name: str):
    spec = importlib.util.spec_from_file_location(name, ROOT / "scripts" / f"{name}.py")
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


plan_status = load_script("v2_plan_status")
preflight = load_script("v2_test_preflight")


class PublicBootstrapTest(unittest.TestCase):
    def test_graph_omission_samples_stay_outside_qualification(self) -> None:
        from tools.v2_oracle import typed_graph_capture as typed

        def envelope(verb, samples, **extra):
            body = {"version": 1, "verb": verb, "samples": samples, **extra}
            return json.dumps({"slug_graph_omissions": body}, separators=(",", ":")).encode() + b"\n"

        refusal = {"prerequisite_capture_refusal": "visit_limit"}
        phased = envelope("aquery", [], **refusal, prerequisite_capture_phase="settlement")
        self.assertEqual(typed.decode_omission_samples(phased, "aquery")["prerequisite_capture_phase"],
                         "settlement")
        for reason in ("visit_limit", "unsupported_field"):
            family = envelope("aquery", [], prerequisite_capture_refusal=reason,
                              prerequisite_capture_phase="family")
            diagnostic = typed.decode_omission_samples(family, "aquery")
            self.assertEqual(diagnostic["prerequisite_capture_phase"], "family")
            self.assertEqual(diagnostic["prerequisite_capture_refusal"], reason)
            self.assertEqual(typed.decode_sections(family, "aquery"), ({}, {}))
        with self.assertRaises(ValueError):
            typed.decode_omission_samples(
                envelope("aquery", [], prerequisite_capture_refusal="residual_unavailable",
                         prerequisite_capture_phase="family"), "aquery",
            )
        legacy = envelope("aquery", [], **refusal)
        self.assertEqual(typed.decode_omission_samples(legacy, "aquery")["prerequisite_capture_refusal"],
                         "visit_limit")
        for phase in ("residual", "unknown", True):
            with self.assertRaises(ValueError):
                typed.decode_omission_samples(
                    envelope("aquery", [], **refusal, prerequisite_capture_phase=phase), "aquery",
                )

        for budget in ([42, 5_000, 43, 4_000], [2_000_000, 64 << 20, 2_000_128, (56 << 20) + 1024]):
            settled = envelope("aquery", [], **refusal, prerequisite_capture_phase="settlement",
                               prerequisite_capture_settlement=budget)
            self.assertEqual(typed.decode_omission_samples(settled, "aquery")[
                "prerequisite_capture_settlement"], budget)
            self.assertEqual(typed.decode_sections(settled, "aquery"), ({}, {}))
        for budget in ([True, 5_000, 43, 4_000], [42, 5_000, 42, 4_000], [42, 5_000, 43],
                       [2_000_000, 64 << 20, 2_000_128, (56 << 20) + 1025]):
            with self.assertRaises(ValueError):
                typed.decode_omission_samples(
                    envelope("aquery", [], **refusal, prerequisite_capture_phase="settlement",
                             prerequisite_capture_settlement=budget), "aquery",
                )

        settlement = [193_257, 20_903_422, 104_040, 200_854]
        walk = [89_217, 20_702_568]
        balances = [walk, None, None, [0, 20_600_000]]
        for value in (
            balances, [walk, None, [0, 1], [0, 0]], [walk, None, None, [89_218, 1]],
            [[89_216, walk[1]], None, None, [0, 1]], [walk, None, None, [True, 1]],
        ):
            observed = envelope(
                "aquery", [], **refusal, prerequisite_capture_phase="walk",
                prerequisite_capture_settlement=settlement, prerequisite_capture_balances=value,
            )
            if value == balances:
                self.assertEqual(
                    typed.decode_omission_samples(observed, "aquery")["prerequisite_capture_balances"], balances,
                )
                self.assertEqual(typed.decode_sections(observed, "aquery"), ({}, {}))
            else:
                with self.assertRaises(ValueError):
                    typed.decode_omission_samples(observed, "aquery")
        completed = [walk, [30_000, 20_000_000], [1_000, 5_000_000], [1, 2_000_000]]
        observed = envelope("aquery", [], prerequisite_capture_balances=completed)
        self.assertEqual(
            typed.decode_omission_samples(observed, "aquery")["prerequisite_capture_balances"], completed,
        )

        provider = {"node": 2, "slot": 40_000, "kind": "user", "name": "DepInfo",
                    "source": "@@//foo\u200b:bar.bzl", "reason": "unadmitted"}
        cquery = envelope("cquery", [provider], oversize_identity_skipped=False)
        self.assertEqual(typed.decode_omission_samples(cquery, "cquery")["samples"], [provider])
        identity = {key: provider[key] for key in ("kind", "name", "source")}
        counts = {"rows": [dict(identity, count=23)], "outside_slots": 0, "oversize": 1}
        counted = envelope("cquery", [provider], oversize_identity_skipped=True, counts=counts)
        self.assertEqual(typed.decode_omission_samples(counted, "cquery")["counts"], counts)
        self.assertEqual(typed.decode_sections(counted, "cquery"), ({}, {}))
        dep_info_counts = dict(counts, rows=[
            dict(identity, source="@@rules_rust+//rust/private:providers.bzl", count=23),
        ])
        refusals = {
            "dep_info_configured_target_payload": 6, "dep_info_unadmitted_schema": 4,
            "dep_info_unadmitted_child_role": 3, "cc_info_definition_limit": 2,
            "cc_info_occurrence_ordinal_limit": 1, "cc_info_traversal_work_limit": 2,
            "other": 5,
        }
        for value in (refusals, dict(refusals, other=True), dict(refusals, other=6), {}):
            wire = envelope("cquery", [provider], oversize_identity_skipped=True,
                            counts=dep_info_counts, dep_info_refusals=value)
            if value == refusals:
                self.assertEqual(typed.decode_omission_samples(wire, "cquery")["dep_info_refusals"],
                                 refusals)
                self.assertEqual(typed.decode_sections(wire, "cquery"), ({}, {}))
            else:
                with self.assertRaises(ValueError):
                    typed.decode_omission_samples(wire, "cquery")
        dep_turn = dict(opened=True, candidates=8, attempted=8, written=3,
                        work=[9, 9], definitions=[3, 6, 8])
        detail = {"cc_info_occurrence_work_limit": 2, "dep_info_build_info_shape_or_proof_limit": 1}
        for value in (detail, {}, {"cc_info_definition_limit": 1}, {"other": True}, {"other": 6}):
            wire = envelope("cquery", [provider], oversize_identity_skipped=True,
                            counts=dep_info_counts, dep_info_refusals=refusals,
                            terminal_shapes={"dep_info": dict(dep_turn, other_refusals=value)})
            if value == detail:
                decoded = typed.decode_omission_samples(wire, "cquery")
                self.assertEqual(decoded["terminal_shapes"]["dep_info"]["other_refusals"], detail)
            else:
                with self.assertRaises(ValueError):
                    typed.decode_omission_samples(wire, "cquery")
        depset_detail = {"cc_info_depset_occurrence_limit": 3}
        causes = {"legacy_full": 2, "prefix_append_work": 1, "prefix_append_index": 0}
        for table, split, good in (
            (depset_detail, causes, True),
            (depset_detail, dict(causes, legacy_full=True), False),
            (depset_detail, dict(causes, legacy_full=3), False),
            (depset_detail, dict(causes, foreign=0), False),
            (depset_detail, dict(causes, legacy_full=0, prefix_append_work=0), False),
            (detail, causes, False),
        ):
            wire = envelope("cquery", [provider], oversize_identity_skipped=True,
                            counts=dep_info_counts, dep_info_refusals=refusals,
                            terminal_shapes={"dep_info": dict(
                                dep_turn, other_refusals=table, depset_ordinal_causes=split,
                            )})
            if good:
                decoded = typed.decode_omission_samples(wire, "cquery")
                self.assertEqual(decoded["terminal_shapes"]["dep_info"]["depset_ordinal_causes"], causes)
                self.assertEqual(typed.decode_sections(wire, "cquery"), ({}, {}))
            else:
                with self.assertRaises(ValueError):
                    typed.decode_omission_samples(wire, "cquery")
        cc_info = dict(identity, source="@@rules_cc+//cc/private:cc_info.bzl",
                       name="CcInfo", count=3)
        cc_counts = dict(dep_info_counts, rows=[
            *dep_info_counts["rows"], cc_info, dict(cc_info, source="@@//:cc_info.bzl", count=7),
        ])
        cc_refusals = {"cc_info_definition_limit": 1, "cc_info_occurrence_work_limit": 2}
        wire = envelope("cquery", [provider], oversize_identity_skipped=True,
                        counts=cc_counts, cc_info_refusals=cc_refusals)
        self.assertEqual(typed.decode_omission_samples(wire, "cquery")["cc_info_refusals"],
                         cc_refusals)
        self.assertEqual(typed.decode_sections(wire, "cquery"), ({}, {}))
        for bad in ({"cc_info_occurrence_work_limit": 2}, {"foreign": 3},
                    dict(cc_refusals, other=True), dict(cc_refusals, other=0)):
            wire = envelope("cquery", [provider], oversize_identity_skipped=True,
                            counts=cc_counts, cc_info_refusals=bad)
            with self.assertRaises(ValueError):
                typed.decode_omission_samples(wire, "cquery")
        allocator = dict(dep_info_counts["rows"][0], name="AllocatorLibrariesImplInfo", count=3)
        allocator_counts = dict(dep_info_counts, rows=[*dep_info_counts["rows"], allocator])
        archive = dict.fromkeys((
            "allocator_archive_schema", "allocator_archive_missing_original",
            "allocator_archive_native_file", "allocator_archive_ordinal_budget",
            "allocator_archive_ordinal_unavailable",
        ), 0)
        archive["allocator_archive_missing_original"] = 1
        archive["allocator_archive_ordinal_budget"] = 2
        for value in (archive, dict(archive, allocator_archive_ordinal_budget=True),
                      dict(archive, allocator_archive_ordinal_budget=3), {}):
            wire = envelope("cquery", [provider], oversize_identity_skipped=True,
                            counts=allocator_counts, dep_info_refusals=refusals,
                            allocator_archive_refusals=value)
            if value == archive:
                self.assertEqual(typed.decode_omission_samples(wire, "cquery")["allocator_archive_refusals"],
                                 archive)
                self.assertEqual(typed.decode_sections(wire, "cquery"), ({}, {}))
            else:
                with self.assertRaises(ValueError):
                    typed.decode_omission_samples(wire, "cquery")
        late_archive = dict(archive, allocator_archive_ordinal_budget=0,
                            allocator_archive_ordinal_entries=1, allocator_archive_late_configuration=0,
                            allocator_archive_late_receipt_limit=1)
        wire = envelope("cquery", [provider], oversize_identity_skipped=True,
                        counts=allocator_counts, allocator_archive_refusals=late_archive)
        self.assertEqual(typed.decode_omission_samples(wire, "cquery")["allocator_archive_refusals"],
                         late_archive)
        build_info = dict(dep_info_counts["rows"][0], name="BuildInfo", count=3)
        build_counts = dict(dep_info_counts, rows=[build_info])
        build_refusals = {"build_info_compile_data_dag": 1, "build_info_compile_data_work": 2}
        wire = envelope("cquery", [provider], oversize_identity_skipped=True,
                        counts=build_counts, build_info_refusals=build_refusals)
        self.assertEqual(typed.decode_omission_samples(wire, "cquery")["build_info_refusals"],
                         build_refusals)
        for bad in ({"build_info_compile_data_work": 2}, {"foreign": 3},
                    dict(build_refusals, other=0), dict(build_refusals, other=True)):
            wire = envelope("cquery", [provider], oversize_identity_skipped=True,
                            counts=build_counts, build_info_refusals=bad)
            with self.assertRaises(ValueError):
                typed.decode_omission_samples(wire, "cquery")
        budget_refusals = {"build_info_original_budget": 3}
        budget_causes = [1, 1, 0, 0, 1, 1]
        for causes in (budget_causes, [True, 1, 0, 0, 1, 1], [2, 2, 0, 0, 1, 1], [1, 1, 0, 0, 2, 2]):
            wire = envelope("cquery", [provider], oversize_identity_skipped=True,
                            counts=build_counts, build_info_refusals=budget_refusals,
                            build_info_original_budget_causes=causes)
            if causes is budget_causes:
                self.assertEqual(
                    typed.decode_omission_samples(wire, "cquery")["build_info_original_budget_causes"], causes,
                )
            else:
                with self.assertRaises(ValueError):
                    typed.decode_omission_samples(wire, "cquery")
        filler = [dict(identity, source="@@//:a.bzl", name=f"Filler{i}", count=1) for i in range(32)]
        for outside_slots in (25, 26):
            wire = envelope("cquery", [provider], oversize_identity_skipped=False,
                            counts=dict(rows=filler, outside_slots=outside_slots, oversize=0),
                            dep_info_refusals=refusals, allocator_archive_refusals=archive)
            if outside_slots == 26:
                self.assertEqual(typed.decode_omission_samples(wire, "cquery")["allocator_archive_refusals"],
                                 archive)
            else:
                with self.assertRaises(ValueError):
                    typed.decode_omission_samples(wire, "cquery")
        proof = {"before_cc": [1, 0, 0], "before_dep_info": [2, 3, 4],
                 "after_source_targets": [262_144, 65_536, 4_096]}
        wire = envelope("cquery", [provider], oversize_identity_skipped=False, proof_work=proof)
        self.assertEqual(typed.decode_omission_samples(wire, "cquery")["proof_work"], proof)
        self.assertEqual(typed.decode_sections(wire, "cquery"), ({}, {}))
        for invalid in (dict(proof, before_cc=[True, 0, 0]),
                        dict(proof, before_cc=[3, 0, 0]),
                        dict(proof, after_source_targets=[262_145, 65_536, 4_096]),
                        dict(proof, after_source_targets=[262_144, 65_536, 4_097]),
                        dict(proof, before_dep_info=[2, 3]), {}):
            wire = envelope("cquery", [provider], oversize_identity_skipped=False, proof_work=invalid)
            with self.assertRaises(ValueError):
                typed.decode_omission_samples(wire, "cquery")
        late_start = dict(proof, after_source_targets=[134_676, 34_694, 4_096])
        late = dict(work=55_000, definitions=4_097, rebuilt=1, rebuild_work=19_000,
                    rebuild_refusals=800, first_refusal=[19_000, 11_000])
        wire = envelope("cquery", [provider], oversize_identity_skipped=False,
                        proof_work=late_start, late_rust_shape=late)
        self.assertEqual(typed.decode_omission_samples(wire, "cquery")["late_rust_shape"], late)
        self.assertEqual(typed.decode_sections(wire, "cquery"), ({}, {}))
        maximum = dict(late, definitions=7_168, rebuilt=0, rebuild_work=0,
                       rebuild_refusals=0, first_refusal=None)
        wire = envelope("cquery", [provider], oversize_identity_skipped=False,
                        proof_work=late_start, late_rust_shape=maximum)
        self.assertEqual(typed.decode_omission_samples(wire, "cquery")["late_rust_shape"], maximum)
        quoted = dict(maximum, definition_capacity=12_000, definitions=12_000)
        wire = envelope("cquery", [provider], oversize_identity_skipped=False,
                        proof_work=late_start, late_rust_shape=quoted)
        self.assertEqual(typed.decode_omission_samples(wire, "cquery")["late_rust_shape"], quoted)
        probes = dict(late, probe_work=1_306)
        wire = envelope("cquery", [provider], oversize_identity_skipped=False,
                        proof_work=late_start, late_rust_shape=probes)
        self.assertEqual(typed.decode_omission_samples(wire, "cquery")["late_rust_shape"], probes)
        frames = dict(probes, frame_work=[50_000, 5_000])
        wire = envelope("cquery", [provider], oversize_identity_skipped=False,
                        proof_work=late_start, late_rust_shape=frames)
        self.assertEqual(typed.decode_omission_samples(wire, "cquery")["late_rust_shape"], frames)
        failed = dict(frames, failed_frames={
            "dep_info": {"definition_limit": [1, 1, 1],
                         "traversal_limit": [2, 4_995, 4_994],
                         "occurrence_limit": [2, 3, 2]},
            "crate_group": {"writer_refusal": [1, 1, 1]},
        })
        wire = envelope("cquery", [provider], oversize_identity_skipped=False,
                        proof_work=late_start, late_rust_shape=failed)
        self.assertEqual(typed.decode_omission_samples(wire, "cquery")["late_rust_shape"], failed)
        hit = dict(failed, definition_fit_hits=[0, 1])
        wire = envelope("cquery", [provider], oversize_identity_skipped=False,
                        proof_work=late_start, late_rust_shape=hit)
        self.assertEqual(typed.decode_omission_samples(wire, "cquery")["late_rust_shape"], hit)
        reused = dict(hit, prefix_link_reuse=[2, 17])
        wire = envelope("cquery", [provider], oversize_identity_skipped=False,
                        proof_work=late_start, late_rust_shape=reused)
        self.assertEqual(typed.decode_omission_samples(wire, "cquery")["late_rust_shape"], reused)
        for invalid in (
            dict(reused, prefix_link_reuse=[True, 1]), dict(reused, prefix_link_reuse=[0, 0]),
            dict(reused, prefix_link_reuse=[2, 1]), dict(reused, prefix_link_reuse=[2, 31]),
            dict(hit, definition_fit_hits=[1, 1]), dict(hit, definition_fit_hits=[True, 0]),
            dict(frames, definition_fit_hits=[1, 0]),
            dict(frames, failed_frames={}), dict(probes, failed_frames=failed["failed_frames"]),
            dict(frames, failed_frames={"unknown": {"other": [1, 5_000, 5_000]}}),
            dict(frames, failed_frames={"dep_info": {"unbounded": [1, 5_000, 5_000]}}),
            dict(frames, failed_frames={"dep_info": {"other": [2, 5_000, 5_000]}}),
            dict(frames, failed_frames={"dep_info": {"other": [1, 4_999, 4_999]}}),
            dict(late, rebuilt=True), dict(maximum, definitions=7_169),
            dict(quoted, definitions=12_001), dict(quoted, definition_capacity=16_385),
            dict(quoted, definition_capacity=True),
            dict(frames, frame_work=[True, 0]), dict(frames, frame_work=[1, -1]),
            dict(frames, frame_work=[1]), dict(frames, frame_work=None),
            dict(frames, frame_work=[54_000, 1_001]),
            dict(frames, frame_work=[65_536, 1]),
            dict(probes, probe_work=1_307), dict(probes, probe_work=True),
            dict(late, rebuild_work=25_000), dict(late, first_refusal=[9_000, 11_000]),
            dict(late, first_refusal=[19_000, 10_000]), dict(late, rebuild_refusals=0),
        ):
            wire = envelope("cquery", [provider], oversize_identity_skipped=False,
                            proof_work=late_start, late_rust_shape=invalid)
            with self.assertRaises(ValueError):
                typed.decode_omission_samples(wire, "cquery")
        for invalid in (
            dict(counts, rows=[*counts["rows"], *counts["rows"]]),
            dict(counts, rows=[dict(identity, count=True)]),
            dict(counts, outside_slots=1),
        ):
            wire = envelope("cquery", [provider], oversize_identity_skipped=True, counts=invalid)
            with self.assertRaises(ValueError):
                typed.decode_omission_samples(wire, "cquery")
        self.assertEqual(typed.decode_sections(cquery, "cquery"), ({}, {}))
        self.assertFalse(typed.compare_graph_evidence("cquery", ({}, {}), ({}, {}))["matches"])
        action = {"ordinal": 17, "family": "Rustc", "reason": "parameter_materialization",
                  "category": "spawn_recipe_details_unprojected"}
        aquery = envelope("aquery", [action])
        self.assertEqual(typed.decode_omission_samples(aquery, "aquery")["samples"], [action])
        self.assertIsNone(typed.decode_omission_samples(b"ordinary stderr", "aquery"))
        authored = dict(action, reason="retained_args_depset")
        counts = {
            "file_depset_origin_unknown": 17, "empty_depset_origin_unknown": 0,
            "string_depset": 0, "integer_depset": 0, "other_depset": 0,
            "map_each_sequence": 0, "map_each_depset": 3, "workspace_status_argument": 0,
        }
        counted = envelope("aquery", [authored], counts=counts)
        self.assertEqual(typed.decode_omission_samples(counted, "aquery")["counts"], counts)
        self.assertEqual(typed.decode_sections(counted, "aquery"), ({}, {}))
        groups = {"single": [5, 0, 0, 0, 0, 0, 2, 0], "mixed": 13}
        grouped = envelope("aquery", [authored], counts=counts, authored_blocker_groups=groups)
        self.assertEqual(typed.decode_omission_samples(grouped, "aquery")["authored_blocker_groups"], groups)
        self.assertEqual(typed.decode_sections(grouped, "aquery"), ({}, {}))
        for invalid in (dict(groups, mixed=12), dict(groups, mixed=True),
                        dict(groups, single=[0, 5, 0, 0, 0, 0, 2, 0]),
                        dict(groups, single=[5, 0, 0, 0, 0, 0, 2]), {}):
            wire = envelope("aquery", [authored], counts=counts, authored_blocker_groups=invalid)
            with self.assertRaises(ValueError):
                typed.decode_omission_samples(wire, "aquery")
        for shapes, valid in (([1, 6, 1, 2, 4], True),
                              ([0, 2, 0, 0, 3], False),
                              ([0, 6, 4, 4, 3], False),
                              ([0, 0, 0, 0, 0], False),
                              ([0, 5, 0, 0, True], False)):
            wire = envelope("aquery", [authored], counts=counts,
                            authored_blocker_groups=groups, rustc_mixed_file_shapes=shapes)
            if valid:
                self.assertEqual(typed.decode_omission_samples(wire, "aquery")["rustc_mixed_file_shapes"],
                                 shapes)
                self.assertEqual(typed.decode_sections(wire, "aquery"), ({}, {}))
            else:
                with self.assertRaises(ValueError):
                    typed.decode_omission_samples(wire, "aquery")
        census = {"by_family": {"CargoBuildScriptRun": 1}, "other": 1}
        for report, good in ((census, True),
                             (dict(census, other=True), False),
                             (dict(census, other=0), False),
                             (dict(census, by_family={"bad-name": 1}), False)):
            wire = envelope("aquery", [authored], counts=counts,
                            authored_blocker_groups=groups, map_each_depset_only=report)
            if good:
                self.assertEqual(typed.decode_omission_samples(wire, "aquery")["map_each_depset_only"], report)
            else:
                with self.assertRaises(ValueError):
                    typed.decode_omission_samples(wire, "aquery")
        cargo = {"dispositions": [0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0], "native_only": 1}
        for report, good in (
            (dict(census, cargo=cargo), True),
            (dict(census, cargo=dict(cargo, native_only=0, operand_proofs=[1, 1])), True),
            (dict(census, cargo=dict(cargo, operand_proofs=[1, 1])), False),
            (dict(census, cargo=dict(cargo, operand_proofs=[1, 0])), True),
            (dict(census, cargo=dict(cargo, operand_proofs=[1, 2])), False),
            (dict(census, cargo=dict(cargo, operand_proofs=[2, 1])), False),
            (dict(census, cargo=dict(cargo, operand_proofs=[True, 1])), False),
            (dict(census, cargo=dict(cargo, native_only=0, operand_proofs=[1, 0],
                                     normalized_operand_proofs=[1, 1, 1])), True),
            (dict(census, cargo=dict(cargo, operand_proofs=[1, 0],
                                     normalized_operand_proofs=[1, 0, 0])), True),
            (dict(census, cargo=dict(cargo, normalized_operand_proofs=[1, 0, 0])), False),
            (dict(census, cargo=dict(cargo, native_only=0, operand_proofs=[1, 1],
                                     normalized_operand_proofs=[1, 0, 0])), False),
            (dict(census, cargo=dict(cargo, native_only=0, operand_proofs=[1, 0],
                                     normalized_operand_proofs=[1, 0, 1])), False),
            (dict(census, cargo=dict(cargo, native_only=0, operand_proofs=[1, 0],
                                     normalized_operand_proofs=[True, 0, 0])), False),
            (dict(census, cargo=dict(cargo, operand_proofs=[1, 0],
                                     normalized_operand_proofs=[1, 1, 0])), False),
            (dict(census, cargo=dict(cargo, native_only=2)), False),
            (dict(census, cargo=dict(cargo, dispositions=[1] * 11)), False),
            (dict(census, cargo=dict(cargo, dispositions=[False] + cargo["dispositions"][1:])), False),
            (dict(census, by_family={"Rustc": 1}, cargo=cargo), False),
        ):
            wire = envelope("aquery", [authored], counts=counts,
                            authored_blocker_groups=groups, map_each_depset_only=report)
            if good:
                self.assertEqual(typed.decode_omission_samples(wire, "aquery")["map_each_depset_only"], report)
                self.assertEqual(typed.decode_sections(wire, "aquery"), ({}, {}))
            else:
                with self.assertRaises(ValueError):
                    typed.decode_omission_samples(wire, "aquery")
        without_counts = envelope("aquery", [authored], authored_blocker_groups=groups)
        with self.assertRaises(ValueError):
            typed.decode_omission_samples(without_counts, "aquery")
        refused = dict(authored, category="authored_args_refusal", reason="visit_limit")

        for wire, verb in (
            (cquery * 2, "cquery"),
            (envelope("cquery", [dict(provider, name="x" * 161)], oversize_identity_skipped=False), "cquery"),
            (envelope("aquery", [dict(action, ordinal=False)]), "aquery"),
            (envelope("aquery", [action] * 11), "aquery"),
            (envelope("aquery", [authored], counts=dict(counts, raw_file_depset=1)), "aquery"),
            (envelope("aquery", [authored], counts=dict(counts, map_each_depset=True)), "aquery"),
            (envelope("aquery", [authored], counts=dict(counts, map_each_depset=8192)), "aquery"),
            (envelope("aquery", [authored, refused], counts=counts), "aquery"),
            (aquery, "cquery"),
        ):
            with self.subTest(verb=verb, wire=wire[:80]), self.assertRaises(ValueError):
                typed.decode_omission_samples(wire, verb)

    def test_cpp_owner_progress_distinguishes_committed_partial_and_unvisited_rows(self) -> None:
        from tools.v2_oracle import typed_graph_capture as typed

        def envelope(progress, *, verb="aquery", samples=()):
            row = {"version": 1, "verb": verb, "samples": samples, "cpp_owner": progress}
            if verb == "cquery":
                row["oversize_identity_skipped"] = False
            return json.dumps({"slug_graph_omissions": row}, separators=(",", ":")).encode() + b"\n"

        refusal = {"ordinal": 524, "phase": "definitions", "reason": "depth_limit"}
        partial = dict(primary=1, queued=7, attempted=3, closed=1, open=1, first_refusal=refusal)
        unavailable = dict(partial, attempted=0, closed=0, open=0, first_refusal=dict(
            refusal, phase="authored_receipt", reason="unavailable",
        ))
        complete = dict(partial, queued=2, attempted=2, first_refusal=None)
        for progress in (partial, unavailable, complete):
            wire = envelope(progress)
            self.assertEqual(typed.decode_omission_samples(wire, "aquery")["cpp_owner"], progress)
            self.assertEqual(typed.decode_sections(wire, "aquery"), ({}, {}))

        function = [12, 46, "owner_domain", "configured_rule", True, 855, 905, 1, 1, 0, 4, "ab" * 32]
        with_function = dict(partial, first_function=function)
        self.assertEqual(
            typed.decode_omission_samples(envelope(with_function), "aquery")["cpp_owner"], with_function,
        )

        for wrong in (
            None, dict(partial, attempted=True), dict(partial, queued=8192),
            dict(with_function, open=0),
            dict(with_function, first_function=[524, *function[1:]]),
            dict(with_function, first_function=[*function[:3], "bzl_load", *function[4:]]),
            dict(with_function, first_function=[*function[:-1], "not-a-digest"]),
            dict(with_function, first_function=function[:-1]),
            dict(partial, closed=2), dict(partial, attempted=8), dict(partial, first_refusal=None),
            dict(partial, first_refusal=dict(refusal, ordinal=1)),
            dict(partial, first_refusal=dict(refusal, ordinal=8192)),
            dict(partial, first_refusal=dict(refusal, phase="unknown")),
            dict(partial, first_refusal=dict(refusal, reason=[])),
            dict(partial, first_refusal=dict(refusal, phase="producer_binding")),
            dict(unavailable, first_refusal=refusal),
            dict(unavailable, attempted=1),
        ):
            with self.assertRaises(ValueError):
                typed.decode_omission_samples(envelope(wrong), "aquery")
        with self.assertRaises(ValueError):
            typed.decode_omission_samples(envelope(partial, verb="cquery"), "cquery")
        whole = {"category": "field_receipt_refusal", "ordinal": None,
                 "family": None, "reason": "byte_limit"}
        with self.assertRaises(ValueError):
            typed.decode_omission_samples(envelope(partial, samples=[whole]), "aquery")
        local = dict(whole, ordinal=32, family="RunfilesTree")
        self.assertEqual(typed.decode_omission_samples(
            envelope(partial, samples=[local]), "aquery",
        )["cpp_owner"], partial)

    def test_terminal_provider_shapes_distinguish_attempts_from_carried_refusals(self) -> None:
        from tools.v2_oracle import typed_graph_capture as typed

        def envelope(verb, shapes):
            row = {"version": 1, "verb": verb, "samples": [], "terminal_shapes": shapes}
            if verb == "cquery":
                row["oversize_identity_skipped"] = False
            return json.dumps({"slug_graph_omissions": row}, separators=(",", ":")).encode() + b"\n"

        dep = dict(opened=True, candidates=32768, attempted=32768, written=7,
                   work=[2_000_000, 1_999_999], definitions=[6435, 16384, 16384])
        # A writer refusal can block an otherwise positive offered work quote.
        cc = dict(opened=False, candidates=815, attempted=0, written=0,
                  work=[1, 0], definitions=[16384, 16384, 16384])
        shapes = dict(dep_info=dep, cc_info=cc)
        wire = envelope("cquery", shapes)
        self.assertEqual(typed.decode_omission_samples(wire, "cquery")["terminal_shapes"], shapes)
        self.assertEqual(typed.decode_sections(wire, "cquery"), ({}, {}))
        opened_cc = dict(cc, opened=True, attempted=815, written=1, work=[1, 1])
        self.assertEqual(typed.decode_omission_samples(
            envelope("cquery", {"cc_info": opened_cc}), "cquery",
        )["terminal_shapes"], {"cc_info": opened_cc})

        for invalid in (
            {}, {"unknown": cc}, dict(shapes, cc_info=dict(cc, opened=0)),
            dict(shapes, dep_info=dict(dep, candidates=True)),
            dict(shapes, dep_info=dict(dep, candidates=32769, attempted=32769)),
            dict(shapes, dep_info=dict(dep, attempted=32767)),
            dict(shapes, cc_info=dict(cc, attempted=1)),
            dict(shapes, cc_info=dict(cc, written=1)),
            dict(shapes, cc_info=dict(cc, work=[1, 1])),
            {"cc_info": dict(opened_cc, other_refusals={"other": 1})},
            {"dep_info": dict(dep, other_refusals={"other": 1})},
            {"cc_info": dict(opened_cc, written=0, work=[0, 0])},
            dict(shapes, cc_info=dict(opened_cc, written=2)),
            dict(shapes, cc_info=dict(opened_cc, work=[2, 2])),
            dict(shapes, dep_info=dict(dep, work=[2_000_001, 1_999_999])),
            dict(shapes, dep_info=dict(dep, definitions=[6435, 6434, 16384])),
            dict(shapes, cc_info=dict(cc, definitions=[16383, 16383, 16384])),
            dict(shapes, dep_info=dict(dep, definitions=[6435, 16384, 16385])),
            {"cc_info": dict(cc, definitions=[6435, 6436, 16384])},
        ):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                typed.decode_omission_samples(envelope("cquery", invalid), "cquery")
        with self.assertRaises(ValueError):
            typed.decode_omission_samples(envelope("aquery", shapes), "aquery")

    def test_native_default_auxiliary_census_requires_exact_reason_and_total(self) -> None:
        from tools.v2_oracle import typed_graph_capture as typed

        reason = "runfiles_auxiliary_node_limit"
        sample = {"count": 486, "node": 12, "slot": 2, "view": "support",
                  "field": "empty_filenames", "usage": [2000, 2096, 20, 100]}

        def census(selected, entry):
            body = {"version": 1, "verb": "cquery", "reasons": {selected: entry}}
            return json.dumps({"slug_graph_native_default_auxiliary": body},
                              separators=(",", ":")).encode() + b"\n"

        line = census(reason, sample)
        self.assertEqual(typed.decode_native_default_auxiliary(line, 486), {reason: sample})
        self.assertEqual(typed.decode_sections(line, "cquery"), ({}, {}))
        self.assertIsNone(typed.decode_native_default_auxiliary(b"ordinary stderr", 486))
        for invalid, expected in (
            (line, 485),
            (line * 2, 486),
            (census("unknown", sample), 486),
            (census(reason, dict(sample, usage=[2000, 2095, 20, 100])), 486),
            (census("runfiles_auxiliary_occurrence_limit",
                    dict(sample, usage=[2000, 2096, 8192, 100])), 486),
        ):
            with self.assertRaises(ValueError):
                typed.decode_native_default_auxiliary(invalid, expected)

    def test_crate_info_shape_census_is_bounded_and_separate_from_typed_receipts(self) -> None:
        from tools.v2_oracle import public_bootstrap, typed_graph_capture as typed

        def json_line(row):
            return json.dumps(row, separators=(",", ":")).encode() + b"\n"

        def census(row):
            return json_line({"slug_graph_crate_info_shapes": row})

        fields = {name: dict.fromkeys((*typed._CRATE_SHAPE_KINDS, "original_roots"), 0)
                  for name in typed._CRATE_SHAPE_FIELDS}
        for counts in fields.values():
            counts["absent"] = 2
        fields["aliases"].update(absent=0, native_empty_dict=1, original_empty_dict=1, original_roots=1)
        fields["deps"].update(absent=1, struct_projection_depset=1, original_roots=1)
        frontier = dict(singleton_roots=1, sampled_roots=1, build_info_only=1, compile_data_roots=1,
                        max_immediate_slots=780, inspected_immediate_slots=780, truncated_roots=0,
                        sealed_children=500, native_children=250, unknown_children=0)
        shape = dict(version=1, verb="cquery", original_carriers=1, native_carriers=1,
                     fields=fields, build_info_frontier=frontier)
        evidence = json_line({"slug_graph_receipt": {
            "version": 1, "verb": "cquery", "section": "selected_rules_rust_crate_fields",
            "rows": 2, "visits": 2, "encoded_bytes": 32, "sha256": "0" * 64,
        }})
        valid = census(shape)
        self.assertEqual(typed.decode_crate_info_shapes(b"noise\n" + evidence + valid, 2), shape)
        self.assertIsNone(typed.decode_crate_info_shapes(evidence, 2))
        self.assertEqual(typed.decode_sections(evidence + valid, "cquery"),
                         typed.decode_sections(evidence, "cquery"))

        source_targets = dict(version=1, verb="cquery", proved=1, unprojected=1)

        def source_census(row):
            return json_line({"slug_graph_crate_source_targets": row})

        source_line = source_census(source_targets)
        self.assertEqual(typed.decode_crate_source_targets(b"noise\n" + source_line, 2),
                         source_targets)
        self.assertIsNone(typed.decode_crate_source_targets(evidence, 2))
        self.assertEqual(typed.decode_sections(evidence + source_line, "cquery"),
                         typed.decode_sections(evidence, "cquery"))
        gates = dict(not_attempted=0, writer_limit=0, original=0, shape=0, selected_file=1)
        classified = dict(source_targets, first_gates=gates)
        classified_line = source_census(classified)
        self.assertEqual(typed.decode_crate_source_targets(classified_line, 2), classified)
        self.assertEqual(typed.decode_sections(evidence + classified_line, "cquery"),
                         typed.decode_sections(evidence, "cquery"))
        original = dict(source_targets, first_gates=dict(gates, original=1, selected_file=0),
                        origins=[0, 0, 0, 1, 0, 0, 0])
        self.assertEqual(typed.decode_crate_source_targets(source_census(original), 2), original)
        wide = dict(version=1, verb="cquery", proved=0, unprojected=32_768,
                    first_gates=dict(not_attempted=1_999, writer_limit=1, original=21_000,
                                     shape=3_768, selected_file=6_000),
                    origins=[10_000, 10_000, 996, 1, 1, 1, 1])
        self.assertEqual(typed.decode_crate_source_targets(source_census(wide), 32_768), wide)
        terminal = dict(wide, terminal_frontier=[15_872, 16_384, 262_144, 3 << 20])
        terminal_line = source_census(terminal)
        self.assertEqual(typed.decode_crate_source_targets(terminal_line, 32_768), terminal)
        transferred = dict(original, terminal_frontier=terminal["terminal_frontier"],
                           terminal_work_transfer=[0, 262_144])
        self.assertEqual(typed.decode_crate_source_targets(source_census(transferred), 2),
                         transferred)
        retried = dict(transferred, terminal_retry=[
            [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1], 0, 42, 6, 90, 4095, 3])
        self.assertEqual(typed.decode_crate_source_targets(source_census(retried), 2), retried)
        terminal_work = dict(retried, terminal_original_work=[4, 10, 9, 3, 6, 2])
        self.assertEqual(typed.decode_crate_source_targets(source_census(terminal_work), 2),
                         terminal_work)
        self.assertEqual(typed.decode_sections(evidence + source_census(retried), "cquery"),
                         typed.decode_sections(evidence, "cquery"))
        self.assertEqual(typed.decode_sections(evidence + terminal_line, "cquery"),
                         typed.decode_sections(evidence, "cquery"))
        for invalid, rows in (
            (source_census(dict(original, origins=[0, 0, 0, True, 0, 0, 0])), 2),
            (source_census(dict(original, origins=[0, 0, 0, 0, 0, 0, 0])), 2),
            (source_census(dict(original, origins=[0, 0, 0, 2, 0, 0, 0])), 2),
            (source_census(dict(source_targets, origins=original["origins"])), 2),
            (source_census(dict(classified, first_gates=None)), 2),
            (source_census(dict(classified, first_gates=dict(gates, original=True))), 2),
            (source_census(dict(classified, first_gates=dict(gates, selected_file=0))), 2),
            (source_census(dict(classified, first_gates=dict(gates, selected_file=0, writer_limit=2))), 2),
            (source_census(dict(source_targets, terminal_frontier=terminal["terminal_frontier"])), 2),
            (source_census(dict(original, terminal_frontier=[2, 1, 0, 0])), 2),
            (source_census(dict(transferred, terminal_work_transfer=[0, 262_143])), 2),
            (source_census(dict(retried, terminal_retry=[retried["terminal_retry"][0],
                                                       3, 42, 6, 90, 4095, 3])), 2),
            (source_census(dict(retried, terminal_retry=[retried["terminal_retry"][0],
                                                       0, 42, 6, 90, 4096, 3])), 2),
            (source_census(dict(original, terminal_work_transfer=[0, 1])), 2),
            (source_census(dict(transferred, terminal_original_work=[0] * 6)), 2),
            (source_census(dict(retried, terminal_original_work=[4, 10, 9, 37, 6, 2])), 2),
            (source_census(dict(retried, terminal_original_work=[40, 10, 9, 3, 6, 2])), 2),
            (source_census(dict(retried, terminal_original_work=[4, 10, 9, 3, 11, 2])), 2),
            (source_census(dict(original, terminal_frontier=[1, 2, True, 0])), 2),
            (source_census(dict(original, terminal_frontier=[1, 2, 0, (3 << 20) + 1])), 2),
            (source_line + source_line, 2),
            (source_line.rstrip() + b" " * 256 + b"\n", 2),
            (source_line.replace(b'"proved":1', b'"proved":1,"proved":1'), 2),
            (source_census(dict(source_targets, version=True)), 2),
            (source_census(dict(source_targets, verb="aquery")), 2),
            (source_census(dict(source_targets, proved=True)), 2),
            (source_census(dict(source_targets, unprojected=-1)), 2),
            (source_census(dict(source_targets, proved=0, unprojected=0)), 2),
            (source_line, 1),
            (source_line, None),
        ):
            with self.subTest(rows=rows, prefix=invalid[:32]), self.assertRaises(ValueError):
                typed.decode_crate_source_targets(invalid, rows)

        def run(args, _limit):
            stderr = evidence + valid + source_line if args[0] == "cquery" else b""
            return subprocess.CompletedProcess(args, 0, b"root\n", stderr)

        graphs = public_bootstrap.graph_capture(
            run, [], [], stage="stage1", report=lambda *args, **kwargs: None, typed=True,
        )
        self.assertEqual(graphs["cquery"]["crate_info_shapes"], shape)
        self.assertNotIn("crate_info_shapes", graphs["aquery"])
        self.assertEqual(graphs["cquery"]["crate_source_targets"], source_targets)
        self.assertNotIn("crate_source_targets", graphs["aquery"])

        terminal = json_line({"error": "cquery_runtime_error", "message": "late receipt refusal"})
        refused = public_bootstrap.graph_capture(
            mock.Mock(return_value=subprocess.CompletedProcess([], 2, b"", valid + terminal)),
            [], [], stage="stage1", report=mock.Mock(), typed=True, verbs=("cquery",),
        )["cquery"]
        self.assertEqual(refused["exit"], 2)
        self.assertEqual(refused["crate_info_shapes_after_refusal"], shape)
        self.assertNotIn("typed", refused)
        self.assertNotIn("sha256", refused)

        coverage = json_line({"slug_graph_coverage": {
            "version": 1, "verb": "cquery", "configured_graph_receipt_unprojected": 1,
        }})
        refusal = {"version": 1, "verb": "cquery", "message": "writer visits 1150000/1150000"}
        receipt_refusal = json_line({"slug_graph_receipt_refusal": refusal})
        dot = b"digraph result {}\n"
        optional = public_bootstrap.graph_capture(
            mock.Mock(return_value=subprocess.CompletedProcess(
                [], 0, dot, valid + coverage + receipt_refusal,
            )),
            [], [], stage="stage1", report=mock.Mock(), typed=True, verbs=("cquery",),
        )["cquery"]
        partial = optional["typed"]
        self.assertEqual(optional["sha256"], hashlib.sha256(dot).hexdigest())
        self.assertEqual(optional["crate_info_shapes_after_refusal"], shape)
        self.assertEqual(partial["refusal"], refusal)
        self.assertEqual(partial["sections"], {})
        observed = (partial["sections"], partial["coverage"])
        self.assertFalse(typed.compare_graph_evidence("cquery", observed, observed)["matches"])
        for inconsistent in (coverage, receipt_refusal, coverage + receipt_refusal * 2):
            with self.assertRaises(ValueError):
                typed.decode_sections(inconsistent, "cquery")

        too_many_carriers = census(dict(shape, original_carriers=32_768))
        with self.assertRaises(ValueError):
            typed.decode_crate_info_shapes(too_many_carriers, None, diagnostic_only=True)

        for invalid, rows in (
            (valid + valid, 2),
            (valid.rstrip() + b" " * (2 << 10), 2),
            (valid.replace(b'"version":1', b'"version":1,"version":1'), 2),
            (census(dict(shape, version=True)), 2),
            (census(dict(shape, native_carriers=0)), 2),
            (census(dict(shape, build_info_frontier=dict(frontier, native_children=281))), 2),
            (census(dict(shape, build_info_frontier=dict(frontier, sampled_roots=False))), 2),
            (census(dict(shape, build_info_frontier=dict(frontier, truncated_roots=1))), 2),
            (census(dict(shape, fields={**fields, "unknown": {}})), 2),
            (census(dict(shape, fields=dict(fields, aliases=dict(fields["aliases"], absent=1)))), 2),
            (census(dict(shape, fields=dict(fields, aliases=dict(fields["aliases"], original_roots=0)))), 2),
            (valid, None),
            (valid, 32_769),
        ):
            with self.subTest(rows=rows, prefix=invalid[:32]), self.assertRaises(ValueError):
                typed.decode_crate_info_shapes(invalid, rows)

    def test_typed_receipt_requires_matching_complete_schema(self) -> None:
        from tools.v2_oracle import typed_graph_capture as typed

        verb = "cquery"
        required = typed.REQUIRED_SECTIONS[verb]
        self.assertEqual(len(required), typed.MAX_SECTIONS)
        receipt = {"version": 1, "verb": verb, "rows": 1, "visits": 2,
                   "encoded_bytes": 32, "sha256": "0" * 64}
        counts = dict.fromkeys(typed.REQUIRED_COVERAGE[verb], 0)
        records = [{"slug_graph_receipt": dict(receipt, section=section)} for section in required]
        records.append({"slug_graph_coverage": dict(counts, version=1, verb=verb)})
        stderr = b"\n".join(json.dumps(row, separators=(",", ":")).encode() for row in records)
        evidence = typed.decode_sections(stderr, verb)
        self.assertTrue(typed.compare_graph_evidence(verb, evidence, evidence)["matches"])

        sections, _ = evidence
        omitted = (sections, dict(counts, native_default_auxiliary_unprojected=1))
        self.assertFalse(typed.compare_graph_evidence(verb, omitted, omitted)["matches"])
        extra_count = (sections, dict(counts, unknown_field_unprojected=0))
        self.assertFalse(typed.compare_graph_evidence(verb, extra_count, extra_count)["matches"])
        changed = dict(sections, configurations=dict(sections["configurations"], sha256="1" * 64))
        mismatch = typed.compare_graph_evidence(verb, evidence, (changed, counts))
        self.assertTrue(mismatch["coverage_complete"])
        self.assertFalse(mismatch["sections"]["configurations"])
        self.assertFalse(mismatch["matches"])

    def test_action_component_capture_retires_input_and_output_on_invalid_receipt(self) -> None:
        from tools.v2_oracle import bootstrap_action_witness as witness

        action = f"{'a' * 64}/188"
        with tempfile.TemporaryDirectory() as directory:
            scratch = Path(directory)

            def capture(_args, *, env, **_options):
                self.assertEqual(Path(env["SLUG_V2_BOOTSTRAP_ACTIONS"]).read_text(), action + "\n")
                Path(env["SLUG_V2_BOOTSTRAP_ACTION_COMPONENTS"]).write_bytes(b"short")
                return subprocess.CompletedProcess([], 0, b"1 passed; 0 failed; 0 ignored", b"")

            with mock.patch.object(witness, "capture", side_effect=capture):
                with self.assertRaisesRegex(RuntimeError, "invalid component file"):
                    witness.capture_components(Path("harness"), scratch, scratch, {}, "loopback", [action])
            self.assertEqual(list(scratch.iterdir()), [])

    def test_directory_comparison_uses_producer_ordinals_and_exact_roots(self) -> None:
        from tools.v2_oracle import bootstrap_action_witness as witness

        def component(number):
            return bytes([number]) * 32 + (123).to_bytes(8, "little")

        command, selected = component(1), component(2)
        old_root, new_root = component(3), component(4)
        first = witness.ActionDirectoryArchive(
            Path("first"), ("a", "b"), ("p", "q"), command + selected + command + old_root, 0,
            archive_sha256="1" * 64,
        )
        second = witness.ActionDirectoryArchive(
            Path("second"), ("c", "a"), ("q", "p"), command + new_root + command + selected, 1,
            archive_sha256="2" * 64,
        )
        comparison = witness.compare_components(
            first.actions, second.actions, first.components, second.components,
            first_producers=first.producers, second_producers=second.producers,
        )

        def run(_argv, *, env, **_):
            self.assertEqual(env["SLUG_V2_BOOTSTRAP_DIRECTORY_FIRST_SHA256"], "1" * 64)
            self.assertEqual(env["SLUG_V2_BOOTSTRAP_DIRECTORY_SECOND_SHA256"], "2" * 64)
            receipt = {
                "first_root": env["SLUG_V2_BOOTSTRAP_DIRECTORY_FIRST_ROOT"],
                "second_root": env["SLUG_V2_BOOTSTRAP_DIRECTORY_SECOND_ROOT"],
                "rows": [{"path": "external", "change": "uncaptured"}],
                "visits": 1, "truncated": False,
            }
            lines = ("slug_directory_comparison=" + json.dumps(receipt)
                     + "\n1 passed; 0 failed; 0 ignored\n")
            return subprocess.CompletedProcess([], 0, lines.encode(), b"")

        with mock.patch.object(witness, "capture", side_effect=run) as capture:
            result = witness.compare_directory_archives(
                Path("harness"), Path("."), {}, first, second, comparison,
            )
        capture.assert_called_once()
        self.assertEqual(result["selected_rustc"]["rows"], [])
        self.assertEqual(result["first_changed_producer"]["first_ordinal"], 1)
        self.assertEqual(result["first_changed_producer"]["second_ordinal"], 0)
        self.assertEqual(result["first_changed_producer"]["rows"][0]["path"], "external")

    def test_directory_witness_retires_partial_capture(self) -> None:
        from tools.v2_oracle import bootstrap_action_witness as witness

        with tempfile.TemporaryDirectory() as directory:
            scratch = Path(directory)
            archive = witness.ActionDirectoryArchive(scratch / "archive", ("action",), None,
                                                     bytes(witness.ROW_BYTES), 0)

            def run(_argv, *, env, **_):
                Path(env["SLUG_V2_BOOTSTRAP_DIRECTORY_WITNESS"]).write_bytes(b"partial")
                return subprocess.CompletedProcess([], 1, b"", b"refused")

            with mock.patch.object(witness, "capture", side_effect=run):
                with self.assertRaisesRegex(RuntimeError, "selector failed"):
                    witness.capture_directory_witness(Path("harness"), scratch, scratch, {},
                                                      "loopback", archive, 1 << 20)
            self.assertEqual(list(scratch.iterdir()), [])

    def test_directory_request_counts_against_the_existing_disk_floor(self) -> None:
        from tools.v2_oracle import bootstrap_action_witness as witness
        from tools.v2_oracle_lib import bounded_process

        with tempfile.TemporaryDirectory() as directory:
            scratch = Path(directory)
            archive = witness.ActionDirectoryArchive(scratch / "archive", ("action",), None,
                                                     bytes(witness.ROW_BYTES), 0)

            def usage(path):
                self.assertEqual(path, scratch)
                return SimpleNamespace(free=196 if any(path.iterdir()) else 200)

            with (mock.patch.object(bounded_process.shutil, "disk_usage", side_effect=usage),
                  mock.patch.object(bounded_process.subprocess, "Popen") as launch):
                disk_growth = bounded_process.DiskGrowthGuard(scratch, 3)
                with self.assertRaisesRegex(bounded_process.DiskGrowthExceeded, "used 4 more bytes"):
                    witness.capture_directory_witness(Path("harness"), scratch, scratch, {},
                                                      "loopback", archive, disk_growth)
                launch.assert_not_called()
            self.assertEqual(list(scratch.iterdir()), [])

    def test_bootstrap_graph_propagates_disk_refusal(self) -> None:
        from tools.v2_oracle import public_bootstrap
        from tools.v2_oracle_lib.bounded_process import DiskGrowthExceeded

        run = mock.Mock(side_effect=DiskGrowthExceeded("scope floor crossed"))
        report = mock.Mock()
        with self.assertRaises(DiskGrowthExceeded):
            public_bootstrap.graph_capture(run, [], [], stage="stage1", report=report)
        run.assert_called_once()
        report.assert_not_called()

    def test_daemon_retirement_preserves_the_disk_refusal(self) -> None:
        from tools.v2_oracle import installed_daemon_witness as witness
        from tools.v2_oracle_lib.bounded_process import DiskGrowthExceeded

        with tempfile.TemporaryDirectory() as directory:
            daemon = witness.InstalledDaemon(Path(directory) / "out", Path(sys.executable))
            primary = DiskGrowthExceeded("scope floor crossed")
            with mock.patch.object(daemon, "_shutdown", side_effect=FileNotFoundError("peer executable")):
                with self.assertRaises(DiskGrowthExceeded) as result, daemon:
                    raise primary
                self.assertIs(result.exception, primary)
                self.assertIn("daemon cleanup failed", primary.__notes__[0])
                with self.assertRaises(FileNotFoundError):
                    daemon.__exit__(None, None, None)

    def test_rustc_parameter_capture_requires_the_selected_action_and_output(self) -> None:
        from tools.v2_oracle import bootstrap_action_witness as witness

        action, payload = f"{'a' * 64}/128", f"{'d' * 64}/12"
        primary = "bazel-out/opt/bin/app/slug_cli_v2/slug"
        row = {
            "action": action, "primary": primary, "digest": payload, "lines": 3,
            "command": f"{'b' * 64}/1024", "input_root": f"{'c' * 64}/331", "argument": 7,
            "path": f"{primary}-0.params", "is_executable": True, "argv_sha256": "e" * 64,
        }

        disk_guard = mock.sentinel.disk_guard

        def capture(argv, *, env, disk_growth, **_):
            self.assertIs(disk_growth, disk_guard)
            self.assertEqual(argv[2], witness.PARAMETER_SELECTOR)
            self.assertEqual(env["SLUG_V2_BOOTSTRAP_RUSTC_ACTION"], action)
            self.assertEqual(env["SLUG_V2_BOOTSTRAP_RUSTC_PRIMARY"], primary)
            stdout = "slug_rustc_parameter=" + json.dumps(row) + "\n1 passed; 0 failed; 0 ignored\n"
            return subprocess.CompletedProcess([], 0, stdout.encode(), b"")

        args = (Path("harness"), Path("."), {}, "loopback", action, primary)
        with mock.patch.object(witness, "capture", side_effect=capture):
            self.assertEqual(
                witness.capture_rustc_parameter(*args, disk_growth=disk_guard)["digest"], payload,
            )
            for key, changed in (("action", f"{'e' * 64}/128"),
                                 ("path", f"{primary}-1.params"), ("is_executable", False),
                                 ("argv_sha256", "invalid")):
                original = row[key]
                row[key] = changed
                with self.assertRaisesRegex(RuntimeError, "could not bind"):
                    witness.capture_rustc_parameter(*args, disk_growth=disk_guard)
                row[key] = original

    def test_rustc_parameter_projection_joins_exact_live_execution(self) -> None:
        from tools.v2_oracle import typed_graph_capture as typed

        primary = "bazel-out/opt/bin/app/slug_cli_v2/slug"
        row = {
            "version": 1, "primary": primary, "path": f"{primary}-0.params",
            "argument": 7, "digest": f"{'a' * 64}/12", "lines": 3, "argv_sha256": "b" * 64,
        }
        terminal = json.dumps({"slug_rustc_parameter_projection": row},
                              separators=(",", ":")).encode() + b"\n"
        projection = typed.decode_rustc_parameter_projection(terminal)
        witness = {**row, "is_executable": True}
        self.assertTrue(typed.rustc_parameter_matches(projection, witness))
        for field, replacement in (("argument", 8), ("digest", f"{'c' * 64}/12"),
                                   ("argv_sha256", "d" * 64), ("is_executable", False)):
            self.assertFalse(typed.rustc_parameter_matches(projection, {**witness, field: replacement}))
        with self.assertRaises(ValueError):
            typed.decode_rustc_parameter_projection(terminal * 2)
        self.assertEqual(typed.decode_sections(terminal, "aquery"), ({}, {}))
        refusal = (b'{"slug_rustc_parameter_coverage":{"version":1,'
                   b'"reason":"ambiguous_selected_rustc"}}\n')
        with self.assertRaisesRegex(ValueError, "ambiguous_selected_rustc"):
            typed.decode_rustc_parameter_projection(refusal)
        with self.assertRaisesRegex(ValueError, "duplicate"):
            typed.decode_rustc_parameter_projection(terminal + refusal)
        self.assertEqual(typed.decode_sections(refusal, "aquery"), ({}, {}))

    def test_rustc_crate_root_projection_binds_typed_aquery_without_adding_coverage(self) -> None:
        from tools.v2_oracle import public_bootstrap

        def line(key, value):
            return json.dumps({key: value}, separators=(",", ":")).encode() + b"\n"

        primary = "bazel-out/opt/bin/app/slug_cli_v2/slug"
        parameter = {
            "version": 1, "primary": primary, "path": f"{primary}-0.params",
            "argument": 7, "digest": f"{'a' * 64}/12", "lines": 3, "argv_sha256": "b" * 64,
        }
        declaration = {
            "version": 1, "verb": "aquery", "section": "aquery_declarations",
            "sha256": "c" * 64, "rows": 11, "visits": 14, "encoded_bytes": 100,
        }
        root = {
            "version": 1, "action_count": 5, "action": 4, "producer": 2, "output": 0,
            "argument": 7, "param_digest": parameter["digest"],
            "first_word_digest": f"{'d' * 64}/8", "declarations_sha256": declaration["sha256"],
        }
        prefix = line("slug_graph_receipt", declaration)
        parameter_line = line("slug_rustc_parameter_projection", parameter)

        def capture(stderr):
            runner = mock.Mock(return_value=subprocess.CompletedProcess([], 0, b"graph", stderr))
            return public_bootstrap.graph_capture(
                runner, [], [], stage="stage1", report=mock.Mock(), typed=True, verbs=("aquery",),
            )["aquery"]

        legacy = capture(prefix + parameter_line)
        self.assertNotIn("rustc_crate_root_projection", legacy)
        self.assertNotIn("rustc_crate_root_projection_error", legacy)
        root_line = line("slug_rustc_crate_root_projection", root)
        observed = capture(prefix + parameter_line + root_line)
        self.assertEqual(observed["rustc_crate_root_projection"], root)
        self.assertEqual(observed["typed"], legacy["typed"])
        self.assertFalse(public_bootstrap._complete_graph("aquery", observed))

        for field, value in (
            ("action", 5), ("producer", True), ("producer", 4), ("output", 1),
            ("action_count", 6), ("argument", 8), ("param_digest", f"{'a' * 64}/13"),
            ("declarations_sha256", "e" * 64), ("first_word_digest", f"{'d' * 64}/10"),
        ):
            with self.subTest(field=field, value=value):
                invalid = line("slug_rustc_crate_root_projection", {**root, field: value})
                self.assertTrue(
                    capture(prefix + parameter_line + invalid)["rustc_crate_root_projection_error"]
                )
        missing_count = {key: value for key, value in root.items() if key != "action_count"}
        for invalid in (
            prefix + parameter_line + line("slug_rustc_crate_root_projection", missing_count),
            prefix + parameter_line + root_line * 2,
            prefix + root_line,
            parameter_line + root_line,
        ):
            with self.subTest(stderr=invalid[:28]):
                result = capture(invalid)
                self.assertNotIn("rustc_crate_root_projection", result)
                self.assertTrue(result["rustc_crate_root_projection_error"])
                self.assertFalse(public_bootstrap._complete_graph("aquery", result))

    def test_action_components_report_changed_slots_and_selected_root(self) -> None:
        from tools.v2_oracle.bootstrap_action_witness import compare_components, summarize_components

        def digest(byte, size):
            return bytes([byte]) * 32 + size.to_bytes(8, "little")

        command, root = digest(11, 128), digest(12, 0)
        new_command, new_root = digest(13, 129), digest(14, 328)
        first = (command + root) * 5
        second = (command + root) + (command + new_root) + (new_command + root)
        second += (new_command + new_root) + (command + root)
        seen = compare_components(
            ["same", "a", "b", "c", "d"], ["same", "e", "f", "g", "h"], first, second,
        )
        for kind in ("command_only", "input_root_only", "both_component", "other_action_fields"):
            self.assertEqual(seen[f"{kind}_slots"], 1)
        self.assertEqual(seen["equal_action_component_conflicts"], 0)
        self.assertEqual(seen["first_difference"]["first"]["ordinal"], 1)
        actions = ["same", "e", "f", "g", "h"]
        self.assertEqual(summarize_components(second, actions, 1)["selected"], {
            "action_ordinal": 1,
            "action_digest": "e",
            "command_digest": f"{'0b' * 32}/128",
            "input_root_digest": f"{'0e' * 32}/328",
        })
        with self.assertRaisesRegex(ValueError, "selected ordinal"):
            summarize_components(second, actions, len(actions))
        with self.assertRaisesRegex(ValueError, "rows"):
            summarize_components(second[:-1], actions, 1)
        moved = compare_components(
            ["action-a", "action-b"], ["changed-b", "action-a"],
            (command + root) * 2, (command + new_root) + (command + root),
            first_producers=["producer-a", "producer-b"],
            second_producers=["producer-b", "producer-a"],
        )
        self.assertEqual(moved["moved_producers"], 2)
        self.assertEqual(moved["input_root_only_slots"], 1)
        self.assertEqual(moved["first_difference"]["producer_sha256"], "producer-b")
        self.assertEqual(moved["first_difference"]["first"]["ordinal"], 1)
        self.assertEqual(moved["first_difference"]["second"]["ordinal"], 0)

    def test_action_difference_distinguishes_reordering_and_changed_multiplicity(self) -> None:
        from tools.v2_oracle.public_bootstrap import _action_difference, _build_digests

        first, reordered, changed = ["a", "b", "a"], ["b", "a", "a"], ["a", "b", "b"]
        self.assertEqual(_action_difference(first, reordered), {
            "differing_positions": 2,
            "first_difference": {"ordinal": 0, "first": "a", "second": "b"},
            "first_only_occurrences": 0,
            "second_only_occurrences": 0,
        })
        self.assertEqual(_action_difference(first, changed), {
            "differing_positions": 1,
            "first_difference": {"ordinal": 2, "first": "a", "second": "b"},
            "first_only_occurrences": 1,
            "second_only_occurrences": 1,
        })
        output = {"producer": 1, "manifest_sha256": "manifest", "digest": "executable"}
        original, permutation, different = (
            _build_digests(actions, output) for actions in (first, reordered, changed)
        )
        self.assertEqual(original["selected_action_digest"], "b")
        self.assertNotEqual(original["action_order_sha256"], permutation["action_order_sha256"])
        self.assertEqual(original["action_membership_sha256"], permutation["action_membership_sha256"])
        self.assertNotEqual(original["action_membership_sha256"], different["action_membership_sha256"])

    def test_retained_probe_uses_one_cold_stage_and_requires_typed_graphs(self) -> None:
        self._check_bootstrap_warm_retry("hit", retained_probe=True)

    def test_warm_republish_only_requires_all_hits_without_graphs(self) -> None:
        for mode in ("hit", "miss", "refusal"):
            with self.subTest(mode=mode):
                self._check_bootstrap_warm_retry(mode, warm_republish_only=True)
        self._check_bootstrap_warm_retry("hit", warm_republish_only=True, output_mismatch="absent")

    def test_observed_warm_republish_requires_both_observers_and_producer_outputs(self) -> None:
        for worker, outputs in ((True, None), (False, None), (True, "absent")):
            with self.subTest(worker=worker, outputs=outputs):
                self._check_bootstrap_warm_retry(
                    "hit", warm_republish_only=True, observe_installed=True,
                    observe_worker=worker, output_mismatch=outputs,
                )

    def test_warm_republish_keeps_requested_observer_refusal_in_report(self) -> None:
        self._check_bootstrap_warm_retry(
            "hit", warm_republish_only=True, refuse_installed_retirement=True,
        )

    def test_warm_republish_reports_requested_cas_failure_independently(self) -> None:
        for fault in ("components", "action", "command", "argument_hash"):
            with self.subTest(fault=fault):
                self._check_bootstrap_warm_retry("hit", warm_republish_only=True, witness_fault=fault)

    def test_cold_divergence_still_checks_stage_two_retained_replay(self) -> None:
        self._check_bootstrap_warm_retry("hit", cold_identical=False)

    def test_unchanged_requests_do_not_hide_a_producer_output_mismatch(self) -> None:
        for where in ("cold", "warm"):
            with self.subTest(where=where):
                self._check_bootstrap_warm_retry("hit", output_mismatch=where)

    def test_plain_graphs_and_warm_hits_do_not_qualify_a_fixed_point(self) -> None:
        self._check_bootstrap_warm_retry("hit")

    def test_fixed_point_cli_requires_typed_graphs_action_cas_and_executable_custody(self) -> None:
        from tools.v2_oracle import public_bootstrap

        required = [
            "--stage0", "image", "--stage0-digest", "digest", "--profile", "profile",
            "--nativelink", "native", "--repo-env", "PATH=/usr/bin", "--scratch-parent", ".",
        ]
        typed = ["--typed-graphs", "--action-witness-harness", "witness"]
        worker = ["--worker-executable-custody"]
        installed = ["--installed-executable-custody", f"{'a' * 64}/4096"]
        for flags in (["--typed-graphs"], ["--action-witness-harness", "witness"],
                      typed, [*typed, *worker], [*typed, *installed]):
            with self.subTest(flags=flags), mock.patch.object(sys, "argv", ["bootstrap", *required, *flags]):
                with mock.patch.object(public_bootstrap, "checkout_output_scratch") as custody:
                    with self.assertRaises(SystemExit) as stopped:
                        public_bootstrap.main()
                    self.assertEqual(stopped.exception.code, 2)
                    custody.assert_not_called()
        with mock.patch.object(sys, "argv", ["bootstrap", *required, *typed, *worker, *installed]):
            with mock.patch.object(public_bootstrap, "checkout_output_scratch") as custody, \
                    mock.patch.object(public_bootstrap, "run_stages",
                                      return_value={"receipt_checks_passed": False}) as run, \
                    mock.patch("builtins.print"):
                self.assertEqual(public_bootstrap.main(), 2)
                custody.assert_called_once()
                run.assert_called_once()
                options = run.call_args.args[1]
                self.assertTrue(options.worker_executable_custody)
                self.assertEqual(options.installed_executable_custody, installed[1])
                self.assertTrue(run.call_args.kwargs["qualify"])

    def test_strict_matching_pair_passes_after_the_cleared_warm_replay(self) -> None:
        self._check_bootstrap_warm_retry("hit", qualify=True, directory_witness="bounded")

    def test_strict_runner_rejects_probe_or_missing_witnesses_before_preparation(self) -> None:
        from tools.v2_oracle import public_bootstrap

        for typed, harness, retained, warm in (
            (True, None, False, False),
            (False, Path("witness"), False, False),
            (True, Path("witness"), True, False),
            (False, Path("witness"), False, True),
        ):
            with self.subTest(typed=typed, harness=harness, retained=retained, warm=warm):
                options = SimpleNamespace(typed_graphs=typed, action_witness_harness=harness)
                with mock.patch.object(public_bootstrap, "profile_flags") as profile:
                    with self.assertRaisesRegex(ValueError, "strict qualification requires"):
                        public_bootstrap.run_stages(
                            None, options, qualify=True, retained_probe=retained,
                            warm_republish_only=warm,
                        )
                    profile.assert_not_called()

    def test_warm_bootstrap_receipt_and_graph_failures_remain_independent(self) -> None:
        for mode in ("miss", "refusal"):
            with self.subTest(mode=mode):
                self._check_bootstrap_warm_retry(mode)

    def test_requested_directory_witness_can_fail_an_otherwise_matching_pair(self) -> None:
        for witness in ("absent", "bounded", "capture_error", "comparison_error"):
            with self.subTest(witness=witness):
                self._check_bootstrap_warm_retry("hit", directory_witness=witness)

    def test_equal_rustc_parameter_bytes_do_not_hide_a_moved_argument(self) -> None:
        self._check_bootstrap_warm_retry("hit", parameter_placement_identical=False)

    def test_unfinished_bootstrap_writer_prevents_graphs(self) -> None:
        for mode in ("timeout", "disconnect", "unsafe_reset"):
            with self.subTest(mode=mode):
                self._check_bootstrap_warm_retry(mode)

    def test_bootstrap_graph_cutoff_retires_stage_before_independent_cold_build(self) -> None:
        for cutoff in ("timeout", "capture_limit"):
            with self.subTest(cutoff=cutoff):
                self._check_bootstrap_warm_retry("hit", graph_cutoff=cutoff)

    def test_bootstrap_qualification_stops_after_incomplete_first_stage(self) -> None:
        for cutoff in ("timeout", "capture_limit"):
            with self.subTest(cutoff=cutoff):
                self._check_bootstrap_warm_retry("hit", qualify=True, graph_cutoff=cutoff)
        for defect in ("refusal", "omission"):
            with self.subTest(defect=defect):
                self._check_bootstrap_warm_retry("hit", qualify=True, stage1_graph_defect=defect)
        self._check_bootstrap_warm_retry("hit", qualify=True, directory_witness="absent")

    def test_strict_bootstrap_retires_after_known_cold_proof_failure(self) -> None:
        for fault in ("components", "command", "argument_hash"):
            with self.subTest(fault=fault):
                self._check_bootstrap_warm_retry("hit", qualify=True, witness_fault=fault)
        self._check_bootstrap_warm_retry("hit", qualify=True, directory_witness="capture_error")
        self._check_bootstrap_warm_retry("hit", qualify=True, cold_identical=False)

    def test_strict_cold_mismatch_compares_captured_directory_archives(self) -> None:
        self._check_bootstrap_warm_retry("hit", qualify=True, cold_identical=False,
                                         directory_witness="bounded")

    @staticmethod
    def _action_harness_image(source):
        image = bytearray(64)
        image[:7] = b"\x7fELF\x02\x01\x01"
        image[16:20] = b"\x02\x00\x3e\x00"
        source.write_bytes(image)
        source.chmod(0o751)
        return image

    def test_bootstrap_action_witness_keeps_one_anonymous_pinned_image(self):
        from tools.v2_oracle import bootstrap_action_witness as witness, public_bootstrap

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "selected"
            image = self._action_harness_image(source)
            guard = mock.Mock()
            with mock.patch.object(public_bootstrap, "_clone_action_extent", return_value=False):
                with public_bootstrap._stage_action_harness(source, root, guard) as (pinned, digest):
                    source.unlink()
                    source.write_bytes(b"replacement")
                    self.assertEqual(os.pread(pinned.fd, len(image), 0), image)
                    self.assertEqual(digest, f"{hashlib.sha256(image).hexdigest()}/{len(image)}")
                    self.assertEqual(stat.S_IMODE(os.fstat(pinned.fd).st_mode), 0o551)
                    self.assertEqual(list(root.iterdir()), [source])
                    with mock.patch.object(witness, "capture") as launch:
                        witness._capture_harness(pinned, ["--exact"])
                        launch.assert_called_once_with(
                            [str(source), "--exact"], executable_fd=pinned.fd,
                        )
                        os.fchmod(pinned.fd, 0o500)
                        with self.assertRaisesRegex(RuntimeError, "pinned Action witness changed"):
                            witness._capture_harness(pinned, ["--exact"])
                    guard.check.assert_called()
            with self.assertRaises(OSError):
                os.fstat(pinned.fd)

    def test_bootstrap_action_witness_clone_is_limited_to_the_checked_extent(self):
        from tools.v2_oracle import public_bootstrap

        fcntl = public_bootstrap.fcntl
        with (mock.patch.object(fcntl, "FICLONERANGE", 42, create=True),
              mock.patch.object(fcntl, "ioctl") as ioctl):
            self.assertTrue(public_bootstrap._clone_action_extent(4, 5, 64))
            target, command, framed = ioctl.call_args.args
            self.assertEqual((target, command), (5, 42))
            self.assertEqual(public_bootstrap.struct.unpack("=qQQQ", framed), (4, 0, 64, 0))

    def test_bootstrap_action_witness_refuses_replacement_or_growth_during_copy(self):
        from tools.v2_oracle import public_bootstrap

        for mutation in ("replace", "grow"):
            with self.subTest(mutation=mutation), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                source = root / "selected"
                image = self._action_harness_image(source)

                def mutate(_source_fd, _target_fd, size):
                    self.assertEqual(size, len(image))
                    if mutation == "replace":
                        source.unlink()
                        self._action_harness_image(source)
                    else:
                        with source.open("ab") as stream:
                            stream.write(b"extra")
                    return False

                with mock.patch.object(public_bootstrap, "_clone_action_extent", side_effect=mutate):
                    message = "identity changed" if mutation == "replace" else "grew"
                    with self.assertRaisesRegex(ValueError, message):
                        with public_bootstrap._stage_action_harness(source, root, mock.Mock()):
                            self.fail("accepted a changing Action witness")
                self.assertEqual(list(root.iterdir()), [source])

    def test_strict_graph_capture_stops_after_incomplete_configured_receipt(self) -> None:
        from tools.v2_oracle import public_bootstrap, typed_graph_capture as typed

        def observe(args, _limit):
            verb = args[0]
            rows = [
                {"slug_graph_receipt": dict(
                    version=1, verb=verb, section=section, rows=1, visits=1,
                    encoded_bytes=1, sha256="0" * 64,
                )}
                for section in typed.REQUIRED_SECTIONS[verb]
            ]
            if keys := typed.REQUIRED_COVERAGE[verb]:
                coverage = dict.fromkeys(keys, 0)
                if verb == "cquery":
                    coverage["provider_payloads_unprojected"] = 1
                rows.append({"slug_graph_coverage": dict(version=1, verb=verb, **coverage)})
            stderr = b"".join(json.dumps(row, separators=(",", ":")).encode() + b"\n" for row in rows)
            return subprocess.CompletedProcess(args, 0, b"result", stderr)

        for strict, verbs in ((True, ["query", "cquery"]), (False, ["query", "cquery", "aquery"])):
            run = mock.Mock(side_effect=observe)
            result = public_bootstrap.graph_capture(
                run, [], [], stage="stage1", report=mock.Mock(), typed=True, require_complete=strict,
            )
            self.assertEqual(list(result), verbs)
            self.assertEqual([call.args[0][0] for call in run.call_args_list], verbs)
            self.assertEqual(result["cquery"]["typed"]["coverage"]["provider_payloads_unprojected"], 1)

    def test_bootstrap_prevents_launch_and_replay_after_same_inode_mode_drift(self):
        for mode in ("parked_mode", "launch_mode", "prewarm_mode"):
            with self.subTest(mode=mode):
                self._check_bootstrap_warm_retry(mode, qualify=True)
        self._check_bootstrap_warm_retry("prewarm_single_mode", warm_republish_only=True)

    def test_bootstrap_requires_independently_selected_validation_publication(self):
        self._check_bootstrap_warm_retry("hit", qualify=True)
        self._check_bootstrap_warm_retry("hit", qualify=True, drop_validation=True)
        self._check_bootstrap_warm_retry("hit", qualify=True, wrong_root_producer=True)
        self._check_bootstrap_warm_retry("hit", qualify=True, extra_publication=True)
        self._check_bootstrap_warm_retry("hit", qualify=True, root_mismatch=True)

    def test_strict_bootstrap_requires_executable_custody_after_comparison(self):
        for observe_worker in (False, True):
            with self.subTest(observe_worker=observe_worker):
                self._check_bootstrap_warm_retry(
                    "hit", qualify=True, observe_worker=observe_worker,
                )

    def test_bootstrap_requires_consumed_prerequisite_membership(self):
        for mismatch in ("missing_consumed", "same_count_substitution"):
            with self.subTest(mismatch=mismatch):
                self._check_bootstrap_warm_retry("hit", qualify=True, prerequisite_mismatch=mismatch)

    def test_aquery_prerequisites_bind_exact_declarations(self):
        from tools.v2_oracle.public_bootstrap import _prerequisite_commitment
        from tools.v2_oracle.typed_graph_capture import decode_aquery_prerequisites

        self.assertEqual(
            _prerequisite_commitment(["02" * 32, "03" * 32, "01" * 32]),
            (3, "43d2b95840e02c85d8425a244c6690b4e626320ef36f9bd5fadd367890e8ddf4"),
        )

        anchor = "a" * 64
        digest = "b" * 64

        def line(count):
            row = {"version": 1, "declarations_sha256": anchor, "count": count, "sha256": digest}
            return json.dumps({"slug_aquery_prerequisites": row}, separators=(",", ":")).encode() + b"\n"

        encoded = line(3)
        self.assertEqual(decode_aquery_prerequisites(encoded, {"sha256": anchor}, 4096), (3, digest))
        with self.assertRaisesRegex(ValueError, "exact declaration"):
            decode_aquery_prerequisites(encoded, {"sha256": "c" * 64}, 4096)
        with self.assertRaisesRegex(ValueError, "duplicate"):
            decode_aquery_prerequisites(encoded + encoded, {"sha256": anchor}, 4096)
        with self.assertRaisesRegex(ValueError, "invalid Aquery prerequisite commitment"):
            decode_aquery_prerequisites(line(True), {"sha256": anchor}, 4096)

    def test_aquery_requested_roots_bind_exact_declarations(self):
        from tools.v2_oracle.typed_graph_capture import decode_aquery_requested_roots

        anchor = "a" * 64
        commitment = "b" * 64

        def line(commitments):
            return json.dumps({"slug_aquery_requested_roots": dict(
                version=1, declarations_sha256=anchor, commitments=commitments,
            )}, separators=(",", ":")).encode() + b"\n"

        encoded = line([commitment])
        self.assertEqual(decode_aquery_requested_roots(encoded, {"sha256": anchor}),
                         ((commitment,), None))
        with self.assertRaisesRegex(ValueError, "exact declaration"):
            decode_aquery_requested_roots(encoded, {"sha256": "c" * 64})
        with self.assertRaisesRegex(ValueError, "duplicate"):
            decode_aquery_requested_roots(encoded + encoded, {"sha256": anchor})
        with self.assertRaisesRegex(ValueError, "invalid Aquery requested root commitments"):
            decode_aquery_requested_roots(line([commitment, commitment]), {"sha256": anchor})

    def _check_bootstrap_warm_retry(
        self, mode, *, cold_identical=True, parameter_placement_identical=True,
        retained_probe=False, warm_republish_only=False, directory_witness=None,
        witness_fault=None, graph_cutoff=None, qualify=False, stage1_graph_defect=None,
        output_mismatch=None, drop_validation=False, wrong_root_producer=False,
        extra_publication=False, root_mismatch=False, prerequisite_mismatch=None,
        observe_worker=False, observe_installed=False, refuse_installed_retirement=False,
    ) -> None:
        from tools.v2_oracle import public_bootstrap
        from tools.v2_oracle.bootstrap_action_witness import ROW_BYTES
        from tools.v2_oracle_lib.bounded_process import CaptureOutputLimit

        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)

            @contextmanager
            def stage(_custody, name, *, on_retired=None):
                active = root / name
                active.mkdir()
                try:
                    yield active, root / "native"
                except public_bootstrap._GraphCaptureAbort as error:
                    sequence.append((name, f"{error.kind}_unwound"))
                    raise
                finally:
                    if name == "stage1":
                        active.rename(root / "stage1-outputs")
                    retired.append(name)
                    if on_retired is not None:
                        on_retired()

            image = (7, 9)
            executable = Path(sys.executable)
            custody = SimpleNamespace(scratch=root, checkout=root)
            sequence = []
            retired = []

            def record(phase, **fields):
                if phase in ("public_bootstrap_stage1_incomplete", "public_bootstrap_stage2_incomplete"):
                    self.assertTrue((root / "stage1-outputs").is_dir())
                    self.assertEqual(retired[-1], fields["stage"])
                    self.assertEqual(public_bootstrap.stop_nativelink.call_count, len(retired))
                    sequence.append((fields["stage"], "qualification_refused"))
                elif phase == "public_bootstrap_directory_comparison" and qualify and not cold_identical:
                    self.assertEqual(retired, ["stage1", "stage2"])
                    self.assertEqual(public_bootstrap.stop_nativelink.call_count, 2)
                    sequence.append(("stage2", "directory_comparison"))
                elif phase == "public_bootstrap_action_components":
                    sequence.append((fields["stage"], "components"))
                elif phase == "public_bootstrap_rustc_parameter":
                    sequence.append((fields["stage"], "parameters"))
                elif phase == "public_bootstrap_action_component_comparison":
                    sequence.append(("stage2", "component_comparison"))
                elif phase in ("public_bootstrap_cold_build_comparison", "public_bootstrap_cold_build_mismatch"):
                    self.assertEqual(fields["matches"]["action_order"], cold_identical)
                    self.assertTrue(fields["matches"]["producer_order"])
                    self.assertTrue(fields["action_components_verified"])
                    sequence.append(("stage2", "cold_comparison"))

            options = SimpleNamespace(
                profile=root, repo_env=["PATH=/usr/bin"], stage0=executable,
                stage0_digest="stage-zero", nativelink=executable, cas_retention_bytes=1,
                disk_growth_bytes=1 << 30, timeout=1, report=record,
                action_witness_harness=executable,
                typed_graphs=qualify or directory_witness is not None,
                action_directory_witness=directory_witness not in (None, "absent"),
                worker_executable_custody=observe_worker,
                installed_executable_custody=(
                    "fixture-interpreter" if observe_installed or refuse_installed_retirement else None
                ),
            )
            output = {
                "producer": 1, "manifest_sha256": "manifest", "digest": "executable",
                "path": "bazel-out/fixture/bin/app/slug_cli_v2/slug", "mode": 0o555,
            }
            producers = ["a" * 64, "b" * 64]
            validation = {"producer": 0, "kind": "file", "path": output["path"] + ".validation"}
            expected_producers = producers
            if prerequisite_mismatch == "same_count_substitution":
                validation["producer"] = output["producer"]
                expected_producers = ["c" * 64, producers[1]]
            elif prerequisite_mismatch == "missing_consumed":
                expected_producers = [*producers, "c" * 64]
            expected_prerequisites = public_bootstrap._prerequisite_commitment(expected_producers)
            primary = {**output, "kind": "file"}
            required_roots = tuple(
                public_bootstrap._requested_publication_commitment(producers[item["producer"]], item)
                for item in (validation, primary)
            )
            publications = [primary] if drop_validation else [validation, primary]
            if wrong_root_producer:
                publications[0] = {**validation, "producer": primary["producer"]}
            if extra_publication:
                publications.append({
                    "producer": 0, "kind": "runfiles_tree", "path": output["path"] + ".runfiles",
                })
            cold = ["first", "second"]
            second = cold if cold_identical else list(reversed(cold))
            results = iter((cold, second, second))
            replay = subprocess.CompletedProcess([], 0, b"", b"")
            if mode == "refusal":
                replay = subprocess.CompletedProcess([], 2, b"", (
                    b'{"error":"build_runtime_error","command":"build","message":"refused",'
                    b'"runtime_mode":"daemon","invalidated_files":0}\n'
                ))
            elif mode == "disconnect":
                replay = subprocess.CompletedProcess([], 2, b"", (
                    b'{"error":"daemon_connect_error","command":"build","message":"connection closed",'
                    b'"runtime_mode":"daemon"}\n'
                ))
            cold_response = subprocess.CompletedProcess([], 0, b"", b"")
            single_stage = retained_probe or warm_republish_only
            cold_responses = [cold_response] if single_stage else [cold_response, cold_response]
            capture = mock.Mock(side_effect=[
                *cold_responses,
                subprocess.TimeoutExpired(["build"], 1) if mode == "timeout" else replay,
            ])

            def read_build(result, *, stage, warm, **_details):
                sequence.append((stage, "warm_build" if warm else "cold_build"))
                if warm and (mode == "miss" or result.returncode):
                    raise RuntimeError("warm command did not yield all cache hits")
                changed = (
                    output_mismatch == "cold" and stage == "stage2"
                    or output_mismatch == "warm" and warm
                )
                outputs = None if output_mismatch == "absent" else [
                    "c" * 64, ("e" if changed else "d") * 64,
                ]
                return next(results), output, (publications, []), producers, outputs

            real_graph_capture = public_bootstrap.graph_capture

            def read_graphs(_run, _repositories, _configured, *, stage, **_details):
                sequence.append((stage, "graphs"))
                rows = {verb: {"sha256": verb, "bytes": 1} for verb in ("query", "cquery", "aquery")}
                if graph_cutoff:
                    if stage == "stage1":
                        def cutoff_after_query(args, limit):
                            sequence.append((stage, args[0]))
                            if args[0] == "cquery":
                                if graph_cutoff == "timeout":
                                    raise subprocess.TimeoutExpired(args, 1)
                                raise CaptureOutputLimit("stdout", limit)
                            query_receipt = json.dumps({"slug_graph_receipt": dict(
                                version=1, verb="query", section="loading_query_edges",
                                rows=1, visits=1, encoded_bytes=1, sha256="0" * 64,
                            )}, separators=(",", ":")).encode()
                            return subprocess.CompletedProcess(args, 0, b"query", query_receipt)

                        return real_graph_capture(
                            cutoff_after_query, [], [], stage=stage, **_details,
                        )
                    rows["query"] = {"sha256": hashlib.sha256(b"query").hexdigest(), "bytes": 5}
                if retained_probe or options.typed_graphs:
                    from tools.v2_oracle import typed_graph_capture as typed

                    self.assertTrue(_details["typed"])
                    for verb, row in rows.items():
                        row["typed"] = {
                            "sections": dict.fromkeys(typed.REQUIRED_SECTIONS[verb], {"rows": 1}),
                            "coverage": dict.fromkeys(typed.REQUIRED_COVERAGE[verb], 0),
                        }
                    if retained_probe:
                        rows["aquery"]["typed"]["coverage"]["spawn_recipe_details_unprojected"] = 1
                    rows["aquery"]["rustc_parameter_projection"] = parameter
                    rows["aquery"]["prerequisite_membership"] = expected_prerequisites
                    rows["aquery"]["requested_publication_roots"] = (
                        required_roots[1:] if root_mismatch and stage == "stage2" else required_roots
                    )
                if stage == "stage1" and stage1_graph_defect == "omission":
                    rows["cquery"]["typed"]["coverage"]["provider_payloads_unprojected"] = 1
                if (stage == "stage1" and stage1_graph_defect == "refusal"
                        or stage == "stage2" and mode in ("miss", "refusal")):
                    rows["cquery"] = {"exit": 2}
                return rows

            recorded_digest = f"{'0' * 64}/0"
            parameter = {
                "digest": "parameter", "lines": 3, "command": recorded_digest,
                "input_root": recorded_digest, "path": f"{output['path']}-0.params",
                "is_executable": True, "argument": 3,
                "primary": output["path"], "argv_sha256": "a" * 64,
            }
            components = mock.Mock(return_value=bytes(2 * ROW_BYTES))
            if witness_fault == "components":
                components.side_effect = RuntimeError("Action CAS unavailable")
            parameters = iter((parameter, dict(parameter, argument=3 if parameter_placement_identical else 4)))

            def read_parameter(_harness, _workspace, _env, _endpoint, action, _primary, **_details):
                row = dict(next(parameters), action=action)
                if witness_fault == "action":
                    row["action"] = "unrelated"
                elif witness_fault == "command":
                    row["command"] = f"{'1' * 64}/0"
                elif witness_fault == "argument_hash":
                    del row["argv_sha256"]
                return row

            records = {"first": "checked", "second": "checked"}
            cache_records = mock.Mock(side_effect=[{}, records, records] if single_stage
                                      else [{}, records, {}, records, records])
            reset = mock.Mock(side_effect=RuntimeError("output custody changed")
                              if mode == "unsafe_reset" else None)
            directory_capture = mock.Mock(return_value={
                "sha256": "a" * 64, "selected_missing": 1, "other_walk_timed_out": True,
            })
            if directory_witness == "capture_error":
                directory_capture.side_effect = RuntimeError("capture unavailable")
            directory_compare = mock.Mock(return_value={"selected_rustc": {
                "first_root": recorded_digest, "second_root": recorded_digest,
                "rows": [], "truncated": False,
            }})
            if directory_witness == "comparison_error":
                directory_compare.return_value["selected_rustc"] = {"error": "compare unavailable"}
            parked_checks = 0

            def elf_image(path, digest):
                nonlocal parked_checks
                if digest == "fixture-interpreter":
                    info = Path("/proc/self/exe").stat()
                    return (info.st_dev, info.st_ino), stat.S_IMODE(info.st_mode)
                if path == root / "stage1-outputs" / "slug":
                    parked_checks += 1
                    if (mode == "parked_mode" and parked_checks == 1
                            or mode == "launch_mode" and parked_checks == 2):
                        return image, 0o500
                if (mode == "prewarm_mode" and path == root / "stage2" / "slug"
                        or mode == "prewarm_single_mode" and path == root / "stage1" / "slug"):
                    return image, 0o500
                return image, 0o555

            with mock.patch.multiple(
                public_bootstrap,
                profile_flags=mock.Mock(return_value=([], "profile", "worker")),
                _stage_action_harness=mock.Mock(return_value=nullcontext((executable, "test-image"))),
                verified_elf=mock.Mock(side_effect=elf_image),
                _stage_with_native_store=stage,
                start_nativelink=mock.Mock(return_value=SimpleNamespace(root=root, endpoint="local")),
                stop_nativelink=mock.Mock(),
                _cache_records=cache_records,
                InstalledDaemon=mock.Mock(return_value=nullcontext(
                    SimpleNamespace(binary=image, sample=lambda: 1)
                )),
                capture=capture,
                observe_installed_stage=mock.Mock(return_value=nullcontext(SimpleNamespace(
                    run=capture, sample=lambda daemon: daemon.sample(),
                    retire=mock.Mock(
                        side_effect=RuntimeError("observer exit refused") if refuse_installed_retirement else None,
                        return_value=SimpleNamespace(observer_pid=2, daemon_pid=1, clients=2),
                    ),
                ))),
                capture_components=components,
                capture_directory_witness=directory_capture,
                compare_directory_archives=directory_compare,
                capture_rustc_parameter=read_parameter,
                build_receipt=read_build,
                publication=lambda active, *_: ((active / "slug", image), output),
                graph_capture=read_graphs,
                _clear_stage_publication=reset,
            ):
                if mode == "timeout":
                    with self.assertRaises(subprocess.TimeoutExpired):
                        public_bootstrap.run_stages(custody, options)
                elif mode in ("disconnect", "unsafe_reset"):
                    with self.assertRaisesRegex(RuntimeError, "completed daemon|output custody"):
                        public_bootstrap.run_stages(custody, options)
                elif mode in ("parked_mode", "launch_mode", "prewarm_mode", "prewarm_single_mode"):
                    with self.assertRaisesRegex(RuntimeError, "identity or mode"):
                        public_bootstrap.run_stages(
                            custody, options, qualify=qualify, warm_republish_only=warm_republish_only,
                        )
                    cold_runs = 2 if mode == "prewarm_mode" else 1
                    self.assertEqual(capture.call_count, cold_runs)
                    self.assertEqual(public_bootstrap.stop_nativelink.call_count, cold_runs)
                    reset.assert_not_called()
                    return
                else:
                    report = public_bootstrap.run_stages(
                        custody, options, retained_probe=retained_probe,
                        warm_republish_only=warm_republish_only, qualify=qualify,
                    )
            if qualify and (witness_fault or directory_witness == "capture_error" or not cold_identical):
                stage = "stage2" if not cold_identical else "stage1"
                self.assertEqual(list(report["stages"]), retired)
                self.assertEqual(retired, ["stage1", "stage2"] if stage == "stage2" else ["stage1"])
                if stage == "stage2":
                    self.assertEqual(report["stage2_refusal"]["cold_mismatches"], ["action_order"])
                    if directory_witness == "bounded":
                        directory_compare.assert_called_once()
                        self.assertTrue(report["action_directory_sample_collected"])
                        self.assertEqual(report["action_directory_comparison"],
                                         directory_compare.return_value)
                        self.assertEqual(sequence[-2], ("stage2", "directory_comparison"))
                else:
                    missing = (
                        "action_cas" if witness_fault == "components"
                        else "rustc_parameter_cas" if witness_fault else "action_directory"
                    )
                    self.assertIn(missing, report["stage1_refusal"]["missing_witnesses"])
                self.assertNotIn("graphs", report["stages"][stage])
                self.assertIsNone(report["stages"][stage]["warm"])
                self.assertNotIn((stage, "warm_build"), sequence)
                self.assertEqual(sequence[-1], (stage, "qualification_refused"))
                self.assertEqual(capture.call_count, len(retired))
                self.assertFalse(report["receipt_checks_passed"])
                reset.assert_not_called()
                return
            if prerequisite_mismatch:
                self.assertFalse(report["receipt_checks_passed"])
                self.assertEqual(report["stage1_refusal"], {
                    "incomplete_graphs": [],
                    "missing_witnesses": ["prerequisite_membership"],
                })
                self.assertTrue(report["stages"]["stage1"]["requested_publication_roots_match"])
                self.assertFalse(report["stages"]["stage1"]["prerequisite_membership_match"])
                self.assertEqual(retired, ["stage1"])
                reset.assert_not_called()
                return
            if drop_validation or wrong_root_producer or extra_publication:
                self.assertFalse(report["receipt_checks_passed"])
                self.assertEqual(report["stages"]["stage1"]["requested_publication_roots_status"],
                                 "unverified_supplement" if extra_publication else "missing_requested")
                self.assertEqual(report["stage1_refusal"], {
                    "incomplete_graphs": [],
                    "missing_witnesses": ["requested_publication_roots"],
                })
                self.assertEqual(retired, ["stage1"])
                self.assertEqual([call.args[1] for call in cache_records.call_args_list], [[], cold])
                reset.assert_not_called()
                return
            if qualify and (graph_cutoff or stage1_graph_defect):
                self.assertEqual(list(report["stages"]), ["stage1"])
                self.assertIn("cquery", report["stage1_refusal"]["incomplete_graphs"])
                self.assertFalse(report["receipt_checks_passed"])
                self.assertEqual(sequence[-1], ("stage1", "qualification_refused"))
                self.assertTrue(all(stage == "stage1" for stage, _ in sequence))
                capture.assert_called_once()
                reset.assert_not_called()
                return
            if warm_republish_only:
                self.assertEqual(sequence, [
                    ("stage1", "cold_build"), ("stage1", "components"), ("stage1", "parameters"),
                    ("stage1", "warm_build"),
                ])
                hit = mode == "hit"
                self.assertEqual(report["warm_republish_passed"], hit and not refuse_installed_retirement)
                if refuse_installed_retirement:
                    self.assertTrue(report["stage"]["warm"]["passed"])
                    self.assertEqual(report["stage"]["installed_executable_custody"]["status"], "incomplete")
                if hit and output_mismatch == "absent":
                    self.assertIsNone(report["stage"]["warm"]["producer_outputs_match"])
                self.assertEqual(report["action_cas_witness_passed"], witness_fault is None)
                self.assertEqual(report["observed_probe_passed"], (
                    hit and observe_installed and observe_worker
                    and not refuse_installed_retirement and witness_fault is None
                    and output_mismatch != "absent"
                ))
                self.assertEqual(report["stage"]["retained_hits"], 2 if hit else 0)
                self.assertNotIn("graphs", report["stage"])
                self.assertNotIn("typed_graph_coverage", report)
                self.assertNotIn("receipt_checks_passed", report)
                self.assertEqual([call.args[1] for call in cache_records.call_args_list],
                                 [[], cold, cold] if hit else [[], cold])
                reset.assert_called_once()
                return
            if retained_probe:
                self.assertEqual(sequence, [
                    ("stage1", "cold_build"), ("stage1", "components"), ("stage1", "parameters"),
                    ("stage1", "warm_build"), ("stage1", "graphs"),
                ])
                self.assertEqual(report["stage"]["retained_hits"], 2)
                self.assertTrue(report["stage"]["rustc_parameter_aquery"])
                self.assertEqual(report["typed_graph_coverage"], {
                    "query": True, "cquery": True, "aquery": False,
                })
                self.assertFalse(report["retained_probe_passed"])
                self.assertNotIn("receipt_checks_passed", report)
                self.assertEqual([call.args[1] for call in cache_records.call_args_list], [[], cold, cold])
                reset.assert_called_once()
                return
            expected = [
                ("stage1", "cold_build"), ("stage1", "components"), ("stage1", "parameters"),
                ("stage1", "graphs"), ("stage2", "cold_build"), ("stage2", "components"),
                ("stage2", "parameters"), ("stage2", "component_comparison"), ("stage2", "cold_comparison"),
            ]
            if graph_cutoff:
                self.assertEqual(sequence, [
                    *expected[:4], ("stage1", "query"), ("stage1", "cquery"),
                    ("stage1", f"{graph_cutoff}_unwound"), *expected[4:],
                    ("stage2", "warm_build"), ("stage2", "graphs"),
                ])
                stage1 = report["stages"]["stage1"]
                self.assertEqual(list(stage1["graphs"]), ["query", "cquery"])
                cutoff_evidence = (
                    {"error": "TimeoutExpired"} if graph_cutoff == "timeout"
                    else {"error": "CaptureOutputLimit", "stream": "stdout",
                          "limit": public_bootstrap.MAX_GRAPH_LOG}
                )
                self.assertEqual(stage1["graphs"]["cquery"], cutoff_evidence)
                self.assertEqual(stage1[f"graph_{graph_cutoff}"], {
                    "verb": "cquery", "omitted_verbs": ["aquery"],
                })
                self.assertEqual(report["graph_matches"], {
                    "query": True, "cquery": False, "aquery": False,
                    "rustc_parameter": True, "rustc_parameter_placement": True,
                })
                self.assertTrue(report["stages"]["stage2"]["warm"]["passed"])
                self.assertFalse(report["receipt_checks_passed"])
                return
            if mode in ("hit", "miss", "refusal"):
                self.assertEqual(sequence, [*expected, ("stage2", "warm_build"), ("stage2", "graphs")])
                self.assertEqual(report["cold_matches"]["action_order"], cold_identical)
                self.assertEqual(report["cold_matches"]["producer_outputs"], output_mismatch != "cold")
                self.assertTrue(report["cold_matches"]["output_manifest"])
                self.assertEqual(report["comparison_checks_passed"],
                                 qualify and mode == "hit" and cold_identical
                                 and parameter_placement_identical and output_mismatch is None
                                 and not root_mismatch
                                 and directory_witness in (None, "absent", "bounded"))
                self.assertFalse(report["receipt_checks_passed"])
                missing = ["installed_outer"]
                if observe_worker:
                    for value in report["stages"].values():
                        self.assertEqual(value["worker_executable_custody"]["status"], "closed")
                else:
                    missing.append("nativelink_worker")
                self.assertEqual(report["executable_custody_missing"], missing)
                self.assertEqual(report["typed_graph_witness_passed"], options.typed_graphs and mode == "hit")
                self.assertEqual(report["requested_publication_roots_passed"], qualify and not root_mismatch)
                self.assertEqual(report["prerequisite_membership_passed"], qualify)
                self.assertEqual(report["action_cas_witness_passed"],
                                 options.typed_graphs and parameter_placement_identical)
                self.assertFalse(report["exhaustive_post_build_cas_audit_verified"])
                if directory_witness in (None, "absent"):
                    self.assertNotIn("action_directory_sample_collected", report)
                    directory_capture.assert_not_called()
                    directory_compare.assert_not_called()
                else:
                    self.assertTrue(all(report["typed_graph_matches"].values()))
                    self.assertEqual(report["action_directory_sample_collected"],
                                     directory_witness == "bounded")
                    if directory_witness == "bounded":
                        self.assertEqual(report["stages"]["stage2"]["action_directory_sample"]["selected_missing"], 1)
                    self.assertEqual(directory_capture.call_count, 2)
                    self.assertEqual(directory_compare.call_count,
                                     0 if directory_witness == "capture_error" else 1)
                stage2 = report["stages"]["stage2"]
                replay_passed = mode == "hit" and output_mismatch != "warm"
                self.assertEqual(stage2["retained_hits"], 2 if replay_passed else 0)
                self.assertEqual(stage2["warm"]["passed"], replay_passed)
                if replay_passed:
                    self.assertEqual(stage2["warm"]["action_cache_records_sha256"],
                                     stage2["cold_action_cache_records_sha256"])
                self.assertEqual(report["graph_matches"]["cquery"], mode == "hit")
                self.assertTrue(report["graph_matches"]["aquery"])
                self.assertTrue(report["graph_matches"]["rustc_parameter"])
                self.assertEqual(report["graph_matches"]["rustc_parameter_placement"],
                                 parameter_placement_identical)
                self.assertEqual(report["stages"]["stage2"]["action_components"]["rows"], 2)
                if mode != "hit":
                    self.assertIn("cache hits", stage2["warm"]["error"])
            else:
                self.assertEqual(sequence, expected)
            reset.assert_called_once()
            expected_cache = [[], cold, [], second]
            if mode == "hit" and output_mismatch != "warm":
                expected_cache.append(second)
            self.assertEqual([call.args[1] for call in cache_records.call_args_list], expected_cache)

    def test_bootstrap_action_cache_requires_exact_hash_and_size(self) -> None:
        from tools.v2_oracle import public_bootstrap

        with tempfile.TemporaryDirectory() as fixture:
            root = Path(fixture)
            digests = root / "ac/content/d2"
            digests.mkdir(parents=True)
            strings = digests.with_name("s2")
            strings.mkdir()
            h, i = "a" * 64, "b" * 64
            actions = [f"{h}/144", f"{i}/188"]
            first = digests / f"{h}-144-136"
            second = digests / f"{i}-188-2"
            self.assertEqual(public_bootstrap._cache_records(root, []), {})
            first.write_bytes(b"different-sized ActionResult")
            second.write_bytes(b"second result")
            observed = public_bootstrap._cache_records(root, list(reversed(actions)))
            self.assertEqual(list(sorted(observed)), actions)
            self.assertEqual(observed[actions[0]][0], 136)
            self.assertEqual(observed[actions[1]][0], 2)

            wrong_size = digests / f"{h}-145-136"
            first.rename(wrong_size)
            with self.assertRaisesRegex(RuntimeError, "unreported"):
                public_bootstrap._cache_records(root, actions)
            wrong_size.rename(first)
            with self.assertRaisesRegex(RuntimeError, "lacks reported"):
                public_bootstrap._cache_records(root, actions + [f"{'c' * 64}/111"])

            duplicate = digests / f"{h}-144-137"
            duplicate.write_bytes(b"different generation")
            with self.assertRaisesRegex(RuntimeError, "duplicate"):
                public_bootstrap._cache_records(root, actions)
            duplicate.unlink()
            first.rename(duplicate)
            self.assertNotEqual(public_bootstrap._cache_records(root, actions), observed)
            duplicate.rename(first)
            with mock.patch.object(public_bootstrap, "MAX_ACTION_CACHE_BYTES", 1):
                with self.assertRaisesRegex(RuntimeError, "byte budget"):
                    public_bootstrap._cache_records(root, actions)

            (strings / "foreign-1").write_bytes(b"string-keyed entry")
            with self.assertRaisesRegex(RuntimeError, "string-keyed"):
                public_bootstrap._cache_records(root, actions)

    def test_warm_bootstrap_reset_preserves_claims_and_never_follows_links(self) -> None:
        from tools.v2_oracle.public_bootstrap import _clear_stage_publication, identity

        with tempfile.TemporaryDirectory() as scope:
            scratch = Path(scope)
            active = scratch / "bazel-out"
            active.mkdir(mode=0o700)
            markers = active / ".slug-configurations"
            markers.mkdir()
            (markers / "claim").write_bytes(b"owner")
            tree = active / "config" / "bin" / "slug.runfiles"
            tree.mkdir(parents=True)
            (tree / "input").write_bytes(b"published")
            outside = scratch / "outside"
            outside.write_bytes(b"preserve")
            (tree / "alias").symlink_to(outside)
            tree.chmod(0o555)
            original = identity(active.stat())
            marker_identity = identity(markers.stat())
            _clear_stage_publication(active, original, scratch)
            self.assertEqual(identity(active.stat()), original)
            self.assertEqual([markers], list(active.iterdir()))
            self.assertEqual(identity(markers.stat()), marker_identity)
            self.assertEqual((markers / "claim").read_bytes(), b"owner")
            self.assertEqual(outside.read_bytes(), b"preserve")
            self.assertEqual(set(scratch.iterdir()), {active, outside})

    def test_release_query_dot_compares_canonical_endpoints_without_discarding_ordinary_status(self) -> None:
        from tools.v2_oracle import public_bootstrap, release_query_topology as topology

        header = b"digraph mygraph {\n  node [shape=box];\n"
        root = b'  "//app/slug_cli_v2:slug"\n'
        leaf = b'  "@@dep+//pkg:leaf"\n'
        isolated = b'  "@@dep+//pkg:isolated"\n'
        edge = b'  "//app/slug_cli_v2:slug" -> "@@dep+//pkg:leaf"\n'
        bazel = topology.parse_release_query_topology(
            header + root.replace(b"//", b"@@//") + edge + leaf + isolated + b"}\n",
        )
        ordinary = header + isolated + leaf + root + edge + b"}\n"
        report = topology.compare_release_query_topology(bazel, ordinary)
        self.assertTrue(report["matched"])
        self.assertEqual(report["slug"]["nodes"], 3)
        self.assertEqual(report["slug"]["directed_edges"], 1)
        self.assertNotEqual(report["bazel"]["sha256"], report["slug"]["sha256"])

        report = topology.compare_release_query_topology(bazel, ordinary.replace(b"@@dep+", b"@@other+"))
        self.assertEqual((report["missing_nodes"], report["extra_nodes"]), (2, 2))
        self.assertEqual((report["missing_edges"], report["extra_edges"]), (1, 1))
        reversed_edge = b'  "@@dep+//pkg:leaf" -> "//app/slug_cli_v2:slug"\n'
        report = topology.compare_release_query_topology(bazel, ordinary.replace(edge, reversed_edge))
        self.assertFalse(report["matched"])
        self.assertEqual((report["missing_edges"], report["extra_edges"]), (1, 1))

        extra_edge = edge.replace(b":leaf", b":isolated")
        rows = [root, edge, extra_edge, leaf, isolated]
        bazel_multiple = topology.parse_release_query_topology(header + b"".join(rows) + b"}\n")
        other = lambda records: (header + b"".join(records) + b"}\n").replace(b"@@dep+", b"@@other+")
        reported = topology.compare_release_query_topology(bazel_multiple, other(rows))
        reordered = topology.compare_release_query_topology(
            topology.parse_release_query_topology(header + b"".join(reversed(rows)) + b"}\n"),
            other(reversed(rows)),
        )
        self.assertEqual((reported["missing_edges"], reported["extra_edges"]), (2, 2))
        self.assertEqual(reported["first_missing"], {"edge": ["//app/slug_cli_v2:slug", "@@dep+//pkg:isolated"]})
        self.assertEqual(reported["first_extra"], {"edge": ["//app/slug_cli_v2:slug", "@@other+//pkg:isolated"]})
        for key in ("first_missing", "first_extra"):
            self.assertEqual(reported[key], reordered[key])

        no_isolated = topology.compare_release_query_topology(bazel, ordinary.replace(isolated, b""))
        self.assertEqual(no_isolated["first_missing"], {"node": "@@dep+//pkg:isolated"})
        self.assertNotIn("first_extra", no_isolated)

        # This endpoint fits the raw input bound but its JSON escapes exceed
        # the display bound. Its digest still identifies every exact byte.
        long_endpoint = b"@@dep+//pkg:" + "é".encode() * 64
        long_dot = ordinary.replace(b"@@dep+//pkg:leaf", long_endpoint)
        long_report = topology.compare_release_query_topology(bazel, long_dot)
        self.assertEqual(long_report["first_extra"]["edge"][1], {
            "sha256": hashlib.sha256(long_endpoint).hexdigest(), "bytes": len(long_endpoint),
        })
        for key in ("first_missing", "first_extra"):
            self.assertLessEqual(len(json.dumps(long_report[key])),
                                 2 * topology.MAX_ENDPOINT_JSON_BYTES + 32)

        result = subprocess.CompletedProcess([], 0, ordinary[:-2], b"")
        evidence = public_bootstrap.graph_capture(
            mock.Mock(return_value=result), [], [], stage="stage1", report=mock.Mock(),
            verbs=("query",), bazel_query_topology=bazel,
        )["query"]
        self.assertEqual(evidence["sha256"], hashlib.sha256(result.stdout).hexdigest())
        self.assertFalse(evidence["bazel_endpoint_topology"]["matched"])

    def test_release_query_dot_refuses_ambiguity_and_checks_limits(self) -> None:
        from tools.v2_oracle import release_query_topology as topology

        header = b"digraph mygraph {\n  node [shape=box];\n"
        root = b'  "//app/slug_cli_v2:slug"\n'
        leaf = b'  "@@dep+//pkg:leaf"\n'
        edge = b'  "//app/slug_cli_v2:slug" -> "@@dep+//pkg:leaf"\n'
        graph = header + root + edge + leaf + b"}\n"
        for bad in (
            graph + leaf,
            graph[:-2],
            graph.replace(leaf, b"", 1),
            graph.replace(root, b"", 1),
            graph.replace(root, root + root.replace(b"//", b"@@//")),
            graph.replace(edge, edge + edge),
            graph.replace(b"@@dep+", b"@dep"),
            graph.replace(b"@@dep+", b"@@dep+\\"),
            graph.replace(edge, edge[:-1] + b' [label="condition"];\n'),
            graph.replace(edge, edge.replace(b"@@dep+//pkg:leaf", b"//app/slug_cli_v2:slug")),
        ):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                topology.parse_release_query_topology(bad)
        with mock.patch.multiple(topology, MAX_DOT_BYTES=len(graph), MAX_DOT_NODES=2, MAX_DOT_EDGES=1):
            self.assertEqual(len(topology.parse_release_query_topology(graph).edges), 1)
            with self.assertRaisesRegex(ValueError, "raw byte limit"):
                topology.parse_release_query_topology(graph + b"\n")
        with mock.patch.object(topology, "MAX_DOT_NODES", 1):
            with self.assertRaisesRegex(ValueError, "node limit"):
                topology.parse_release_query_topology(graph)
        with mock.patch.object(topology, "MAX_DOT_EDGES", 0):
            with self.assertRaisesRegex(ValueError, "edge limit"):
                topology.parse_release_query_topology(graph)

    def test_graph_checkpoints_keep_completed_rows_when_later_graphs_fail(self) -> None:
        from tools.v2_oracle.public_bootstrap import graph_capture

        result = subprocess.CompletedProcess([], 0, b"root\n", b"")
        failure = subprocess.CompletedProcess([], 2, b"", b"a" * 2048 + b"refused")
        events = []

        def run(args, _limit):
            return result if args[0] == "query" else failure

        evidence = graph_capture(run, [], [], stage="stage1",
                                 report=lambda event, **fields: events.append((event, fields)))
        self.assertEqual(evidence["query"]["sha256"], hashlib.sha256(b"root\n").hexdigest())
        self.assertEqual([fields["verb"] for _, fields in events], ["query", "cquery", "aquery"])
        self.assertEqual(events[0][1]["evidence"], evidence["query"])
        self.assertTrue(evidence["cquery"]["stderr_tail"].endswith("refused'"))
        self.assertLess(len(evidence["cquery"]["stderr_tail"]), 520)

        primer = mock.Mock(return_value=result)
        selected = graph_capture(primer, [], [], stage="primer", report=mock.Mock(),
                                 typed=True, verbs=("aquery",))
        self.assertEqual(list(selected), ["aquery"])
        self.assertEqual(selected["aquery"]["typed"]["sections"], {})
        args, _ = primer.call_args.args
        self.assertEqual(args, ["aquery", "deps(//app/slug_cli_v2:slug)", "--output=text",
                                "--include_file_write_contents", "--slug_graph_receipt"])
        primer.assert_called_once()

    def test_profile_refuses_unreviewed_admission_and_malformed_worker_pin(self) -> None:
        from tools.v2_oracle.bootstrap_profile import profile_data

        admission = b"slug-cquery-admission-v1\n"
        expected = hashlib.sha256(admission).hexdigest()
        pin = b"a" * 64 + b"/78616\n"
        files = profile_data(admission, expected, pin)
        self.assertEqual(files["admission.tsv"], admission)
        self.assertEqual(files["worker.digest"], pin)
        with self.assertRaisesRegex(ValueError, "reviewed SHA-256"):
            profile_data(admission + b"changed", expected, pin)
        with self.assertRaisesRegex(ValueError, "worker pin"):
            profile_data(admission, expected, b"B" * 64 + b"/78616\n")

    def test_native_store_waits_for_custody_and_survives_failed_retirement(self) -> None:
        from tools.v2_oracle import public_bootstrap

        for recovery_required in (False, True):
            with self.subTest(recovery_required=recovery_required):
                custody = mock.Mock(scratch=Path("/unused"), recovery_required=False)
                storage = mock.MagicMock()
                storage.__enter__.return_value = "/unused/store"
                custody.stage.return_value = stage = mock.MagicMock()
                stage.__enter__.return_value = Path("/unused/bazel-out")

                def retire(*_):
                    storage.cleanup.assert_not_called()
                    custody.recovery_required = recovery_required
                    if recovery_required:
                        raise RuntimeError("custody requires recovery")

                stage.__exit__.side_effect = retire
                with mock.patch.object(public_bootstrap.tempfile, "TemporaryDirectory", return_value=storage):
                    if recovery_required:
                        with self.assertRaisesRegex(RuntimeError, "custody requires recovery"):
                            with public_bootstrap._stage_with_native_store(custody, "stage1"):
                                pass
                        storage.cleanup.assert_not_called()
                    else:
                        with public_bootstrap._stage_with_native_store(custody, "stage1") as (_, store):
                            self.assertEqual(store, Path("/unused/store"))
                            storage.cleanup.assert_not_called()
                        storage.cleanup.assert_called_once_with()

    def test_installed_custody_covers_exact_launch_and_both_independent_stages(self):
        from tools.v2_oracle import public_bootstrap

        def row(index, clients):
            proof = dict(launch_digest=f"digest{index}", launch_file_identity=(1, index), launch_mode=0o555)
            return dict(
                **proof,
                generation=100 + index,
                installed_executable_custody=dict(
                    **proof, scope="installed_outer", status="closed", observer_pid=90 + index,
                    daemon_pid=100 + index, client_execs=clients,
                ),
                worker_executable_custody={"status": "closed"},
            )

        rows = {"stage1": row(1, 4), "stage2": row(2, 5)}
        self.assertEqual(public_bootstrap._executable_custody_missing(rows), [])
        for substituted in (
            rows["stage1"]["installed_executable_custody"],
            dict(rows["stage2"]["installed_executable_custody"], status="incomplete"),
            dict(rows["stage2"]["installed_executable_custody"], launch_file_identity=(1, 9)),
            dict(rows["stage2"]["installed_executable_custody"], daemon_pid=100),
            dict(rows["stage2"]["installed_executable_custody"], observer_pid=True),
            dict(rows["stage2"]["installed_executable_custody"], scope="nativelink_worker"),
            dict(rows["stage2"]["installed_executable_custody"], client_execs=4),
        ):
            missing = dict(rows, stage2=dict(rows["stage2"], installed_executable_custody=substituted))
            self.assertEqual(public_bootstrap._executable_custody_missing(missing), ["installed_outer"])
        rows["stage2"].pop("worker_executable_custody")
        self.assertEqual(public_bootstrap._executable_custody_missing(rows), ["nativelink_worker"])

    def test_installed_daemon_and_observer_retire_before_the_independent_worker(self):
        from tools.v2_oracle import public_bootstrap
        from tools.v2_oracle.installed_stage_controller import InstalledStageRetirement

        for refuse in (False, True):
            with self.subTest(refuse=refuse):
                order = []
                observation = {"status": "incomplete"}

                def retire():
                    order.append("prove observer")
                    if refuse:
                        raise RuntimeError("observer exit refused")
                    return InstalledStageRetirement(20, 21, 4)

                controller = SimpleNamespace(retire=retire)

                @contextmanager
                def observer():
                    order.append("start observer")
                    try:
                        yield controller
                    finally:
                        order.append("stop observer")

                @contextmanager
                def daemon(*_args):
                    try:
                        yield SimpleNamespace(binary=(8, 9))
                    finally:
                        order.append("retire daemon")

                def start(*_args, **_kwargs):
                    order.append("start worker")
                    return object()

                with mock.patch.multiple(
                    public_bootstrap, InstalledDaemon=daemon, start_nativelink=start,
                    stop_nativelink=lambda _: order.append("stop worker"),
                ):
                    with public_bootstrap._stage_nativelink(Path("/worker"), Path("/cas"), 1, None):
                        with public_bootstrap._stage_daemon(
                            Path("/base"), Path("/slug"), (8, 9), observer(), observation,
                        ) as (_, active):
                            self.assertIs(active, controller)
                            self.assertEqual(observation["status"], "incomplete")

                self.assertEqual(order, [
                    "start worker", "start observer", "retire daemon",
                    "prove observer", "stop observer", "stop worker",
                ])
                if refuse:
                    self.assertEqual(observation, {
                        "status": "incomplete", "retirement_error": "observer exit refused",
                    })
                else:
                    self.assertEqual(observation, {
                        "status": "closed", "observer_pid": 20, "daemon_pid": 21, "client_execs": 4,
                    })

    def test_graph_capture_preserves_observer_role_refusal(self):
        from tools.v2_oracle import public_bootstrap

        error = public_bootstrap.InstalledStageObserverError(82, "client capture")
        with self.assertRaises(public_bootstrap._GraphCaptureAbort) as refused:
            public_bootstrap.graph_capture(
                mock.Mock(side_effect=error), [], [], stage="stage1", report=mock.Mock(),
                stop_on_incomplete=True,
            )
        self.assertEqual(refused.exception.kind, "custody_refused")
        self.assertEqual(refused.exception.evidence["query"]["matched_roles"], ["bazel"])

    def test_worker_executable_custody_reports_after_daemon_and_store_retire(self) -> None:
        from tools.v2_oracle import public_bootstrap
        from tools.v2_oracle_lib import nativelink, worker_exec_custody

        for status, expected in ((0, "closed"),
                                 (worker_exec_custody.MATCH_EXIT + 1, "forbidden_exec"),
                                 (worker_exec_custody.Refusal.LINEAGE, "incomplete")):
            with self.subTest(status=status):
                events = []
                store = mock.MagicMock()
                store.__enter__.return_value = "/unused/store"
                store.cleanup.side_effect = lambda: events.append("store")
                custody = mock.Mock(scratch=Path("/unused"), recovery_required=False)
                custody.stage.return_value = stage = mock.MagicMock()
                stage.__exit__.side_effect = lambda *_: events.append("stage")
                observation = {"nativelink_image_digest": "test-fixture-pin", "status": "incomplete"}

                def stop(_service):
                    events.append("worker")
                    if status:
                        raise nativelink.NativeLinkExecutableCustodyError(status)

                with (
                    mock.patch.object(public_bootstrap.tempfile, "TemporaryDirectory", return_value=store),
                    mock.patch.object(public_bootstrap, "start_nativelink") as start,
                    mock.patch.object(public_bootstrap, "stop_nativelink", side_effect=stop),
                ):
                    raised = self.assertRaises(nativelink.NativeLinkExecutableCustodyError) if status else nullcontext()
                    with raised, public_bootstrap._stage_with_native_store(
                        custody, "stage1", on_retired=lambda: events.append(observation["status"]),
                    ):
                        with public_bootstrap._stage_nativelink(
                            Path("/worker"), Path("/unused/store"), 128, observation,
                        ):
                            try:
                                self.assertEqual(events, [])
                            finally:
                                events.append("daemon")
                self.assertEqual(events, ["daemon", "worker", "stage", "store", expected])
                self.assertEqual(start.call_args.kwargs["worker_image_digest"], "test-fixture-pin")
                self.assertEqual(start.call_args.kwargs["worker_executable_pins"],
                                 public_bootstrap.WORKER_EXECUTABLE_PINS)
                if status:
                    self.assertEqual(observation["matched_roles"],
                                     ["cargo"] if expected == "forbidden_exec" else [])

    def test_bootstrap_publication_checks_rooted_paths_before_reading(self) -> None:
        from tools.v2_oracle import bootstrap_publication_manifest as manifest
        from tools.v2_oracle import public_bootstrap

        main = "opt/bin/app/slug_cli_v2/slug"
        tree = main + ".runfiles"
        image = b"\x7fELF\x02\x01\x01" + b"\x00" * 9 + b"\x02\x00\x3e\x00"
        digest = f"{hashlib.sha256(image).hexdigest()}/{len(image)}"
        rows = [
            {"path": f"bazel-out/{main}", "physical_kind": "file", "materialized_start": 0},
            {"path": f"bazel-out/{tree}", "kind": "runfiles_tree", "physical_kind": "directory"},
        ]
        received = {"path": f"bazel-out/{main}", "digest": digest}
        with tempfile.TemporaryDirectory() as temporary:
            active = Path(temporary)
            published = active / main
            runfiles = active / tree
            (runfiles / "_main").mkdir(parents=True)
            published.write_bytes(image)
            published.chmod(0o555)
            (runfiles / "_main/data").symlink_to("missing-outside")
            claims = active / public_bootstrap.CONFIGURATION_MARKERS
            claims.mkdir()
            os.mkfifo(claims / "unread-control")
            args = active, received, (rows, [digest])
            _, output = public_bootstrap.publication(*args)
            self.assertEqual(output["manifest_entries"], 8)
            for extra, message in (
                (published.with_name("undeclared"), "outside the publication inventory"),
                (runfiles / "special", "unsupported bootstrap publication entry type"),
            ):
                with self.subTest(extra=extra.name):
                    os.mkfifo(extra)
                    try:
                        with self.assertRaisesRegex(RuntimeError, message):
                            public_bootstrap.publication(*args)
                    finally:
                        extra.unlink()
            with mock.patch.object(manifest, "MAX_ENTRIES", 8):
                public_bootstrap.publication(*args)
            with mock.patch.object(manifest, "MAX_ENTRIES", 7):
                with self.assertRaisesRegex(RuntimeError, "metadata limit"):
                    public_bootstrap.publication(*args)
            with mock.patch.object(manifest, "MAX_FILE_BYTES", len(image) - 1):
                with self.assertRaisesRegex(RuntimeError, "file byte limit"):
                    public_bootstrap.publication(*args)

            with (mock.patch.object(public_bootstrap, "MAX_ELF_BYTES", len(image) - 1),
                  mock.patch.object(manifest, "_read_file") as read):
                with self.assertRaisesRegex(ValueError, "executable size exceeds its bound"):
                    public_bootstrap.publication(*args)
                read.assert_not_called()

            published.chmod(0o755)
            published.write_bytes(image + b"x")
            with mock.patch.object(manifest, "_read_file") as read:
                with self.assertRaisesRegex(ValueError, "size differs from its reviewed receipt"):
                    public_bootstrap.publication(*args)
                read.assert_not_called()
            published.write_bytes(image)
            published.chmod(0o555)

            replacement = claims / "replacement"
            replacement.write_bytes(image)
            replacement.chmod(0o555)
            real_open = os.open

            def replace_before_open(name, flags, *a, **kw):
                if name == "slug" and kw.get("dir_fd") is not None:
                    os.replace(replacement, published)
                return real_open(name, flags, *a, **kw)

            with mock.patch.object(manifest.os, "open", side_effect=replace_before_open):
                with self.assertRaisesRegex(RuntimeError, "file changed before read"):
                    public_bootstrap.publication(*args)

            generated = active / f"{main}.generated"
            (generated / "empty").mkdir(parents=True)
            first, second = generated / "a", generated / "b"
            first.write_bytes(b"first")
            second.write_bytes(b"other")
            tree_row = {
                "path": f"bazel-out/{main}.generated", "kind": "directory",
                "physical_kind": "directory", "materialized_start": 1, "materialized_count": 2,
                "directory_paths_sha256": "f2cd946e1fdc05beee81ff58e0ce5a2736dd288e4adfc90d004fdf8e6c2a09f5",
            }
            leaves = [f"{hashlib.sha256(data).hexdigest()}/{len(data)}" for data in (b"first", b"other")]
            inventory = [*rows, tree_row], [digest, *leaves]
            public_bootstrap.publication(active, received, inventory)
            # The admitted runfiles symlink remains in the positive publication.
            nested = generated / "nested"
            nested.mkdir()
            unexpected_link = nested / "unreported_link"
            unexpected_link.symlink_to("../a")
            with self.assertRaisesRegex(RuntimeError, "ordinary directory contains a symlink"):
                public_bootstrap.publication(active, received, inventory)
            unexpected_link.unlink()
            nested.rmdir()
            renamed = second.rename(generated / "c")
            with self.assertRaisesRegex(RuntimeError, "verified relative paths"):
                public_bootstrap.publication(active, received, inventory)
            renamed.rename(second)
            (generated / "empty").rmdir()
            with self.assertRaisesRegex(RuntimeError, "verified relative paths"):
                public_bootstrap.publication(active, received, inventory)
            (generated / "empty").mkdir()
            first.write_bytes(b"other")
            second.write_bytes(b"first")
            with self.assertRaisesRegex(RuntimeError, "ordered physical file digests"):
                public_bootstrap.publication(active, received, inventory)

    def test_bootstrap_receipt_requires_per_action_cache_disposition(self) -> None:
        from tools.v2_oracle import public_bootstrap

        action = f"{'a' * 64}/1"
        executable = f"{'b' * 64}/2"
        row = {
            "success": True, "command": "build", "runtime_mode": "daemon",
            "completed_boundary": "reapi_native_execution",
            "reapi_actions": 1, "direct_local_actions": 0, "ac_hits": 1, "ac_misses": 0,
            "action_digests": [action], "materialized_outputs": [executable, f"{'c' * 64}/0"],
            "bootstrap_receipt": {
                "version": 1, "planned_actions": 1, "cache_hits_by_action": [True],
                "published_outputs": [
                    {"producer": 0, "path": "bazel-out/k8-opt/bin/app/slug_cli_v2/slug",
                     "kind": "file", "physical_kind": "file",
                     "materialized_start": 0, "materialized_count": 1},
                    {"producer": 0, "path": "bazel-out/k8-opt/bin/app/slug_cli_v2/slug.runfiles",
                     "kind": "runfiles_tree", "physical_kind": "directory",
                     "materialized_start": 1, "materialized_count": 0},
                    {"producer": 0, "path": "bazel-out/k8-opt/bin/app/slug_cli_v2/slug.runfiles/MANIFEST",
                     "kind": "file", "physical_kind": "symlink",
                     "materialized_start": 1, "materialized_count": 1},
                ],
                "published_output": {
                    "owner": "@@//app/slug_cli_v2:slug", "producer": 0,
                    "path": "bazel-out/k8-opt/bin/app/slug_cli_v2/slug",
                    "kind": "file", "wire_executable": True, "digest": executable,
                },
            },
        }

        def receipt():
            stderr = json.dumps(row, separators=(",", ":")).encode()
            return subprocess.CompletedProcess([], 0, b"", stderr)

        with self.assertRaisesRegex(RuntimeError, "producer fingerprints"):
            public_bootstrap.build_receipt(receipt(), warm=True)
        row["bootstrap_receipt"]["producer_sha256"] = ["b" * 64]
        for malformed in (None, [], ["not a digest"], ["d" * 64, "e" * 64]):
            with self.subTest(omitted_or_invalid_output_commitment=malformed):
                row["bootstrap_receipt"]["producer_output_sha256"] = malformed
                with self.assertRaisesRegex(RuntimeError, "producer output commitments"):
                    public_bootstrap.build_receipt(receipt(), warm=True)
        row["bootstrap_receipt"].pop("producer_output_sha256")
        self.assertIsNone(public_bootstrap.build_receipt(receipt(), warm=True)[4])
        with self.assertRaisesRegex(RuntimeError, "producer output commitments absent"):
            public_bootstrap.build_receipt(receipt(), warm=True, require_producer_outputs=True)
        row["bootstrap_receipt"]["producer_output_incomplete"] = "unverified output"
        self.assertIsNone(public_bootstrap.build_receipt(receipt(), warm=True)[4])
        with self.assertRaisesRegex(RuntimeError, "unverified output"):
            public_bootstrap.build_receipt(receipt(), warm=True, require_producer_outputs=True)
        row["bootstrap_receipt"]["producer_output_sha256"] = ["d" * 64]
        with self.assertRaisesRegex(RuntimeError, "producer output commitments"):
            public_bootstrap.build_receipt(receipt(), warm=True)
        row["bootstrap_receipt"].pop("producer_output_incomplete")
        actions, primary, inventory, producers, outputs = public_bootstrap.build_receipt(
            receipt(), warm=True,
        )
        self.assertEqual(outputs, ["d" * 64])
        self.assertEqual(actions, [action])
        self.assertEqual((primary["digest"], len(inventory[0])), (executable, 3))
        self.assertEqual(producers, ["b" * 64])
        ordinary = {
            "producer": 0, "path": primary["path"] + ".generated",
            "kind": "directory", "physical_kind": "directory",
            "materialized_start": 2, "materialized_count": 0,
        }
        row["bootstrap_receipt"]["published_outputs"].append(ordinary)
        with self.assertRaisesRegex(RuntimeError, "ordinary directory path commitment"):
            public_bootstrap.build_receipt(receipt(), warm=True, require_producer_outputs=True)
        ordinary["directory_paths_sha256"] = "invalid"
        with self.assertRaisesRegex(RuntimeError, "ordinary directory path commitment"):
            public_bootstrap.build_receipt(receipt(), warm=True)
        ordinary["directory_paths_sha256"] = "5e62c966f60aad0660bda2fb47cab00836e25652d70df560ca53b933fd7b49c1"
        public_bootstrap.build_receipt(receipt(), warm=True, require_producer_outputs=True)
        row["bootstrap_receipt"]["published_outputs"].pop()

        warm = public_bootstrap.build_receipt(receipt(), warm=True, require_producer_outputs=True)
        row.update(ac_hits=0, ac_misses=1)
        row["bootstrap_receipt"]["cache_hits_by_action"] = [False]
        cold = public_bootstrap.build_receipt(receipt(), warm=False, require_producer_outputs=True)
        self.assertEqual(cold, warm)
        with self.assertRaisesRegex(RuntimeError, "cache disposition"):
            public_bootstrap.build_receipt(receipt(), warm=True, require_producer_outputs=True)
        row.update(ac_hits=1, ac_misses=0)
        row["bootstrap_receipt"]["cache_hits_by_action"] = [True]
        with self.assertRaisesRegex(RuntimeError, "cache disposition"):
            public_bootstrap.build_receipt(receipt(), warm=False, require_producer_outputs=True)

        for key, malformed in (("reapi_actions", True), ("direct_local_actions", False),
                               ("ac_hits", 1.0), ("ac_misses", 0.0)):
            with self.subTest(key=key, value=malformed):
                previous = row[key]
                row[key] = malformed
                with self.assertRaisesRegex(RuntimeError, "cache disposition"):
                    public_bootstrap.build_receipt(receipt(), warm=True, require_producer_outputs=True)
                row[key] = previous
        row["bootstrap_receipt"]["version"] = True
        with self.assertRaisesRegex(RuntimeError, "cache disposition"):
            public_bootstrap.build_receipt(receipt(), warm=True, require_producer_outputs=True)
        row["bootstrap_receipt"]["version"] = 1
        row["bootstrap_receipt"]["incomplete"] = False
        with self.assertRaisesRegex(RuntimeError, "incomplete bootstrap receipt"):
            public_bootstrap.build_receipt(receipt(), warm=True, require_producer_outputs=True)
        del row["bootstrap_receipt"]["incomplete"]
        result = receipt()
        duplicate = result.stderr.replace(b'"direct_local_actions":0',
                                          b'"direct_local_actions":1,"direct_local_actions":0')
        with self.assertRaisesRegex(ValueError, "duplicate public Build receipt field"):
            public_bootstrap.build_receipt(
                subprocess.CompletedProcess([], 0, b"", duplicate),
                warm=True, require_producer_outputs=True,
            )

        # Use the same public Stage 1 acceptance path for each corrupt lane.
        # A nonempty Action Cache appears only after the mocked Build returns.
        for fault in ("direct_local", "cold_hits", "foreign_action"):
            with self.subTest(fault=fault), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                digests = root / "ac/content/d2"
                digests.mkdir(parents=True)
                digests.with_name("s2").mkdir()
                image = (7, 9)
                binary = Path(sys.executable)
                daemon = SimpleNamespace(binary=image, sample=lambda: 1)
                custody = SimpleNamespace(scratch=root, checkout=root)
                options = SimpleNamespace(
                    profile=root, repo_env=["PATH=/usr/bin"], stage0=binary,
                    stage0_digest="actor", nativelink=binary, cas_retention_bytes=1,
                    disk_growth_bytes=1 << 30, timeout=1, report=mock.Mock(),
                )
                cold = dict(row, direct_local_actions=int(fault == "direct_local"))
                cold["bootstrap_receipt"] = dict(row["bootstrap_receipt"])
                if fault != "cold_hits":
                    cold.update(ac_hits=0, ac_misses=1)
                    cold["bootstrap_receipt"]["cache_hits_by_action"] = [False]

                def build(*_args, **_kwargs):
                    key = "b" * 64 if fault == "foreign_action" else "a" * 64
                    (digests / f"{key}-1-0").write_bytes(b"worker record")
                    wire = json.dumps(cold, separators=(",", ":")).encode()
                    return subprocess.CompletedProcess([], 0, b"", wire)

                with mock.patch.multiple(
                    public_bootstrap,
                    profile_flags=mock.Mock(return_value=([], "profile", "worker")),
                    verified_elf=mock.Mock(return_value=(image, 0o555)),
                    _stage_with_native_store=mock.Mock(return_value=nullcontext((root, root))),
                    start_nativelink=mock.Mock(return_value=SimpleNamespace(root=root, endpoint="local")),
                    stop_nativelink=mock.Mock(),
                    InstalledDaemon=mock.Mock(return_value=nullcontext(daemon)),
                    capture=mock.Mock(side_effect=build),
                    publication=mock.Mock(return_value=((root / "unused", image), {})),
                    graph_capture=mock.Mock(),
                    _cache_records=mock.Mock(wraps=public_bootstrap._cache_records),
                ):
                    expected = "unreported" if fault == "foreign_action" else "cache disposition"
                    with self.assertRaisesRegex(RuntimeError, expected):
                        public_bootstrap.run_stages(custody, options)
                    checks = [call.args[1] for call in public_bootstrap._cache_records.call_args_list]
                    self.assertEqual(checks, [[], [action]] if fault == "foreign_action" else [[]])
                    self.assertEqual(public_bootstrap.publication.call_count, int(fault == "foreign_action"))
                    public_bootstrap.graph_capture.assert_not_called()
                    public_bootstrap.capture.assert_called_once()
                    public_bootstrap.stop_nativelink.assert_called_once()

        row["bootstrap_receipt"]["producer_sha256"] = [None]
        with self.assertRaisesRegex(RuntimeError, "producer fingerprints"):
            public_bootstrap.build_receipt(receipt(), warm=True)
        row["bootstrap_receipt"]["producer_sha256"] = ["b" * 64]
        row["bootstrap_receipt"]["cache_hits_by_action"] = [False]
        with self.assertRaisesRegex(RuntimeError, "cache disposition"):
            public_bootstrap.build_receipt(receipt(), warm=True)
        row["bootstrap_receipt"]["cache_hits_by_action"] = [True]
        row["bootstrap_receipt"]["published_outputs"][1]["materialized_start"] = 0
        events = []
        with self.assertRaisesRegex(RuntimeError, "digest range"):
            public_bootstrap.build_receipt(
                receipt(), warm=True, stage="stage2", seconds=2,
                report=lambda phase, **fields: events.append((phase, fields)),
            )
        self.assertEqual(events, [("public_bootstrap_build_execution", {
            "stage": "stage2", "warm": True, "seconds": 2, "reapi_actions": 1,
            "direct_local_actions": 0, "ac_hits": 1, "ac_misses": 0, "materialized_count": 2,
        })])


class WorkflowHelpersTest(unittest.TestCase):
    def setUp(self) -> None:
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)

    def check_plan(self, canonical: str, manifest: str) -> int:
        plan = self.root / "plan.md"
        current = self.root / "current.md"
        plan.write_text(canonical, encoding="utf-8")
        current.write_text(manifest, encoding="utf-8")
        return plan_status.main(["--canonical", str(plan), "--manifest", str(current)])

    def test_matching_packets_ignore_historical_mentions(self) -> None:
        self.assertEqual(0, self.check_plan("Packet: WP-current-r1\nOld WP-other\n",
                                            "Packet: WP-current-r1\nStatus: ready\n"))

    def test_different_packets_fail(self) -> None:
        self.assertEqual(1, self.check_plan("Packet: WP-first\n", "Packet: WP-second\n"))

    def test_missing_duplicate_and_malformed_markers_fail_in_either_document(self) -> None:
        valid = "Packet: WP-first\n"
        for invalid in ("WP-first\n", valid * 2, "Packet: `WP-first`\n"):
            for canonical, manifest in ((invalid, valid), (valid, invalid)):
                with self.subTest(canonical=canonical, manifest=manifest):
                    self.assertEqual(1, self.check_plan(canonical, manifest))

    def harness(self, listed: str, ignored: str = "", exit_code: int = 0) -> Path:
        path = self.root / "harness"
        path.write_text(
            f"#!{sys.executable}\n"
            "import sys\n"
            f"with open({str(self.root / 'calls')!r}, 'a') as log:\n"
            "    log.write(repr(sys.argv[1:]) + '\\n')\n"
            "assert sys.argv[1:] in (['--list'], ['--list', '--ignored'])\n"
            f"print({ignored!r} if '--ignored' in sys.argv else {listed!r})\n"
            f"sys.exit({exit_code})\n", encoding="utf-8")
        path.chmod(0o755)
        return path

    def test_exact_selection_only_lists_tests(self) -> None:
        harness = self.harness("owner::one: test\nowner::two: test\n2 tests, 0 benchmarks")
        self.assertEqual(0, preflight.main([str(harness), "--exact", "owner::one",
                                             "--exact", "owner::two"]))
        self.assertEqual("['--list']\n['--list', '--ignored']\n",
                         (self.root / "calls").read_text())

    def test_missing_ambiguous_ignored_and_benchmark_names_fail(self) -> None:
        for listed, ignored in (("owner::other: test", ""),
                                ("owner::one: test\nowner::one: test", ""),
                                ("owner::one: test", "owner::one: test"),
                                ("owner::one: benchmark", "")):
            with self.subTest(listed=listed, ignored=ignored):
                harness = self.harness(listed, ignored)
                self.assertEqual(1, preflight.main([str(harness), "--exact", "owner::one"]))

    def test_duplicate_selection_fails_before_listing(self) -> None:
        harness = self.harness("owner::one: test")
        self.assertEqual(1, preflight.main([str(harness), "--exact", "owner::one", "owner::one"]))
        self.assertFalse((self.root / "calls").exists())

    def test_listing_failure_is_not_success(self) -> None:
        harness = self.harness("owner::one: test", exit_code=1)
        self.assertEqual(1, preflight.main([str(harness), "--exact", "owner::one"]))

    def test_timeout_fails_without_executing_tests(self) -> None:
        harness = self.harness("owner::one: test")
        with mock.patch.object(preflight.subprocess, "run",
                               side_effect=subprocess.TimeoutExpired("harness", 10)):
            self.assertEqual(1, preflight.main([str(harness), "--exact", "owner::one"]))
        self.assertFalse((self.root / "calls").exists())

    def scoped(self, source: str, *options: str) -> subprocess.CompletedProcess[bytes]:
        command = [sys.executable, "-B", "-m", "tools.v2_oracle.scoped_run",
                   "--scratch-dir", str(self.root), "--timeout", "1", *options,
                   "--", sys.executable, "-B", "-c", source]
        return subprocess.run(command, cwd=ROOT, capture_output=True, timeout=5)

    def active_scratch(self, parent: Path) -> Path:
        reservation, = parent.glob(".sv2-*.active")
        scratch = Path(reservation.read_text().rstrip("\n"))
        self.assertEqual({reservation, scratch}, set(parent.iterdir()))
        self.assertTrue(scratch.is_dir())
        return scratch

    def test_scoped_run_routes_temp_and_cleans_up_on_exit(self) -> None:
        result = self.scoped(
            "import os, tempfile; from pathlib import Path; "
            "assert tempfile.gettempdir() == os.environ['TEST_TMPDIR']; "
            "Path(tempfile.gettempdir(), 'data').mkdir(); print('ran'); raise SystemExit(7)"
        )
        self.assertEqual(7, result.returncode, result.stderr)
        self.assertEqual(b"ran\n", result.stdout)
        self.assertEqual([], list(self.root.iterdir()))

    def test_scoped_run_removes_protected_work_directories(self) -> None:
        result = self.scoped(
            "import tempfile; from pathlib import Path; "
            "work = Path(tempfile.gettempdir(), 'build-work', 'work'); "
            "work.mkdir(parents=True); (work / 'data').touch(); work.chmod(0)"
        )
        self.assertEqual(0, result.returncode, result.stderr)
        self.assertEqual([], list(self.root.iterdir()))

    def test_scoped_run_rejects_a_second_batch_on_another_parent(self) -> None:
        other = self.root / "other"
        other.mkdir()
        with scratch_directory(self.root) as first:
            result = self.scoped("print('should not run')", "--scratch-dir", str(other))
            self.assertEqual(1, result.returncode)
            self.assertEqual(b"", result.stdout)
            self.assertIn(b"already using this checkout", result.stderr)
            self.assertEqual([], list(other.iterdir()))
            self.assertTrue(first.is_dir())
        self.assertFalse(first.exists())

    def test_scoped_run_reports_an_interrupted_slot_before_creating_another(self) -> None:
        interrupted = subprocess.run(
            [sys.executable, "-B", "-c", "import os, sys; from pathlib import Path\n"
             "from tools.v2_oracle.scoped_run import scratch_directory\n"
             "with scratch_directory(Path(sys.argv[1])) as scratch:\n"
             "    (scratch / 'evidence').touch()\n"
             "    os._exit(23)", str(self.root)], cwd=ROOT, timeout=5,
        )
        self.assertEqual(23, interrupted.returncode)
        reservation, = self.root.glob(".sv2-*.active")
        scratch = self.active_scratch(self.root)
        result = self.scoped("print('should not run')")
        self.assertEqual(1, result.returncode)
        self.assertEqual(b"", result.stdout)
        self.assertIn(os.fsencode(reservation), result.stderr)
        self.assertEqual(scratch, self.active_scratch(self.root))
        self.assertTrue((scratch / "evidence").is_file())

    def test_scoped_run_refuses_abandoned_scratch_without_a_reservation(self) -> None:
        with scratch_directory(self.root) as abandoned:
            pass
        abandoned.mkdir()
        (abandoned / "evidence").touch()

        result = self.scoped("print('should not run')")
        self.assertEqual(1, result.returncode)
        self.assertEqual(b"", result.stdout)
        self.assertIn(os.fsencode(abandoned), result.stderr)
        self.assertEqual([abandoned], list(self.root.iterdir()))
        self.assertTrue((abandoned / "evidence").is_file())

    def test_scoped_run_cleans_up_on_timeout_overflow_and_signal(self) -> None:
        for source, code, stdout_bytes, diagnostic in (
            ("import time; time.sleep(30)", 1, 0, b"timed out"),
            ("print('x' * 32768, flush=True)", 1, 16384, b"exceeded 16384 bytes"),
            ("import os, signal, time; os.kill(os.getppid(), signal.SIGTERM); time.sleep(30)",
             143, 0, b""),
        ):
            with self.subTest(source=source):
                result = self.scoped(source)
                self.assertEqual(code, result.returncode, result.stderr)
                self.assertEqual(stdout_bytes, len(result.stdout))
                self.assertIn(diagnostic, result.stderr)
                self.assertEqual([], list(self.root.iterdir()))

    @unittest.skipUnless(sys.platform == "linux", "descendant supervision uses Linux subreaping")
    def test_scoped_run_reaps_detached_children_before_removing_scratch(self) -> None:
        launch = (
            "import os, subprocess, sys, time; "
            "child = subprocess.Popen([sys.executable, '-B', '-c', 'import time; time.sleep(8)'], "
            "cwd=os.environ['TMPDIR'], env={}, start_new_session=True, "
            "stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); "
            "print(child.pid, flush=True); "
        )
        for end, expected in (("raise SystemExit(7)", 7), ("time.sleep(8)", 1)):
            with self.subTest(end=end):
                result = self.scoped(launch + end)
                self.assertEqual(expected, result.returncode, result.stderr)
                self.assertFalse(Path(f"/proc/{int(result.stdout)}").exists())
                self.assertEqual([], list(self.root.iterdir()))

    @unittest.skipUnless(sys.platform == "linux" and sys.version_info >= (3, 12), "Linux custody")
    def test_bootstrap_output_restore_waits_for_child_and_preserves_original(self) -> None:
        from tools.v2_oracle import output_custody

        checkout = self.root / "checkout"
        checkout.mkdir()
        output = checkout / "bazel-out"
        rename = output_custody._rename
        for kind in ("absent", "directory", "dangling-link"):
            with self.subTest(kind=kind):
                if kind == "directory":
                    output.mkdir()
                    (output / "original").write_bytes(b"keep")
                elif kind == "dangling-link":
                    output.symlink_to("nonexistent")
                original = None if kind == "absent" else output.lstat().st_ino
                child = None

                def check_reaped(*args):
                    if child is not None:
                        self.assertFalse(Path(f"/proc/{child.pid}").exists())
                    return rename(*args)

                with output_custody.checkout_output_scratch(checkout, self.root) as custody:
                    scratch = custody.scratch
                    with mock.patch.object(output_custody, "_rename", side_effect=check_reaped):
                        with self.assertRaisesRegex(ValueError, "stage refused"):
                            with custody.stage("stage1") as active:
                                (active / "built").write_bytes(b"stage")
                                child = subprocess.Popen(
                                    [sys.executable, "-B", "-c", "import time; time.sleep(20)"],
                                    start_new_session=True, stdout=subprocess.DEVNULL,
                                    stderr=subprocess.DEVNULL,
                                )
                                raise ValueError("stage refused")
                    self.assertIsNotNone(child.poll())
                    self.assertFalse((scratch / output_custody.JOURNAL).exists())
                    self.assertEqual((scratch / "stage1-outputs/built").read_bytes(), b"stage")
                self.assertFalse(scratch.exists())
                if kind == "absent":
                    self.assertFalse(os.path.lexists(output))
                elif kind == "directory":
                    self.assertEqual(output.lstat().st_ino, original)
                    self.assertEqual((output / "original").read_bytes(), b"keep")
                    (output / "original").unlink()
                    output.rmdir()
                else:
                    self.assertEqual(output.lstat().st_ino, original)
                    self.assertEqual(os.readlink(output), "nonexistent")
                    output.unlink()

    @unittest.skipUnless(sys.platform == "linux" and sys.version_info >= (3, 12), "Linux custody")
    def test_bootstrap_failed_output_restore_retains_parked_original(self) -> None:
        from tools.v2_oracle import output_custody

        checkout = self.root / "checkout"
        checkout.mkdir()
        output = checkout / "bazel-out"
        output.mkdir()
        inode = output.lstat().st_ino
        (output / "original").write_bytes(b"keep")
        rename = output_custody._rename

        def fail_restore(src_fd, src, dst_fd, dst, flags):
            if src == "bazel-out":
                raise OSError("injected restore failure")
            return rename(src_fd, src, dst_fd, dst, flags)

        with self.assertRaisesRegex(RuntimeError, "custody requires recovery"):
            with output_custody.checkout_output_scratch(checkout, self.root) as custody:
                scratch = custody.scratch
                with mock.patch.object(output_custody, "_rename", side_effect=fail_restore):
                    with custody.stage("stage1") as active:
                        (active / "built").write_bytes(b"stage")
        parked = scratch / "stage1-outputs"
        self.assertEqual(parked.lstat().st_ino, inode)
        self.assertEqual((parked / "original").read_bytes(), b"keep")
        journal = (scratch / output_custody.JOURNAL).read_bytes()
        self.assertLessEqual(len(journal), 1024)
        record = json.loads(journal)
        self.assertEqual(record["exchange_slot"], parked.name)
        self.assertEqual(record["original"][1], inode)
        self.assertEqual(len(list(self.root.glob(".sv2-*.active"))), 1)

    @unittest.skipUnless(sys.platform == "linux" and sys.version_info >= (3, 12), "Linux custody")
    def test_bootstrap_stages_use_distinct_physical_output_roots(self) -> None:
        from tools.v2_oracle import output_custody

        checkout = self.root / "checkout"
        checkout.mkdir()
        output = checkout / "bazel-out"
        output.mkdir()
        (output / "user").write_bytes(b"keep")
        original = output.stat().st_ino
        with output_custody.checkout_output_scratch(checkout, self.root) as custody:
            with custody.stage("stage1") as active:
                self.assertEqual(active, output)
                first = active.stat().st_ino
                (active / "built").write_bytes(b"stage1")
            self.assertEqual(output.stat().st_ino, original)
            parked = custody.scratch / "stage1-outputs"
            with custody.stage("stage2") as active:
                self.assertEqual(active, output)
                second = active.stat().st_ino
                self.assertEqual(len({original, first, second}), 3)
                self.assertFalse((active / "built").exists())
                self.assertEqual(parked.stat().st_ino, first)
                self.assertEqual((parked / "built").read_bytes(), b"stage1")
            self.assertEqual((custody.scratch / "stage2-outputs").stat().st_ino, second)
        self.assertEqual(output.stat().st_ino, original)
        self.assertEqual((output / "user").read_bytes(), b"keep")

    def test_scoped_run_rejects_checkout_and_insufficient_space_before_launch(self) -> None:
        for options, diagnostic in (
            (("--scratch-dir", str(ROOT)), b"outside the checkout"),
            (("--min-free-bytes", str(1 << 63)), b"bytes free"),
        ):
            result = self.scoped("print('should not run')", *options)
            self.assertEqual(1, result.returncode)
            self.assertEqual(b"", result.stdout)
            self.assertIn(diagnostic, result.stderr)
            self.assertEqual([], list(self.root.iterdir()))

    def test_scoped_run_retires_scratch_after_disk_growth(self) -> None:
        write = (
            "import os, time; from pathlib import Path; "
            "with_output = Path(os.environ['TMPDIR'], 'large').open('wb'); "
            "with_output.write(os.urandom(4 << 20)); with_output.flush(); "
            "os.fsync(with_output.fileno()); with_output.close(); "
        )
        for tail in ("", "os.close(1); os.close(2); time.sleep(30)"):
            with self.subTest(tail=tail):
                result = self.scoped(write + tail, "--max-disk-growth-bytes", str(1 << 20))
                self.assertEqual(1, result.returncode, result.stderr)
                self.assertIn(b"1048576-byte growth budget", result.stderr)
                self.assertEqual([], list(self.root.iterdir()))

    def test_oracle_run_retires_bazel_and_disposes_of_default_artifacts(self) -> None:
        binary = self.root / "bazel"
        events = self.root / "events"
        binary.write_text(
            f"#!{sys.executable}\n"
            "import os\n"
            "import sys\n"
            "from pathlib import Path\n"
            "base = Path(sys.argv[1].split('=', 1)[1])\n"
            "marker = base / 'server' / 'server.pid.txt'\n"
            "command = sys.argv[-1]\n"
            "if command == 'shutdown':\n"
            "    assert marker.is_file()\n"
            "    marker.unlink()\n"
            "else:\n"
            "    marker.parent.mkdir()\n"
            "    marker.touch()\n"
            "    print('Build label: ' + os.environ['MOCK_BAZEL_VERSION'])\n"
            f"with Path({str(events)!r}).open('a') as log:\n"
            "    print(command, file=log)\n",
            encoding="utf-8",
        )
        binary.chmod(0o700)
        parent = self.root / "scratch"
        parent.mkdir()
        env = {**os.environ, "TMPDIR": str(parent)}
        env.pop("SLUG_V2_ORACLE_ROOT", None)
        command = [
            sys.executable, "-B", "-m", "tools.v2_oracle", "run",
            "--fixture", "version-bazel9", "--tool", "bazel", "--bazel", str(binary),
        ]
        for version, code, status in (("9.2.0", 0, "ok"), ("8.0.0", 1, "failed")):
            result = subprocess.run(
                command, cwd=ROOT, env={**env, "MOCK_BAZEL_VERSION": version},
                capture_output=True, timeout=5,
            )
            self.assertEqual(code, result.returncode, result.stderr)
            self.assertEqual(
                [{"tool": "bazel", "status": status}], json.loads(result.stdout)["results"]
            )
            self.assertEqual([], list(parent.iterdir()))
        retained = self.root / "retained"
        result = subprocess.run(
            [*command, "--run-root", str(retained)], cwd=ROOT,
            env={**env, "MOCK_BAZEL_VERSION": "8.0.0"}, capture_output=True, timeout=5,
        )
        self.assertEqual(1, result.returncode, result.stderr)
        artifact = Path(json.loads(result.stdout)["results"][0]["artifact"])
        self.assertTrue(artifact.is_relative_to(retained))
        self.assertTrue((artifact / "failures.txt").is_file())
        self.assertEqual(["version", "shutdown"] * 3, events.read_text().splitlines())

    def test_startup_lanes_share_a_scope_and_retire_before_the_next_pair(self) -> None:
        from tools.v2_oracle import startup_compare

        scratch_parent = self.root / "scratch"
        scratch_parent.mkdir()
        binary = self.root / "slug"
        binary.write_text(
            "#!/bin/sh\nset -eu\n"
            "test \"$TMPDIR\" = \"$TEST_TMPDIR\"\n"
            "test \"$TMPDIR/w\" = \"$PWD\"\n"
            "test \"$TMPDIR/h\" = \"$HOME\"\n"
            "printf '%s\\n' '//:probe'\n",
            encoding="utf-8",
        )
        binary.chmod(0o755)
        java = self.root / "embedded_tools" / "jdk" / "bin" / "java"
        java.parent.mkdir(parents=True)
        java.touch()
        argv = ["startup_compare", "--scratch-dir", str(scratch_parent), "--registry", str(self.root),
                "--bazel-install-base", str(self.root)]
        for tool in ("slug", "bazel", "zabel"):
            argv.extend((f"--{tool}", str(binary)))
        pair = startup_compare._pair

        def checked_pair(tool, options, scratch):
            self.assertEqual(scratch, self.active_scratch(scratch_parent))
            self.assertEqual([], list(scratch.iterdir()))
            if tool in ("bazel", "slug-daemon"):
                return (1, 1, (1, 1))
            result = pair(tool, options, scratch)
            self.assertEqual([], list(scratch.iterdir()))
            return result

        with (
            mock.patch.object(sys, "argv", argv),
            mock.patch.object(startup_compare, "ROUNDS", 1),
            mock.patch.object(startup_compare, "_pair", side_effect=checked_pair) as run,
            redirect_stdout(StringIO()),
        ):
            self.assertEqual(0, startup_compare.main())
            self.assertEqual(8, run.call_count)
        self.assertEqual([], list(scratch_parent.iterdir()))

    @unittest.skipUnless(sys.platform == "linux", "Bazel daemon reaping uses Linux pidfds")
    def test_bazel_launcher_can_wait_for_its_daemon_under_scratch_supervision(self) -> None:
        from tools.v2_oracle import startup_compare
        from tools.v2_oracle.scoped_run import supervised_children

        base = self.root / "o"
        server = base / "server"
        server.mkdir(parents=True)
        wait_for_daemon = (
            "import os, pathlib, signal, sys, time\n"
            "pid = int(sys.argv[1])\n"
            "assert sys.argv[2] == 'shutdown'\n"
            "os.kill(pid, signal.SIGTERM)\n"
            "deadline = time.monotonic() + 2\n"
            "while pathlib.Path(f'/proc/{pid}').exists():\n"
            "    assert time.monotonic() < deadline, 'daemon still present'\n"
            "    time.sleep(0.01)\n"
        )
        with (
            supervised_children(),
            subprocess.Popen([sys.executable, "-B", "-c", "import time; time.sleep(10)"]) as daemon,
            subprocess.Popen([sys.executable, "-B", "-c", "raise SystemExit(7)"]) as unrelated,
        ):
            (server / "server.pid.txt").write_text(str(daemon.pid))
            marker = server / "server.starttime"
            start_time = startup_compare._process_start_time(daemon.pid)
            command = [sys.executable, "-B", "-c", wait_for_daemon, str(daemon.pid)]
            marker.write_text(str(start_time + 1))
            with self.assertRaisesRegex(RuntimeError, "PID no longer matches"):
                startup_compare._shutdown_bazel(command, self.root, dict(os.environ), base)
            marker.write_text(str(start_time))
            startup_compare._shutdown_bazel(command, self.root, dict(os.environ), base)
            self.assertFalse(Path(f"/proc/{daemon.pid}").exists())
            self.assertEqual(7, unrelated.wait(timeout=2))

    def test_retained_build_checks_reference_bytes_before_running_the_output(self) -> None:
        from tools.v2_oracle import rust_build_compare

        output = self.root / "bazel-out" / "configuration" / "bin" / "pkg" / "probe"
        output.parent.mkdir(parents=True)
        output.write_bytes(b"current Bazel executable")
        output.chmod(0o700)
        result = subprocess.CompletedProcess([], 0, b"rules_rust 0.73\n", b"")
        with mock.patch.object(rust_build_compare, "_successful", return_value=result) as run:
            reference = rust_build_compare._verify_output(self.root, {}, None)
            self.assertEqual(reference, rust_build_compare._verify_output(self.root, {}, reference))
            output.write_bytes(b"different executable")
            with self.assertRaisesRegex(RuntimeError, "differs from the reference"):
                rust_build_compare._verify_output(self.root, {}, reference)
            self.assertEqual(2, run.call_count)

    def test_rust_comparison_retires_daemon_before_removing_failed_run(self) -> None:
        from tools.v2_oracle import installed_daemon_witness, rust_toolchain_compare

        scratch_parent = self.root / "scratch"
        scratch_parent.mkdir()
        argv = ["rust_toolchain_compare", "--slug", sys.executable,
                "--cache-root", str(self.root), "--scratch-dir", str(scratch_parent),
                "--variant", "pinned-sha"]

        def run_lane(directory, _inputs, _cases, _startup, _timeout, env, _sample=None):
            scope = directory.parent
            self.assertEqual(scope, self.active_scratch(scratch_parent))
            self.assertEqual(str(scope), env["TMPDIR"])
            self.assertEqual(str(scope), env["TEST_TMPDIR"])
            if directory.name == "daemon":
                raise RuntimeError("CrateInfo mismatch")

        def retire_daemon(*_exc):
            self.active_scratch(scratch_parent)
            return False

        with (
            mock.patch.object(sys, "argv", argv),
            mock.patch.object(rust_toolchain_compare.rust_toolchain_fixture, "assemble") as assemble,
            mock.patch.object(rust_toolchain_compare, "_run_lane", side_effect=run_lane) as run,
            mock.patch.object(installed_daemon_witness, "InstalledDaemon") as daemon,
            redirect_stderr(StringIO()) as diagnostics,
        ):
            daemon.return_value.__exit__.side_effect = retire_daemon
            self.assertEqual(1, rust_toolchain_compare.main())
            self.assertEqual(2, run.call_count)
            self.assertEqual("pinned-sha", assemble.call_args.kwargs["variant"])
            daemon.return_value.__exit__.assert_called_once()
        self.assertIn("CrateInfo mismatch", diagnostics.getvalue())
        self.assertEqual([], list(scratch_parent.iterdir()))

    def test_retained_build_comparison_removes_each_lane_and_failed_run(self) -> None:
        from contextlib import nullcontext
        from types import SimpleNamespace

        from tools.v2_oracle import rust_build_compare

        options = SimpleNamespace(
            bazel=None,
            baseline_slug=self.root / "baseline",
            slug=self.root / "candidate",
            nativelink=self.root / "nativelink",
            cache_root=self.root,
            scratch_dir=self.root,
            min_free_bytes=0,
        )
        lanes = []

        def lane(tool, path, *_args):
            self.assertTrue(path.is_dir())
            self.assertEqual(path.parent, self.active_scratch(self.root))
            self.assertEqual([path], list(path.parent.iterdir()))
            self.assertTrue(all(not previous.exists() for _, previous in lanes))
            lanes.append((tool, path))
            (path / "output").touch()
            return {"ns": [100, 100] if tool == "baseline_slug" else [125, 150]}

        with (
            mock.patch.object(rust_build_compare, "_sha256",
                              return_value=rust_build_compare.NATIVELINK_SHA256),
            mock.patch.object(rust_build_compare.rust_toolchain_fixture, "assemble",
                              return_value={"variant_inventory_sha256": "fixture"}),
            mock.patch.object(rust_build_compare, "offline_mirror", return_value=nullcontext(None)),
            mock.patch.object(rust_build_compare, "_run_lane", side_effect=lane) as run,
        ):
            result = rust_build_compare._compare(options)
            self.assertEqual(["baseline_slug", "slug", "slug", "baseline_slug"],
                             [tool for tool, _ in lanes])
            self.assertEqual([[1.25, 1.5], [1.25, 1.5]], result["ratios"])
            self.assertEqual([], list(self.root.iterdir()))
            run.side_effect = RuntimeError("invalid cache accounting")
            with self.assertRaisesRegex(RuntimeError, "invalid cache accounting"):
                rust_build_compare._compare(options)
            self.assertEqual([], list(self.root.iterdir()))

    def test_retained_build_rejects_same_process_reexecution_on_repeat(self) -> None:
        from tools.v2_oracle.rust_build_compare import _verify_evidence

        digest = "a" * 64 + "/1"
        actions = [f"{char * 64}/1" for char in "abcd"]
        first = {
            "success": True, "runtime_mode": "daemon", "completed_boundary": "reapi_native_execution",
            "reapi_actions": 4, "direct_local_actions": 0, "ac_misses": 4, "ac_hits": 0,
            "action_digests": actions, "materialized_outputs": [digest] * 4,
            "uploaded_digests": [digest],
        }
        hit = {**first, "ac_hits": 4, "ac_misses": 0, "uploaded_digests": []}
        _verify_evidence([first, hit])
        with self.assertRaisesRegex(RuntimeError, "cache accounting"):
            _verify_evidence([first, {**hit, "ac_hits": 3, "ac_misses": 1}])
        with self.assertRaisesRegex(RuntimeError, "none on repeat"):
            _verify_evidence([first, {**hit, "uploaded_digests": [digest]}])
        with self.assertRaisesRegex(RuntimeError, "action_digests"):
            _verify_evidence([first, {**hit, "action_digests": ["b" * 64 + "/1"] * 4}])


if __name__ == "__main__":
    unittest.main()
