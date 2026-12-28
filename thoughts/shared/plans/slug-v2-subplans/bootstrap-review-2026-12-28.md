# Linux bootstrap review, 28 December 2026

Evidence for the [M7A route](bootstrap-readiness.md#delivery-order). The
[current packet](current-packet.md#next-check) schedules work. This review
leaves all acceptance rows and runtime authority unchanged. It imports no code.

## What changed the recommendation

- The protected comparison paired 4,027 actions. The protected NativeLink
  trial separately produced the same CLI from 2,571 misses and 2,571 replay
  hits. Neither exercised public end-to-end substitution. See the
  [pinned results](https://github.com/ZeromatterOSS/slug/blob/7f1b090b255e1c4770a46c0b0184bacf8b67d935/thoughts/shared/plans/slug-v2-subplans/current-packet.md#L568-L596).
- In the last 40 commits through `7f1b090b2`, 18,745 insertions and 14
  deletions touched 50 files in the three scopes below. This measures churn,
  including tests. `guest_namespace/configured.rs::resume` seals retries,
  checks an expected sequence and refuses even a complete root. The
  installed diagnostic always discards. Extending that branch through
  another compiler option cannot, by itself, make a command succeed.
- The earlier [archive floor](wp1225-configured-archive-floor-2026-11-30.json)
  measured **315 repositories / 314 HTTP blobs** under another lock. The
  fresh result below changes both counts by one. A one-writer plan still
  fails even if pure analysis becomes free. Optimize the number of attempts
  only after separating per-writer and cumulative budgets.

```sh
git diff --shortstat 77331ba55..7f1b090b2 -- \
  app/slug_core_v2/src/runtime/guest_namespace \
  app/slug_core_v2/src/runtime/installed_cquery_admission.rs \
  app/slug_core_v2/src/runtime/runfiles_manifest/aquery_edge_fixture.rs
```

## Fresh oracle and acquisition floor

Linux x86-64, clean `git archive 7f1b090b255e1c4770a46c0b0184bacf8b67d935`,
Bazel 9.2.0 at source `8220c6198837d5c13d53fea211cf3282aa12408a`,
binary SHA-256 `7668a95db1250f12c40407251e4e203b4ec8bf39bc495d2f485b2d8c99048694`.
`Cargo.Bazel.lock` SHA-256
`b5283ccdc92dd10bfd778d3fb65495ebbaf123cc60238dc94b5898276eb6b570`.
Default CLI target, opt/nightly, fixture registry, no release overlay.
This is offline configured reachability. It does not prove default registry
or RC handling, Slug behavior, M8 graph equality or a matched time/RSS ratio.

| Observation | Result |
|---|---|
| Cold batch, fresh install and output, downloads disabled | Two independent exits 0, 21.26 s and 21.41 s including Bazel extraction, 0 build actions, matching counts and set hashes |
| Output of `deps(//app/slug_cli_v2:slug)` | 19,643 label rows, 19,291 distinct labels, root present. Labels alone lose configuration identity |
| Repositories mapped to lock by exact name and version | 314, no unmatched, 313 distinct verified HTTP blobs totaling 56,302,074 compressed bytes and one Git spoke |
| SHA-256 of sorted canonical crate repo names, joined by LF without trailing LF | `1dc958f6d8f0996815263aaef4f5ef1532e650805e02dce1f2e31d5a9e7c9fb6` |
| Same encoding for unique lowercase HTTP SHA-256 strings | `be4b45ba14344aa902ccc2db352e1c102d6a10c09dcd858ab7775f537227e506` |
| Separate offline Cargo tree in working checkout | 350 unique name/version pairs, 36 local, 313 HTTP, one Git, all in Bazel lock. Counts alone do not compare the two graphs |

**Replay recipe.** Use the [scoped runner](../../../../tools/v2_oracle/scoped_run.py)
and [fixture helpers](../../../../tools/v2_oracle/rust_toolchain_fixture.py).
Reserve one private slot outside the checkout, 12 GiB free and 8 GiB
growth, 160 s supervisor and 8 MiB per stream for this inventory query.
Export the revision there. Use `assemble(cache_sha256_root, staged,
variant="slug-self")` and `assemble_self_query_cache` with the export's lock,
Cargo cache and verified additional crate files if needed. The latter
verified 565 objects (390,573,617 bytes). Copy its verified generator as
`cargo-bazel-x86_64-unknown-linux-musl` into the first flat distdir.
Use a private HOME, file-only Git with an isolated config rewriting only
the locked rust-shed remote to a verified local mirror at
`84a82026bc1d1a89e7f6ec86e0e52d5479f12ccc`. Disable system Git config.
Use a network namespace with only loopback up. Do not run credentials or
download fallback through this recipe.

In the export, set `registry` and the `distdirs` array from the assembly,
`cache` to the fresh repository cache and `out` to a fresh user root.
Pass the same isolated Git settings to the process and repository environment.

```bash
root=//app/slug_cli_v2:slug
"$bazel" --batch --ignore_all_rc_files --output_user_root="$out" \
  --host_jvm_args=-Xmx2g cquery "deps($root)" --universe_scope="$root" \
  --output=starlark '--starlark:expr=str(target.label)' \
  --repository_disable_download --repository_cache="$cache" --registry="$registry" \
  --repo_env=CC=/usr/bin/gcc --repo_env=PATH=/usr/bin:/bin \
  --repo_env=GIT_CONFIG_NOSYSTEM=1 --repo_env=GIT_CONFIG_GLOBAL="$GIT_CONFIG_GLOBAL" \
  --repo_env=GIT_ALLOW_PROTOCOL=file --lockfile_mode=off \
  --@rules_rust//rust/toolchain/channel=nightly --compilation_mode=opt \
  --loading_phase_threads=2 --jobs=2 --noshow_progress --color=no --curses=no \
  --symlink_prefix=/ "${distdirs[@]/#/--distdir=}"
```

For each label take the part before `//`, strip leading `@`, keep
`rules_rust++crate+slug_crates__` prefixes and deduplicate. Join with that
prefix plus `name-version` from `crates` in the lock. Rehash each selected
`Http.sha256` object's actual `content_addressable/sha256/<digest>/file`.
Cross-check Cargo separately with pinned nightly `cargo tree --locked --offline
-p slug_cli_v2 --target x86_64-unknown-linux-gnu --edges normal,build
--prefix none --format '{p}'`. Both tools reported the same two unused
perf-event patches. No lockfile was edited.

Assuming one charge per fresh distinct blob on this path, **at least five**
64-attempt allocations are necessary for HTTP crates alone. Reopening the
same depleted request budget cannot supply them. Devise the request policy
from the full measured closure, including tool archives, registry reads and
failed attempts. Counts are never production quotas or expected graph constants.

### Decoded volume and replay sensitivity

The second run rehashed and streamed the 313 selected gzip files and six
verified XZ inputs in `guest_namespace/rust_archive.rs`. Tar bytes include
all decompressed bytes through EOF, including padding. Regular member sizes
count only files under the declared component prefixes for Rust tools.
This measurement required no extraction.

| Set | Compressed bytes | Tar bytes | Regular file bytes | Regular members |
|---|---:|---:|---:|---:|
| HTTP crates | 56,302,074 | 252,262,400 | 241,679,413 | 13,054 |
| Rust tools | 171,520,576 | 822,756,352 | 822,081,733 | 150 |
| Combined | 227,822,650 | 1,075,018,752 | 1,063,761,146 | 13,204 |

The largest single stream was 389,042,688 bytes. Two complete charged
decodes of both sets would exceed **2 GiB** by **2,553,856 bytes** before
other repositories. One such pass fits that byte counter. Neither result
accounts for the Git spoke, BCR, failed attempts, captures, patches,
writes or retained pages. This is a sensitivity calculation, not a claim
that Slug charges each archive twice. The 1 GiB per-repository archive
bound has a different scope. The [older write census](wp1225-self-query-write-census-2026-11-30.json)
refused a 65,536-byte write at 2,147,457,560 bytes. Attribute repeated
decode and capture work on the new profile before changing any ceiling.

## Single-owner oracle

The [test inputs and results](wp1225-owner-resume-oracle-2026-12-28.json)
are a **planning probe** for [R1](current-packet.md#next-check). Three runs
of the five cases matched on Linux x86-64 with the pinned Bazel binary
above. Each case used a fresh workspace, output base, repository cache
and batch process. Only the installation and offline generator were shared
within a run. No build actions, external network or user RC were needed.
The full plan pass at `4797eb00c` replayed the same recipe. All five
cases matched, including both expected failures. The installed Slug launcher
requires `/usr/bin/bwrap`, which was absent on that host.
This proves the Bazel fixture. It does not exercise Slug's admission,
native launcher, DICE closure, publication or rollback.

The existing O3 binaries below passed eight Loading scratch-child tests and
seven Core controls in a separate focused check. Those cover two silent
replays, fresh input requirements, rejection of mixed claims and early
terminals, ordinary claims with and without observed paths, locked permits
and warnings, repository progress and rollback. These runs can overlap
the earlier 52 tests. None submits the new source to Slug.

| Case | Bazel 9.2.0 observation | What it distinguishes |
|---|---|---|
| Positive and fresh repeat | Exit 0. `@@//use:value` and `@@+ext+proof//:value` once each. File `value` contains exactly `generated` without newline. Prints Query then Generate once each. | A real configured dependency on the generated repository. Both process results have zero exit and empty streams. The prints come from Starlark. |
| Consumer starts with `srcs=[]` | Exit 0. Only the root label. No extension prints or generated value. | An unselected extension is valid. A continuation for an already validated owner must not publish against such a changed dependency set. Retry from the new revision. |
| Generate first | Exit 1. First tool exit 41. No prints, labels or exported value. | Generate requires the earlier file. Reversing calls is not equivalent. |
| Replace `work/state` with `X` before Generate | Exit 1. Second tool exit 41. One Query print, no labels or exported value. | The second process consumes the actual intermediate byte. Bazel exposes the first print on this failure. Keep Slug's speculative event suppression explicitly Slug-native. |

Use one executable and two distinct source sites. Download via the checked
distdir **before** `ctx.path("work").get_child("seed")`. Loading’s
`scratch_child_probe_refuses_new_needs_early_execute_and_scratch_only_completion`
distinguishes an ordinary pre-child download from a new Need during child
discovery. The generator compares the first letter of the verb. Admission
must independently verify the **entire** literal, typed tool operand, exact
source and generator hashes and ordinal. For the measured bytes the
opening-parenthesis spans are `[571,572)` and `[733,734)`, following
`selected_scratch/context.rs::observe_execute_site`. A different linker or
source can change these inputs. Review the change before updating the pins.

The failure variants change extension source. They are oracle controls,
not permission to execute modified source under a success-case admission.
Test stale policy refusal before I/O separately. Use the positive source
with a controlled late consumer change to test stale publication in Slug.

<details>
<summary>Reproduce the five Bazel cases from the Slug repository root</summary>

Set `SLUG_V2_BAZEL` to the pinned executable. Use standard Python without
`-O`, Linux user and network namespaces, `ip` and GNU binutils 2.42.
The JVM logging flag suppresses host cgroup warnings that would otherwise
pollute label stdout. The checker compares every output row.

```sh
python3 -B - <<'PYTHON'
import hashlib, json, os, re, subprocess
from pathlib import Path
from tools.v2_oracle.scoped_run import supervised_scratch_directory
from tools.v2_oracle_lib.bounded_process import capture, DiskGrowthGuard

case = json.loads(Path("thoughts/shared/plans/slug-v2-subplans/wp1225-owner-resume-oracle-2026-12-28.json").read_text())
pin, inputs = case["provenance"], case["inputs"]
bazel = Path(os.environ["SLUG_V2_BAZEL"]).resolve()
sha = lambda path: hashlib.sha256(path.read_bytes()).hexdigest()
assert sha(bazel) == pin["bazel_sha256"]
pins = Path(pin["pins"])
assert sha(pins) == pin["pins_sha256"]
modules = re.findall(r'\("([^"]+)", "([^"]+)"\)', pins.read_text())
assert len(modules) == 14
with supervised_scratch_directory(Path.cwd().parent, 3 << 30) as slot:
    disk = DiskGrowthGuard(slot, 2 << 30)
    home, dist, reg = (slot / n for n in ("home", "dist", "registry"))
    for path in (home, dist, reg):
        path.mkdir()
    (reg / "bazel_registry.json").write_text("{}")
    (dist / "probe.S").write_text("\n".join(inputs["generator_asm"]))
    for tool, output, source in [("as", "probe.o", "probe.S"), ("ld", "generator", "probe.o")]:
        subprocess.run(["/usr/bin/" + tool, "-o", output, source], cwd=dist, check=True, timeout=5)
    digest = sha(dist / "generator")
    assert digest == pin["generator_sha256"]
    ext = "\n".join(inputs["ext_bzl"]).replace("{sha}", digest)
    assert hashlib.sha256(ext.encode()).hexdigest() == pin["extension_sha256"]
    assert [m.end()-1 for m in re.finditer(r'ctx\.execute\(', ext)] == pin["opening_parentheses_zero_based"]
    for row in case["cases"]:
        name = row["name"]
        expected = case["cases"][0] if name == "repeat" else row
        root, out = slot / name, slot / ("out-" + name)
        files, src, module = dict(inputs["files"]), ext, inputs["module"]
        for dep, version in modules:
            files[dep + "/MODULE.bazel"] = f"module(name='{dep}', version='{version}')\n"
            module += f"bazel_dep(name='{dep}', version='{version}')\nlocal_path_override(module_name='{dep}', path='{dep}')\n"
        if name == "unselected":
            files["use/BUILD.bazel"] = "filegroup(name='value', srcs=[])\n"
        if name == "reversed":
            src = src.replace('[p, "generate"]', '[p, "old"]').replace('[p, "query"]', '[p, "generate"]').replace('[p, "old"]', '[p, "query"]')
        if name == "corrupt":
            src = src.replace('    b = ctx.execute', '    ctx.file("work/state", "X", executable=False)\n    b = ctx.execute')
        files.update({"ext.bzl": src, "MODULE.bazel": module})
        for path, body in files.items():
            (root / path).parent.mkdir(parents=True, exist_ok=True)
            (root / path).write_text(body)
        args = ["unshare", "-Urn", "sh", "-ec", 'ip link set lo up; exec "$@"', "--",
                str(bazel), "--batch", "--ignore_all_rc_files", f"--output_user_root={slot}/root",
                f"--output_base={out}", "--host_jvm_args=-Xmx1g", "--host_jvm_args=-Xlog:os+container=off",
                *case["argv"], f"--repository_cache={slot}/cache-{name}",
                "--registry=" + reg.as_uri(), "--distdir=" + str(dist)]
        env = dict(HOME=str(home), TMPDIR=str(slot), PATH="/usr/bin:/bin", LANG="C.UTF-8")
        result = capture(args, cwd=root, env=env, timeout=40, max_bytes=64 << 10, disk_growth=disk)
        stderr = result.stderr.decode()
        assert result.returncode == expected["exit"], stderr[-1024:]
        assert sorted(result.stdout.decode().splitlines()) == sorted(expected["labels"])
        assert re.findall(r"completed (query|generate)", stderr) == expected["prints"]
        assert expected.get("diagnostic", "") in stderr
        outputs = list((out / "external").glob("*+proof/value"))
        assert [f.read_bytes() for f in outputs] == [v.encode() for v in expected["files"]]
        print(name, "matched", result.returncode)
PYTHON
```

</details>

## Existing candidate and independent checks

At review time `main` contained nine staged files and 80 unstaged tracked
files (eight overlapping), plus five untracked Rust files. Index and working
diffs include independent provider, command, witness and map experiments.
The original candidate is now commit `4e96da7bb`. The consolidated checkout
also includes the independent changes. Compare the trees before using any
of the timings below.

| Evidence | Scope |
|---|---|
| Measured tree `318af885702848525c412862d8a22d3cc963b6c5` | Base `7f1b090b2`, 11 files, +889/−72. At review time ten worktree blobs matched, including the then-untracked `guest_namespace/compiler_scripts.rs`. The mixed `runfiles_manifest/aquery_edge_fixture.rs` also changed protected preparation. Integration retained the clean preparation selector alongside the new inherited crate comparison. |
| Prior local `target/m7a-retained/cm2-compiler_templates-run.log`, `cm2.compiler_templates.stderr` | Harness SHA-256 `20ed826bdcddf2859c0cc331eb450a6100f78e7702563e4f304bacbcde8497b9`, Linux O3, `installed-cquery-diagnostic`, policy `950aa75c…`. One Query, one Generate, 432 path retries, 2 GCC probes, 6 template observations, 3 writes. Source 60→63/64. LLD at index 8, argv length 8, no launch. 25.023 s internal, 28.32 s harness, discard. |
| Fresh checks of those existing O3 binaries | Rehashed Core and Loading (`ed6e5f5a…`), preflighted and ran 47 Core and 5 Loading nonignored tests, all passed. Includes compiler pins and admission, writer debit, preview limits, owner replay, projection, cancellation, overlapping revisions, archive origins and restoration. The ignored installed selector was listed only. |
| Working-tree Python helpers | `python3 -B -m unittest discover -s tests/v2_oracle -p 'test_bazel_compact_log.py'` and the same command for `test_v2_workflow_helpers.py` and `test_bootstrap_*.py` passed 1, 86 and 124 tests respectively. These exercise comparisons and workflow controls, independent of installed execution. |

The candidate tree, images and logs are disposable local evidence. The checks
used existing binaries. This review did not build the mixed checkout or run
the installed qualification, which requires a root-owned `/usr/bin/bwrap`
absent from the review environment. The earlier sweep stops in the local
logs during the libraries control, so do not call the sweep complete. If the tree is absent, the committed tools checkpoint
remains the baseline. The installed template test is supplementary.

## Memory screens

Used the pinned nightly compiler on the x86-64 O3 rlibs named by
`cm2-tests.jsonl`. For each public `T`, emitted a constant
`[u8; std::mem::size_of::<T>()]` via `rustc --crate-type=lib --emit=llvm-ir
-O -L dependency=target/release/deps --extern <crate>=<matching-rlib>`.
These are inline bytes, excluding heap children, padding in containers,
sharing, capacity and lifetimes. Repeat on the selected candidate.

| Family | Bytes per inline value | Implication |
|---|---|---|
| Analysis | `ConfiguredEdge` 152, `ConfiguredNodeKey` 72, `ConfiguredEdgeKind` 72, `ConfiguredToolchainResolutionKey` 96 | Count repeated declarations and retained edges before changing key layout. |
| Published values | `PublishedNode` 144, `PublishedFunction` 144, `PublishedProvider` 112, `PublishedDepset` 32, `PublishedLeaf` 24, `PublishedValueRef` 16, `PublishedNodeId` 4 | Measure the resident variant mix in region buffers. Packing already exists for some rows. Counting every logical occurrence as a new resident node overstates savings. |
| Source | `PathObservationDemand` and `PathObservationResult` 56 each, `RepositoryWorkspaceRecord` 216 | Count live records and shared bodies separately. A small inline record can pin a large predecessor. |

**Reject for now — narrow archive membership.** Verified all six compressed
SHA-256 values and sizes from `guest_namespace/rust_archive.rs::CALLS`
(171,520,576 bytes). Streamed the tar headers under their component prefixes,
removed the prefixes, deduplicated nonempty paths and included implicit parents.
The cumulative counts were 57, 63, 110, 116, 133 and 168. Add the three
generated files and the empty root from `sequence.rs::initial_retention`.
`archive_emission.rs::ArchiveEmissionOrigins::from_sealed` includes directory
slots. For the modeled 172 entries, narrowing `Option<NonZeroUsize>` from
eight bytes to one saves **1,204 bytes** in that vector if retained. This
estimates one table. It does not measure RSS.
Single-input archives already use a bitmap. Reopen only for a measured
large population of simultaneously live multi-input tables.

For conditional alternatives see [the donor review](zabel-adoption-roadmap.md#current-donor-leads).
