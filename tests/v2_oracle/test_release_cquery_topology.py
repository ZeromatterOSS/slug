from __future__ import annotations

import json
from pathlib import Path
import re
import unittest

from tools.v2_oracle import release_cquery_topology as topology
from tools.v2_oracle.typed_graph_capture import slug_cquery_no_config_witness


class ReleaseCqueryTopologyTest(unittest.TestCase):
    def setUp(self):
        # Use the pinned delegation graph's exact topology. These synthetic
        # full tokens exercise the comparator, not action-incidence capture.
        expected = (Path(__file__).parent / "fixtures" / "cquery-delegation-topology"
                    / "expected" / "oracle.json")
        sample = next(row for row in json.loads(expected.read_bytes())["commands"]
                      if row["name"] == "full_deps_graph_noimplicit")
        self.bazel = sample["stdout"].encode()
        prefixes = sorted(set(re.findall(rb" \(([0-9a-f]{7})\)", self.bazel)))
        self.assertEqual(len(prefixes), 2)
        self.catalog = [prefix + b"0" * 57 for prefix in prefixes]
        full_by_prefix = {token[:7]: token for token in self.catalog}
        self.selected = {
            (label, full_by_prefix.get(token, token))
            for label, token in re.findall(rb'^  "([^"]+) \(([0-9a-f]{7}|null)\)"$', self.bazel, re.M)
        }
        self.pairs = [(full, b"slugcfg-v2:" + digit * 64)
                      for full, digit in zip(self.catalog, (b"1", b"2"), strict=True)]
        self.slug = self.bazel
        for full, slug in self.pairs:
            self.slug = self.slug.replace(b" (" + full[:7] + b")", b" (" + slug + b")")
        match = re.search(rb'^  "//:ordinary \((slugcfg-v2:[0-9a-f]{64})\)"$', self.slug, re.M)
        self.assertIsNotNone(match)
        self.ordinary = match.group(1)

    def compare(self, *, bazel=None, slug=None, catalog=None, pairs=None, selected=None,
                no_config_pair=None):
        return topology.compare_release_cquery_topology(
            self.bazel if bazel is None else bazel,
            self.slug if slug is None else slug,
            bazel_configurations=self.catalog if catalog is None else catalog,
            bazel_selected_nodes=self.selected if selected is None else selected,
            action_configuration_pairs=self.pairs if pairs is None else pairs,
            no_config_pair=no_config_pair,
            root=b"//:root",
        )

    def test_bazel_no_config_witness_checks_native_classes_and_structural_options(self):
        token = "0" * 64
        fragments = [
            {"name": topology._BAZEL_CORE_OPTIONS, "options": [
                {"name": "compilation_mode", "value": "fastbuild"},
                {"name": "experimental_exec_config", "value": topology._BAZEL_DEFAULT_EXEC_TRANSITION},
            ]},
            {"name": "user-defined"},
        ]
        configuration = dict(id=1, checksum=token, mnemonic="fastbuild-noconfig",
                             fragmentOptions=fragments)
        results = [
            {"configurationId": 1, "configuration": {"checksum": token},
             "target": {"type": "RULE", "rule": {
                 "name": label, "ruleClass": kind, "ruleClassKey": kind,
             }}}
            for label, kind in topology.BAZEL_NO_CONFIG_RULES.items()
        ]

        def witness():
            return topology.bazel_no_config_witness(
                json.dumps(dict(configurations=[configuration], results=results)).encode()
            )

        self.assertEqual(witness(), (token.encode(), {
            (label.encode(), token.encode()) for label in topology.BAZEL_NO_CONFIG_RULES
        }))
        original = results[0]["target"]["rule"]["ruleClassKey"]
        results[0]["target"]["rule"]["ruleClassKey"] = "@@foreign//:defs.bzl%" + original
        with self.assertRaisesRegex(ValueError, "native witness rule"):
            witness()
        results[0]["target"]["rule"]["ruleClassKey"] = original
        fragments[1]["options"] = [{"name": "--define:fake", "value": "1"}]
        with self.assertRaisesRegex(ValueError, "no user options"):
            witness()
        del fragments[1]["options"]
        fragments[0]["options"][1]["value"] = "@@foreign//:defs.bzl%exec"
        with self.assertRaisesRegex(ValueError, "CoreOptions differ"):
            witness()
        fragments[0]["options"][1]["value"] = topology._BAZEL_DEFAULT_EXEC_TRANSITION
        results[0]["configuration"]["checksum"] = "1" * 64
        with self.assertRaisesRegex(ValueError, "native witness rule"):
            witness()

    def test_slug_no_config_witness_is_a_single_full_token(self):
        token = "slugcfg-v2:" + "9" * 64
        row = json.dumps(
            {"slug_cquery_no_config": {"version": 1, "configuration": token}},
            separators=(",", ":"),
        ).encode() + b"\n"
        self.assertEqual(slug_cquery_no_config_witness(b"logs\n" + row), token.encode())
        self.assertIsNone(slug_cquery_no_config_witness(b"ordinary stderr\n"))
        with self.assertRaisesRegex(ValueError, "duplicate"):
            slug_cquery_no_config_witness(row + row)
        with self.assertRaisesRegex(ValueError, "schema"):
            slug_cquery_no_config_witness(row.replace(token.encode(), b"null"))
        with self.assertRaisesRegex(ValueError, "schema"):
            slug_cquery_no_config_witness(row.replace(b'"version":1', b'"version":true'))

    def test_matches_exact_visible_delegation_and_transition_endpoints(self):
        result = self.compare()
        self.assertTrue(result["matched"])
        self.assertEqual((result["bazel"]["nodes"], result["slug"]["directed_edges"]), (9, 9))
        tokens = [value for _, value in self.pairs]
        swapped = [(left, right) for left, right in zip(self.catalog, reversed(tokens), strict=True)]
        result = self.compare(pairs=swapped)
        self.assertTrue(result["configuration_coverage_complete"])
        self.assertFalse(result["matched"])
        self.assertGreater(result["missing_paired_edges"], 0)

        bazel = self.bazel.replace(b'//:source.txt', b'@@dep+//pkg:source.txt')
        slug = self.slug.replace(b'//:source.txt', b'dep+//pkg:source.txt')
        selected = {
            (b"@@dep+//pkg:source.txt" if label == b"//:source.txt" else label, token)
            for label, token in self.selected
        }
        self.assertTrue(self.compare(bazel=bazel, slug=slug, selected=selected)["matched"])
        self.assertFalse(self.compare(slug=self.slug.replace(
            b'//:source.txt (null)', b'//:source.txt (' + self.ordinary + b')'))["matched"])

    def test_paired_difference_examples_bind_full_configurations_and_directed_edges(self):
        full = next(left for left, right in self.pairs if right == self.ordinary)
        old = b"//:ordinary (" + self.ordinary + b")"
        replacement = b"//:only_slug (" + self.ordinary + b")"
        slug = self.slug.replace(old, replacement)
        result = self.compare(slug=slug)
        self.assertFalse(result["matched"])
        self.assertTrue(result["configuration_coverage_complete"])
        self.assertEqual((result["missing_paired_nodes"], result["extra_paired_nodes"]), (1, 1))
        examples = result["paired_difference_examples"]
        configs = {"bazel_config": full.decode(), "slug_config": self.ordinary.decode()}
        self.assertEqual(examples["missing_nodes"], [dict(label="//:ordinary", **configs)])
        self.assertEqual(examples["extra_nodes"], [dict(label="//:only_slug", **configs)])
        self.assertEqual(len(examples), 4)

        def edge_line(edge, side):
            def endpoint(row):
                token = row[side + "_config"]
                if side == "bazel" and token != "null":
                    token = token[:7]
                return f'"{row["label"]} ({token})"'
            first, second = (endpoint(row) for row in edge)
            return f"  {first} -> {second}\n".encode()

        for edge in examples["missing_edges"]:
            self.assertIn(edge_line(edge, "bazel"), self.bazel)
            self.assertNotIn(edge_line(edge, "slug"), slug)
        for edge in examples["extra_edges"]:
            self.assertNotIn(edge_line(edge, "bazel"), self.bazel)
            self.assertIn(edge_line(edge, "slug"), slug)
        self.assertNotIn("paired_difference_examples", self.compare())

        long_label = b"//:" + b"x" * (topology.MAX_LABEL_BYTES - 3)
        bounded = self.compare(slug=slug.replace(b"//:only_slug", long_label))
        extra = bounded["paired_difference_examples"]["extra_nodes"]
        self.assertEqual(extra[0]["label"]["bytes"], len(long_label))

        relabeled = re.sub(rb'(?<=")//:(?!root )([^" ]+)(?= \()', rb"//:only_slug_\1", self.slug)
        many = self.compare(slug=relabeled)
        self.assertTrue(all(count > topology.MAX_MISMATCH_EXAMPLES
                            for count in (many["missing_paired_nodes"], many["extra_paired_nodes"],
                                          many["missing_paired_edges"], many["extra_paired_edges"])))
        samples = many["paired_difference_examples"]
        self.assertEqual({key: len(rows) for key, rows in samples.items()},
                         dict.fromkeys(examples, topology.MAX_MISMATCH_EXAMPLES))
        self.assertLess(len(json.dumps(samples)), 8192)

    def test_no_config_witness_is_separate_from_action_pairs_and_null(self):
        ordinary = next(pair for pair in self.pairs if pair[1] == self.ordinary)
        no_config = next(pair for pair in self.pairs if pair != ordinary)
        self.assertFalse(self.compare(pairs=[ordinary])["matched"])
        self.assertTrue(self.compare(pairs=[ordinary], no_config_pair=no_config)["matched"])
        with self.assertRaisesRegex(ValueError, "overlaps action"):
            self.compare(no_config_pair=no_config)
        with self.assertRaisesRegex(ValueError, "overlaps action"):
            self.compare(pairs=[ordinary], no_config_pair=(no_config[0], ordinary[1]))
        with self.assertRaisesRegex(ValueError, "invalid full-token NoConfig"):
            self.compare(pairs=[], no_config_pair=(b"null", no_config[1]))
        with self.assertRaisesRegex(ValueError, "absent from the selected catalog"):
            self.compare(pairs=[ordinary], catalog=[ordinary[0]], no_config_pair=no_config)

    def test_unpaired_configurations_keep_exact_partial_counts(self):
        transition = next(full for full in self.catalog
                          if len(re.findall(rb'^  "[^"]+ \(' + full[:7] + rb'\)"$',
                                            self.bazel, re.M)) == 1)
        result = self.compare(pairs=[pair for pair in self.pairs if pair[0] != transition])
        self.assertFalse(result["matched"])
        self.assertFalse(result["configuration_coverage_complete"])
        for side in ("bazel", "slug"):
            self.assertEqual(
                [result[side][key] for key in
                 ("unpaired_configurations", "unpaired_nodes", "unpaired_incident_edges")],
                [1, 1, 1],
            )
        slug_token = next(slug for full, slug in self.pairs if full == transition)
        self.assertEqual(result["bazel"]["unpaired_configuration_examples"], [transition.decode()])
        self.assertEqual(result["slug"]["unpaired_configuration_examples"], [slug_token.decode()])
        root_bazel, root_slug = next(pair for pair in self.pairs if pair[0] != transition)
        for side, tool, root in (("bazel", transition, root_bazel),
                                 ("slug", slug_token, root_slug)):
            unpaired = {"label": "//:ordinary", "configuration": tool.decode()}
            self.assertEqual(result[side]["unpaired_node_examples"], [unpaired])
            self.assertEqual(result[side]["unpaired_boundary_edge_examples"], {
                "incoming": [[{"label": "//:root", "configuration": root.decode()}, unpaired]]
            })
        self.assertEqual(result["missing_paired_edges"], 0)
        self.assertEqual(result["extra_paired_edges"], 0)

    def test_boundary_samples_are_bounded_and_exclude_internal_unpaired_arcs(self):
        root_full, root_token = next(pair for pair in self.pairs
                                     if (b"//:root", pair[0]) in self.selected)
        full, slug_token = next(pair for pair in self.pairs if pair[0] != root_full)
        first = b'"//:ordinary (' + slug_token + b')"'
        source = b'"//:source.txt (null)"'
        root = b'"//:root (' + root_token + b')"'
        slug = self.slug.removesuffix(b"}\n")
        added = topology.MAX_MISMATCH_EXAMPLES + 1
        for index in range(added):
            peer = first.replace(b":ordinary", f":extra{index}".encode())
            slug += (b"  " + peer + b"\n"
                     b"  " + root + b" -> " + peer + b"\n"
                     b"  " + first + b" -> " + peer + b"\n"
                     b"  " + peer + b" -> " + source + b"\n")
        result = self.compare(slug=slug + b"}\n", pairs=[p for p in self.pairs if p[0] != full])
        stats = result["slug"]
        self.assertEqual(stats["unpaired_nodes"], 1 + added)
        self.assertEqual(stats["unpaired_incident_edges"], 1 + 3 * added)
        self.assertEqual(len(stats["unpaired_node_examples"]), topology.MAX_MISMATCH_EXAMPLES)
        sample = stats["unpaired_boundary_edge_examples"]
        self.assertEqual({key: len(rows) for key, rows in sample.items()},
                         dict.fromkeys(("incoming", "outgoing"), topology.MAX_MISMATCH_EXAMPLES))
        self.assertTrue(all(dst == {"label": "//:source.txt", "configuration": "null"}
                            for _, dst in sample["outgoing"]))
        self.assertEqual(result["missing_paired_edges"], 0)
        self.assertEqual(result["extra_paired_edges"], 0)

    def test_refuses_ambiguous_prefixes_missing_catalog_and_invalid_arcs(self):
        left, right = self.pairs[0]
        with self.assertRaisesRegex(ValueError, "ambiguous.*prefix"):
            self.compare(catalog=self.catalog + [left[:7] + b"f" * 57])
        with self.assertRaisesRegex(ValueError, "not bijective"):
            self.compare(pairs=[self.pairs[0], (self.pairs[1][0], right)])
        with self.assertRaisesRegex(ValueError, "absent from the full catalog"):
            self.compare(catalog=[left])  # The missing class still has an Aquery pair.
        with self.assertRaisesRegex(ValueError, "absent from the catalog"):
            self.compare(selected=self.selected - {(b"//:source.txt", b"null")})
        with self.assertRaisesRegex(ValueError, "omits a catalog node"):
            self.compare(selected=self.selected | {(b"//:missing", left)})
        self.assertTrue(self.compare(
            pairs=[*self.pairs, (b"0" * 64, b"slugcfg-v2:" + b"f" * 64)],
        )["matched"])
        edge = next(line for line in self.slug.splitlines(keepends=True) if b" -> " in line)
        with self.assertRaisesRegex(ValueError, "duplicate.*edge"):
            self.compare(slug=self.slug.replace(edge, edge + edge))
        with self.assertRaisesRegex(ValueError, "endpoint declaration"):
            self.compare(slug=self.slug.replace(b'  "//:source.txt (null)"\n', b""))
        with self.assertRaisesRegex(ValueError, "canonical labels"):
            self.compare(slug=self.slug.replace(b'//:source.txt', b'@dep//pkg:source.txt'))
