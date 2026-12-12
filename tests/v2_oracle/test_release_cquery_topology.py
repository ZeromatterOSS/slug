from __future__ import annotations

import json
from pathlib import Path
import re
import unittest

from tools.v2_oracle import release_cquery_topology as topology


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

    def compare(self, *, bazel=None, slug=None, catalog=None, pairs=None, selected=None):
        return topology.compare_release_cquery_topology(
            self.bazel if bazel is None else bazel,
            self.slug if slug is None else slug,
            bazel_configurations=self.catalog if catalog is None else catalog,
            bazel_selected_nodes=self.selected if selected is None else selected,
            action_configuration_pairs=self.pairs if pairs is None else pairs,
            root=b"//:root",
        )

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
