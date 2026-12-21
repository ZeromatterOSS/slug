/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

use std::error::Error;
use std::fmt;
use std::ops::Range;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

use compact_str::CompactString;
use sha2::Digest;
use sha2::Sha256;

use super::args_expansion::ExpansionBudget;
use super::args_expansion::FileArgObserver;
use super::args_expansion::FormatSize;
use super::args_expansion::IndexedMappedBatchObserver;
use super::args_expansion::SelectedArgsCalls;
use super::args_expansion::checked_add;
use super::args_expansion::param_lines_size;
use super::args_expansion::strings_size;
use super::registry::validate_output;
use super::spec::ActionOutputKind;
use super::spec::RetainedCommandLineSegment;
use super::spec::RetainedParamFileFormat;
use super::spec::SpawnSpec;
use super::spec::apply_validated_format_sized;
use super::spec::visit_plain_param_line;
use crate::AnalysisArtifact;
use crate::AnalysisValue;
use crate::args_mapper::ArgsDirectoryContext;
use crate::args_mapper::ArgsExpansionError;
use crate::args_mapper::UnsupportedTreeArgsDirectoryContext;

// Bazel 9.2 CommandLines.expand reserves this much for every command fragment.
const PARAM_FILE_ARG_LENGTH_ESTIMATE: usize = 512;

/// Action-local expansion: replacement argv and its virtual inputs are produced together.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ExpandedSpawnCommandLine {
    argv: Vec<String>,
    param_files: Vec<VirtualParamFile>,
}

impl ExpandedSpawnCommandLine {
    pub fn argv(&self) -> &[String] {
        &self.argv
    }

    pub fn param_files(&self) -> &[VirtualParamFile] {
        &self.param_files
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct VirtualParamFile {
    path: String,
    bytes: Vec<u8>,
}

impl VirtualParamFile {
    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum SpawnCommandLineError {
    ArgsExpansion(ArgsExpansionError),
    ConditionalParamFileUnsupported,
    MissingPrimaryOutput,
    InvalidPrimaryOutput {
        path: String,
    },
    OutputConflict {
        param_path: String,
        output_path: String,
    },
}

impl fmt::Display for SpawnCommandLineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ArgsExpansion(error) => error.fmt(f),
            Self::ConditionalParamFileUnsupported => {
                f.write_str("conditional parameter-file expansion is not admitted")
            }
            Self::MissingPrimaryOutput => {
                f.write_str("parameter-file expansion requires a primary output")
            }
            Self::InvalidPrimaryOutput { path } => write!(
                f,
                "parameter-file primary output requires a normal relative path: {path}"
            ),
            Self::OutputConflict {
                param_path,
                output_path,
            } => write!(
                f,
                "virtual parameter file {param_path} conflicts with output {output_path}"
            ),
        }
    }
}

impl Error for SpawnCommandLineError {}

/// A compact observation of one strict forced multiline spill.
#[doc(hidden)]
pub struct ForcedMultilineParamCommitment {
    pub primary: String,
    pub path: String,
    pub argument: usize,
    pub digest: String,
    pub lines: usize,
    pub argv_sha256: String,
}

impl ForcedMultilineParamCommitment {
    const MAX_BYTES: usize = 4 << 20;
    const MAX_WORDS: usize = 65_536;

    /// Commit to the ordered effective REAPI argv with unambiguous word framing.
    pub fn argv_sha256<'a>(words: impl IntoIterator<Item = &'a str>) -> Option<String> {
        let mut hash = Sha256::new();
        hash.update(b"slug.bootstrap.effective-rustc-argv\0v1");
        let mut bytes = 0;
        for (index, word) in words.into_iter().enumerate() {
            bytes = checked_add(bytes, checked_add(word.len(), 4).ok()?).ok()?;
            if index >= Self::MAX_WORDS || bytes > Self::MAX_BYTES {
                return None;
            }
            hash.update((word.len() as u32).to_be_bytes());
            hash.update(word.as_bytes());
        }
        Some(format!("{:x}", hash.finalize()))
    }
}

/// A loan from one exact unspilled render, including its directory lookups.
#[doc(hidden)]
pub struct ObservedSpawnArguments<'a> {
    spawn: &'a SpawnSpec,
    argv: Vec<String>,
    ends: Vec<usize>,
    execution_directories: bool,
}

/// Coordinates of a single forced spill. Its file index and primary output
/// slot are both zero, and its format and flag are retained by the Args segment.
#[doc(hidden)]
pub struct ForcedParamPlacement {
    pub segment: u32,
    pub argument: u32,
    pub lines: u32,
    pub bytes: u32,
    pub positional_words: u32,
}

#[derive(Debug)]
struct ObserveArgsDirectories<'a> {
    inner: &'a dyn ArgsDirectoryContext,
    equivalent: AtomicBool,
}

impl ArgsDirectoryContext for ObserveArgsDirectories<'_> {
    fn is_cancelled(&self) -> bool {
        self.inner.is_cancelled()
    }

    fn list(
        &self,
        artifact: &AnalysisArtifact,
    ) -> Result<Vec<AnalysisArtifact>, ArgsExpansionError> {
        let result = self.inner.list(artifact);
        if !UnsupportedTreeArgsDirectoryContext::supports(artifact)
            || !matches!(&result, Ok(children) if children.as_slice() == std::slice::from_ref(artifact))
        {
            self.equivalent.store(false, Ordering::Relaxed);
        }
        result
    }
}

impl ObservedSpawnArguments<'_> {
    pub fn argv(&self) -> &[String] {
        &self.argv
    }

    pub fn segment_ends(&self) -> &[usize] {
        &self.ends
    }

    /// Authenticate this exact render and its execution-equivalent directory reads.
    #[doc(hidden)]
    pub fn execution_directories_for(&self, spawn: &SpawnSpec) -> bool {
        std::ptr::eq(self.spawn, spawn) && self.execution_directories
    }

    /// Project only a single forced policy. The successful unspilled render
    /// already paid the temporary render ledger's subset of words.
    pub fn forced_param_placement(&self, spawn: &SpawnSpec) -> Option<ForcedParamPlacement> {
        if !self.execution_directories_for(spawn) || self.spawn.outputs().len() > 32_768 {
            return None;
        }
        let mut policies = self
            .spawn
            .command_line()
            .segments()
            .iter()
            .enumerate()
            .filter_map(|(index, segment)| match segment {
                RetainedCommandLineSegment::ArgsSnapshot(args) => args
                    .param_file()
                    .map(|policy| (index, args.recipe(), policy)),
                RetainedCommandLineSegment::LiteralRun(_) => None,
            });
        let (segment, recipe, policy) = policies.next()?;
        if !policy.use_always()
            || policies.next().is_some()
            || self.spawn.outputs().first()?.path().len() > 4096
        {
            return None;
        }
        let argument = self.ends[segment];
        let end = self.ends[segment + 1];
        let spill = &self.argv[argument..end];
        let mut budget = ExpansionBudget::default();
        let (words, bytes) = strings_size(self.argv[..argument].iter().map(String::as_str)).ok()?;
        budget.charge(words, bytes).ok()?;
        self.spawn
            .prepare_param_destination(policy.flag_format(), 0, &mut budget)
            .ok()?;
        let shape = charge_param_payload(
            recipe.write_format(),
            spill
                .iter()
                .map(String::as_str)
                .filter(|word| recipe.param_file_word(word)),
            spill
                .iter()
                .map(String::as_str)
                .filter(|word| !recipe.param_file_word(word)),
            &mut budget,
        )
        .ok()?;
        let (words, bytes) = strings_size(self.argv[end..].iter().map(String::as_str)).ok()?;
        budget.charge(words, bytes).ok()?;
        Some(ForcedParamPlacement {
            segment: u32::try_from(segment).ok()?,
            argument: u32::try_from(argument).ok()?,
            lines: u32::try_from(shape.lines).ok()?,
            bytes: u32::try_from(shape.file_bytes).ok()?,
            positional_words: u32::try_from(shape.positional_words).ok()?,
        })
    }
}

impl SpawnSpec {
    /// Maximum number of exact Args calls requested from one observed render.
    #[doc(hidden)]
    pub const MAX_OBSERVED_ARGS_CALLS: usize = 8;

    /// The caller prepays an offset slot for the prefix and each Args segment.
    #[doc(hidden)]
    pub fn observe_unspilled_argv(
        &self,
        context: &dyn ArgsDirectoryContext,
        ends: Vec<usize>,
    ) -> Result<ObservedSpawnArguments<'_>, ArgsExpansionError> {
        self.observe_unspilled_argv_with_ranges(context, ends, |_, _| {}, None)
    }

    /// Observe one Args call's half-open range in the same successful render.
    /// An empty range is distinct from a coordinate that names no Args call.
    #[doc(hidden)]
    pub fn observe_unspilled_argv_call(
        &self,
        context: &dyn ArgsDirectoryContext,
        ends: Vec<usize>,
        call: [usize; 2],
    ) -> Result<(ObservedSpawnArguments<'_>, Option<Range<usize>>), ArgsExpansionError> {
        let mut ranges = [None];
        let observed =
            self.observe_unspilled_argv_calls_inner(context, ends, &[call], &mut ranges, None, None)?;
        let [range] = ranges;
        Ok((observed, range))
    }

    /// Lend the selected mapped call's batch after ordinary output admission
    /// and before Args uniquifies or formats it. Discard any observation when
    /// the enclosing render fails. An unmapped or absent call has no batch.
    #[doc(hidden)]
    pub fn observe_unspilled_argv_mapped_call(
        &self,
        context: &dyn ArgsDirectoryContext,
        ends: Vec<usize>,
        call: [usize; 2],
        mut observe: impl FnMut(&[AnalysisValue], &[CompactString]),
    ) -> Result<(ObservedSpawnArguments<'_>, Option<Range<usize>>), ArgsExpansionError> {
        let mut ranges = [None];
        let observed = self.observe_unspilled_argv_mapped_calls(
            context,
            ends,
            &[call],
            &mut ranges,
            |_, inputs, mapped| observe(inputs, mapped),
        )?;
        let [range] = ranges;
        Ok((observed, range))
    }

    /// Observe up to eight distinct, sorted Args call coordinates in one ordinary
    /// render. The batch observer receives the index in `calls`. Missing calls
    /// have no range, while existing calls may have an empty range. Ranges
    /// publish only on successful render. Discard prior callback observations
    /// on any error.
    #[doc(hidden)]
    pub fn observe_unspilled_argv_mapped_calls(
        &self,
        context: &dyn ArgsDirectoryContext,
        ends: Vec<usize>,
        calls: &[[usize; 2]],
        ranges: &mut [Option<Range<usize>>],
        mut observe: impl FnMut(usize, &[AnalysisValue], &[CompactString]),
    ) -> Result<ObservedSpawnArguments<'_>, ArgsExpansionError> {
        self.observe_unspilled_argv_calls_inner(context, ends, calls, ranges, Some(&mut observe), None)
    }

    /// Lend the exact evaluator-owned File occurrences used to render one
    /// selected unmapped AddAll, before its formatting and other word options.
    /// The file slot indexes the same sorted call coordinates as the ranges.
    /// A File callback can run before a later failure. Publish neither its
    /// observations nor the range unless this ordinary render succeeds.
    #[doc(hidden)]
    pub fn observe_unspilled_argv_calls_with_files(
        &self,
        context: &dyn ArgsDirectoryContext,
        ends: Vec<usize>,
        calls: &[[usize; 2]],
        ranges: &mut [Option<Range<usize>>],
        mut observe_mapped: impl FnMut(usize, &[AnalysisValue], &[CompactString]),
        (slot, mut observe_file): (usize, impl FnMut(&AnalysisArtifact)),
    ) -> Result<ObservedSpawnArguments<'_>, ArgsExpansionError> {
        self.observe_unspilled_argv_calls_inner(
            context, ends, calls, ranges, Some(&mut observe_mapped), Some((slot, &mut observe_file)),
        )
    }

    fn observe_unspilled_argv_calls_inner(
        &self,
        context: &dyn ArgsDirectoryContext,
        ends: Vec<usize>,
        calls: &[[usize; 2]],
        ranges: &mut [Option<Range<usize>>],
        observe: Option<IndexedMappedBatchObserver<'_>>,
        files: Option<(usize, FileArgObserver<'_>)>,
    ) -> Result<ObservedSpawnArguments<'_>, ArgsExpansionError> {
        if calls.len() > Self::MAX_OBSERVED_ARGS_CALLS {
            return Err(ArgsExpansionError::Limit("observed Args calls".into()));
        }
        if ranges.len() != calls.len()
            || calls.windows(2).any(|pair| pair[0] >= pair[1])
            || files.as_ref().is_some_and(|(slot, _)| *slot >= calls.len())
        {
            return Err(ArgsExpansionError::Unsupported("invalid observed Args calls".into()));
        }
        let mut selected: [Option<Range<usize>>; Self::MAX_OBSERVED_ARGS_CALLS] = Default::default();
        let observed = self.observe_unspilled_argv_with_ranges(
            context,
            ends,
            |coordinate, range| {
                if let Ok(slot) = calls.binary_search(&coordinate) {
                    selected[slot] = Some(range);
                }
            },
            observe.map(|observe| SelectedArgsCalls { coordinates: calls, observe, files }),
        )?;
        ranges.swap_with_slice(&mut selected[..calls.len()]);
        Ok(observed)
    }

    fn observe_unspilled_argv_with_ranges(
        &self,
        context: &dyn ArgsDirectoryContext,
        mut ends: Vec<usize>,
        call_range: impl FnMut([usize; 2], Range<usize>),
        mapped_calls: Option<SelectedArgsCalls<'_, '_, '_>>,
    ) -> Result<ObservedSpawnArguments<'_>, ArgsExpansionError> {
        let count = checked_add(self.command_line().segments().len(), 1)?;
        if !ends.is_empty() || ends.capacity() < count || count > 4096 {
            return Err(ArgsExpansionError::Limit(
                "observed Spawn segment offsets".into(),
            ));
        }
        let context = ObserveArgsDirectories {
            inner: context,
            equivalent: AtomicBool::new(true),
        };
        let argv = self.render_argv_with_offsets(
            &context,
            |end| ends.push(end),
            call_range,
            mapped_calls,
        )?;
        Ok(ObservedSpawnArguments {
            spawn: self,
            argv,
            ends,
            execution_directories: context.equivalent.into_inner(),
        })
    }

    /// Observe a forced multiline spill from the same render that supplied the
    /// unspilled argv and its segment ends. This does not execute Args again.
    #[doc(hidden)]
    pub fn observe_forced_multiline_param(
        &self,
        argv: &[String],
        ends: &[usize],
    ) -> Option<ForcedMultilineParamCommitment> {
        let segments = self.command_line().segments();
        if ends.len() != segments.len() + 1
            || ends.first() == Some(&0)
            || ends.last() != Some(&argv.len())
            || ends.windows(2).any(|pair| pair[0] > pair[1])
        {
            return None;
        }
        let mut spill = None;
        for (index, segment) in segments.iter().enumerate() {
            if let RetainedCommandLineSegment::ArgsSnapshot(snapshot) = segment
                && let Some(policy) = snapshot.param_file()
            {
                if spill.is_some()
                    || !policy.use_always()
                    || policy.flag_format() != "@%s"
                    || snapshot.recipe().write_format() != RetainedParamFileFormat::Multiline
                {
                    return None;
                }
                spill = Some((snapshot.recipe(), ends[index], ends[index + 1]));
            }
        }
        let (recipe, argument, end) = spill?;
        let primary = self.outputs().first()?;
        // Canonical Bzlmod repository names use literal '+' separators.
        // Keep the receipt JSON-safe and let execution validate the path.
        if primary.kind() != ActionOutputKind::File
            || primary.path().len() > 1024
            || !primary
                .path()
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_./-+".contains(&byte))
        {
            return None;
        }
        // Multiline retains every word. Execution also charges the @flag
        // and checks the destination against every declared output.
        let mut budget = ExpansionBudget::default();
        budget.charge(argv.len(), 0).ok()?;
        let (path, _) = self.prepare_param_destination("@%s", 0, &mut budget).ok()?;
        let lines = &argv[argument..end];
        if lines.is_empty() || lines.len() > ForcedMultilineParamCommitment::MAX_WORDS {
            return None;
        }
        let (_, size) = recipe.measure_param_lines(lines).ok()?;
        if size > ForcedMultilineParamCommitment::MAX_BYTES {
            return None;
        }
        let mut hash = Sha256::new();
        for line in lines {
            if line.starts_with('@') || line.bytes().any(|byte| matches!(byte, 0 | b'\r' | b'\n')) {
                return None;
            }
            visit_plain_param_line(line, |chunk| hash.update(chunk.as_bytes()));
        }
        let flag = format!("@{path}");
        if argv[..argument]
            .iter()
            .chain(&argv[end..])
            .any(|word| word == &flag)
        {
            return None;
        }
        let argv_sha256 = ForcedMultilineParamCommitment::argv_sha256(
            argv[..argument]
                .iter()
                .map(String::as_str)
                .chain(std::iter::once(flag.as_str()))
                .chain(argv[end..].iter().map(String::as_str)),
        )?;
        Some(ForcedMultilineParamCommitment {
            primary: primary.path().to_owned(),
            path,
            argument,
            digest: format!("{:x}/{size}", hash.finalize()),
            lines: lines.len(),
            argv_sha256,
        })
    }

    /// Expand forced parameter files using Bazel 9.2 CommandLines.expand ordering.
    /// Paths retain Slug-native output spelling. This does not admit execution.
    pub fn expand_forced_param_files(
        &self,
    ) -> Result<ExpandedSpawnCommandLine, SpawnCommandLineError> {
        self.expand_forced_param_files_with_context(&UnsupportedTreeArgsDirectoryContext)
    }
    pub fn expand_forced_param_files_with_context(
        &self,
        context: &dyn ArgsDirectoryContext,
    ) -> Result<ExpandedSpawnCommandLine, SpawnCommandLineError> {
        self.expand_param_files(context, None)
    }

    /// Expand with the configured owner's minimum parameter-file size, using
    /// Slug-native execution paths and the unmapped Bazel 9.2 spill rule.
    pub fn expand_param_files_with_context(
        &self,
        context: &dyn ArgsDirectoryContext,
        min_param_file_size: i32,
    ) -> Result<ExpandedSpawnCommandLine, SpawnCommandLineError> {
        self.expand_param_files(context, Some(min_param_file_size))
    }

    fn expand_param_files(
        &self,
        context: &dyn ArgsDirectoryContext,
        min_param_file_size: Option<i32>,
    ) -> Result<ExpandedSpawnCommandLine, SpawnCommandLineError> {
        let mut output_budget = ExpansionBudget::default();
        let mut temporary_budget = ExpansionBudget::default();
        let mut argv = self
            .invocation()
            .render_prefix_with_budget(&mut output_budget)?;
        let segments = self.command_line().segments();
        let conservative_limit = min_param_file_size.and_then(|limit| {
            let split_overhead =
                (segments.len() + 1).checked_mul(PARAM_FILE_ARG_LENGTH_ESTIMATE)?;
            usize::try_from(limit).ok()?.checked_sub(split_overhead)
        });
        // Each word contributes its byte length plus a separator. Bazel's
        // internal strings store UTF-8 bytes in Latin-1 code units.
        let mut command_length = checked_add(output_budget.bytes(), argv.len())?;
        // Words are prepared once, including each deferred callback. All file
        // content sizes are checked jointly before any file is serialized.
        let mut prepared_files = Vec::new();
        for segment in segments {
            match segment {
                RetainedCommandLineSegment::LiteralRun(values) => {
                    let (words, bytes) = strings_size(values.iter().map(|value| value.as_str()))?;
                    output_budget.charge(words, bytes)?;
                    command_length = checked_add(command_length, checked_add(words, bytes)?)?;
                    argv.extend(values.iter().map(ToString::to_string));
                }
                RetainedCommandLineSegment::ArgsSnapshot(args) => {
                    let recipe = args.recipe();
                    let Some(policy) = args.param_file() else {
                        let rendered = recipe.render_with_budget(context, &mut output_budget)?;
                        let (words, bytes) = strings_size(rendered.iter().map(String::as_str))?;
                        command_length = checked_add(command_length, checked_add(words, bytes)?)?;
                        argv.extend(rendered);
                        continue;
                    };
                    let rendered = if policy.use_always() {
                        None
                    } else {
                        if min_param_file_size.is_none() {
                            return Err(SpawnCommandLineError::ConditionalParamFileUnsupported);
                        }
                        let rendered = recipe.render_with_budget(context, &mut temporary_budget)?;
                        let (words, bytes) = strings_size(rendered.iter().map(String::as_str))?;
                        let tentative = checked_add(command_length, checked_add(words, bytes)?)?;
                        if conservative_limit.is_some_and(|limit| tentative <= limit) {
                            output_budget.charge(words, bytes)?;
                            command_length = tentative;
                            argv.extend(rendered);
                            continue;
                        }
                        Some(rendered)
                    };
                    let (path, flag_size) = self.prepare_param_destination(
                        policy.flag_format(),
                        prepared_files.len(),
                        &mut output_budget,
                    )?;
                    let rendered = match rendered {
                        Some(rendered) => rendered,
                        None => recipe.render_with_budget(context, &mut temporary_budget)?,
                    };
                    let (lines, positional) = recipe.split_virtual_param_file(rendered);
                    let shape = charge_param_payload(
                        recipe.write_format(),
                        lines.iter().map(String::as_str),
                        positional.iter().map(String::as_str),
                        &mut output_budget,
                    )?;
                    command_length = checked_add(command_length, checked_add(flag_size, 1)?)?;
                    command_length = checked_add(
                        command_length,
                        checked_add(shape.positional_words, shape.positional_bytes)?,
                    )?;
                    argv.push(apply_validated_format_sized(
                        policy.flag_format(),
                        &path,
                        flag_size,
                    ));
                    argv.extend(positional);
                    prepared_files.push((path, recipe, lines, shape.file_bytes));
                }
            }
        }
        let param_files = prepared_files
            .into_iter()
            .map(|(path, recipe, lines, bytes)| VirtualParamFile {
                path,
                bytes: recipe.serialize_param_lines(&lines, bytes).into_bytes(),
            })
            .collect();
        Ok(ExpandedSpawnCommandLine { argv, param_files })
    }

    fn prepare_param_destination(
        &self,
        flag_format: &str,
        index: usize,
        budget: &mut ExpansionBudget,
    ) -> Result<(String, usize), SpawnCommandLineError> {
        let primary = self
            .outputs()
            .first()
            .ok_or(SpawnCommandLineError::MissingPrimaryOutput)?;
        if validate_output(primary).is_err() {
            return Err(SpawnCommandLineError::InvalidPrimaryOutput {
                path: primary.path().to_owned(),
            });
        }
        let index_digits = if index == 0 {
            1
        } else {
            index.ilog10() as usize + 1
        };
        let path_size = checked_add(primary.path().len(), checked_add(index_digits, 8)?)?;
        let flag_size = FormatSize::new(flag_format)?.size(path_size)?;
        // The retained path and its argv spelling both belong to
        // the complete expanded consumer output.
        budget.charge(1, checked_add(path_size, flag_size)?)?;
        let path = virtual_param_path(primary.path(), index);
        for output in self.outputs() {
            if paths_conflict(&path, output.path()) {
                return Err(SpawnCommandLineError::OutputConflict {
                    param_path: path,
                    output_path: output.path().to_owned(),
                });
            }
        }
        Ok((path, flag_size))
    }
}

struct ParamPayload {
    lines: usize,
    file_bytes: usize,
    positional_words: usize,
    positional_bytes: usize,
}

fn charge_param_payload<'a>(
    format: RetainedParamFileFormat,
    lines: impl IntoIterator<Item = &'a str>,
    positional: impl IntoIterator<Item = &'a str>,
    budget: &mut ExpansionBudget,
) -> Result<ParamPayload, ArgsExpansionError> {
    let (lines, file_bytes) = param_lines_size(lines, format)?;
    budget.charge(lines, file_bytes)?;
    let (positional_words, positional_bytes) = strings_size(positional)?;
    budget.charge(positional_words, positional_bytes)?;
    Ok(ParamPayload {
        lines,
        file_bytes,
        positional_words,
        positional_bytes,
    })
}

fn virtual_param_path(primary: &str, index: usize) -> String {
    format!("{primary}-{index}.params")
}

fn paths_conflict(left: &str, right: &str) -> bool {
    left == right
        || left
            .strip_prefix(right)
            .is_some_and(|tail| tail.starts_with('/'))
        || right
            .strip_prefix(left)
            .is_some_and(|tail| tail.starts_with('/'))
}

impl From<ArgsExpansionError> for SpawnCommandLineError {
    fn from(error: ArgsExpansionError) -> Self {
        Self::ArgsExpansion(error)
    }
}
