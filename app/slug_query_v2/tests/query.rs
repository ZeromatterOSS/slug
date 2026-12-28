/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

use slug_query_v2::AqueryMnemonicFilter;
use slug_query_v2::AqueryScope;
use slug_query_v2::BinaryOperator;
use slug_query_v2::QueryError;
use slug_query_v2::QueryExpression;
use slug_query_v2::QueryExpressionKind;
use slug_query_v2::QueryFunctionStatus;
use slug_query_v2::SourceSpan;
use slug_query_v2::aquery_expression_spec;
use slug_query_v2::cquery_literals;
use slug_query_v2::loading_query_functions;
use slug_query_v2::validate_cquery_query;
use slug_query_v2::validate_loading_query;

#[test]
fn aquery_scope_accepts_only_literal_or_unbounded_top_level_deps_literal() {
    for (source, scope) in [
        ("//pkg:bin", AqueryScope::Literal),
        ("(//pkg:bin)", AqueryScope::Literal),
        ("deps(//pkg:bin)", AqueryScope::Deps),
        ("deps((//pkg:bin))", AqueryScope::Deps),
    ] {
        let expression = QueryExpression::parse(source).unwrap();
        let spec = aquery_expression_spec(&expression).unwrap();
        assert_eq!(spec.target(), "//pkg:bin");
        assert_eq!(spec.scope(), scope);
        assert!(spec.mnemonic_pattern().is_none());
        assert!(spec.compile_mnemonic_filter().unwrap().is_none());
    }

    for source in [
        "deps(//pkg:bin, 1)",
        "deps(deps(//pkg:bin))",
        "deps(set(//pkg:bin))",
        "kind('rule', //pkg:bin)",
        "//pkg:bin union //pkg:lib",
    ] {
        let expression = QueryExpression::parse(source).unwrap();
        assert!(aquery_expression_spec(&expression).is_err(), "{source}");
    }
}

#[test]
fn aquery_mnemonic_wraps_one_existing_operand_and_keeps_structural_identity() {
    for (source, scope) in [
        ("mnemonic(Rustc, //pkg:bin)", AqueryScope::Literal),
        ("mnemonic('Rustc', deps((//pkg:bin)))", AqueryScope::Deps),
    ] {
        let expression = QueryExpression::parse(source).unwrap();
        let spec = aquery_expression_spec(&expression).unwrap();
        assert_eq!(spec.target(), "//pkg:bin");
        assert_eq!(spec.scope(), scope);
        assert_eq!(spec.mnemonic_pattern(), Some("Rustc"));
        assert!(
            spec.compile_mnemonic_filter()
                .unwrap()
                .unwrap()
                .is_match("Rustc")
        );
    }

    let spec = |source: &str| aquery_expression_spec(&QueryExpression::parse(source).unwrap());
    let left = spec("mnemonic(Rustc, deps(//pkg:bin))").unwrap();
    let right = spec("(mnemonic(\"Rustc\", deps((//pkg:bin))))").unwrap();
    let different = spec("mnemonic(Rust., deps(//pkg:bin))").unwrap();
    assert_eq!(left, right);
    assert_eq!(
        left.compile_mnemonic_filter().unwrap(),
        right.compile_mnemonic_filter().unwrap()
    );
    assert_ne!(left, different);
    assert_ne!(
        left.compile_mnemonic_filter().unwrap(),
        different.compile_mnemonic_filter().unwrap()
    );

    let digits = spec("mnemonic(007, //pkg:bin)").unwrap();
    assert_eq!(digits.mnemonic_pattern(), Some("007"));
    let digits = digits.compile_mnemonic_filter().unwrap().unwrap();
    assert!(digits.is_match("007"));
    assert!(!digits.is_match("7"));

    for source in [
        "mnemonic((Rustc), //pkg:bin)",
        "mnemonic('Rustc')",
        "mnemonic('Rustc', //pkg:bin, //pkg:lib)",
        "mnemonic(deps(//pkg:lib), //pkg:bin)",
        "mnemonic('Rustc', deps(//pkg:bin, 1))",
        "mnemonic('Rustc', //pkg:bin union //pkg:lib)",
        "deps(mnemonic('Rustc', //pkg:bin))",
        "mnemonic('Rustc', mnemonic('Rustc', //pkg:bin))",
    ] {
        let result = QueryExpression::parse(source)
            .and_then(|expression| aquery_expression_spec(&expression));
        assert!(result.is_err(), "{source}");
    }
}

fn compile_aquery_mnemonic(
    pattern: &str,
) -> Result<AqueryMnemonicFilter, slug_query_v2::QueryParseError> {
    let expression = QueryExpression::parse(&format!("mnemonic('{pattern}', //pkg:bin)")).unwrap();
    aquery_expression_spec(&expression)?
        .compile_mnemonic_filter()
        .map(|filter| filter.unwrap())
}

#[test]
fn aquery_mnemonic_matches_the_whole_string_with_inline_flags_and_comments() {
    for (pattern, matches, misses) in [
        ("a|ab", "ab", "xab"),
        ("a", "a", "ab"),
        ("(?x) a | ab # EOF comment", "ab", "ab "),
        ("(?x: a | ab)#literal", "ab#literal", "ab"),
        ("(?m)a$", "a", "a\n"),
    ] {
        let filter = compile_aquery_mnemonic(pattern).unwrap();
        assert!(
            filter.is_match(matches),
            "{pattern:?} must match {matches:?}"
        );
        assert!(
            !filter.is_match(misses),
            "{pattern:?} must refuse {misses:?}"
        );
    }
}

#[test]
fn aquery_mnemonic_uses_shared_regex_limits_and_reports_pattern_span() {
    let exact = "a".repeat(4096);
    assert!(compile_aquery_mnemonic(&exact).unwrap().is_match(&exact));

    let oversized = "a".repeat(4097);
    let nested = format!("{}a{}", "(".repeat(129), ")".repeat(129));
    for (pattern, message) in [
        (
            oversized.as_str(),
            "Slug regex resource limit exceeded: pattern is longer than 4096 bytes",
        ),
        (
            "(?:a|b){100000}",
            "Slug regex resource limit exceeded: compiled program is larger than 1048576 bytes",
        ),
        (
            nested.as_str(),
            "invalid Slug regex: unsupported or malformed syntax",
        ),
        ("(", "invalid Slug regex: unsupported or malformed syntax"),
    ] {
        let error = compile_aquery_mnemonic(pattern).unwrap_err();
        assert_eq!(error.message, message);
        assert_eq!(
            error.span,
            SourceSpan {
                start: 9,
                end: 11 + pattern.len(),
            }
        );
    }
}

// Bazel 9.2 QueryParser.java: all binary operators have equal precedence and
// are left-associative. QueryParserTest.testMultipleBinaryOperatorParsing
// covers the corresponding nested shape.
#[test]
fn parser_retains_bazel_left_associative_shape_and_source_spans() {
    let expression = QueryExpression::parse("a union b except c").unwrap();
    assert_eq!(expression.span, SourceSpan { start: 0, end: 18 });
    let QueryExpressionKind::BinaryOpSequence { left, operations } = expression.kind else {
        panic!("expected binary sequence");
    };
    assert!(matches!(left.kind, QueryExpressionKind::TargetLiteral(_)));
    assert_eq!(operations.len(), 2);
    assert_eq!(operations[0].0, BinaryOperator::Union);
    assert_eq!(operations[1].0, BinaryOperator::Except);
    assert_eq!(operations[1].1.span, SourceSpan { start: 17, end: 18 });
}

#[test]
fn parser_keeps_plus_in_canonical_labels_and_preserves_union() {
    const CRATE: &str =
        "@@rules_rust++crate+slug_crates__sorted_vector_map-0.2.1//:sorted_vector_map";
    let source = format!("set({CRATE} @@rules_rust+//:root) + @foo+@bar");
    let expression = QueryExpression::parse(&source).unwrap();
    let QueryExpressionKind::BinaryOpSequence { left, operations } = expression.kind else {
        panic!("expected a union sequence");
    };
    let QueryExpressionKind::Set(values) = left.kind else {
        panic!("expected a set of canonical labels");
    };
    assert_eq!(values[0].value, CRATE);
    assert_eq!(values[1].value, "@@rules_rust+//:root");
    assert_eq!(operations.len(), 2);
    for ((operator, operand), expected) in operations.iter().zip(["@foo", "@bar"]) {
        assert_eq!(*operator, BinaryOperator::Union);
        assert!(
            matches!(&operand.kind, QueryExpressionKind::TargetLiteral(value) if value == expected)
        );
    }
    let expression = QueryExpression::parse(CRATE).unwrap();
    assert_eq!(cquery_literals(&expression), [CRATE]);
}

// Bazel 9.2 QueryParser.java grammar plus QueryParserTest target/set cases.
#[test]
fn parser_accepts_generic_calls_let_parentheses_and_space_separated_set() {
    let expression =
        QueryExpression::parse("let x = set(//pkg:bin //pkg:lib) in (unknown($x, 1))").unwrap();
    let QueryExpressionKind::Let { name, body, .. } = expression.kind else {
        panic!("expected let");
    };
    assert_eq!(name.value, "x");
    let QueryExpressionKind::Function { name, args } = body.kind else {
        panic!("expected generic function");
    };
    assert_eq!(name.value, "unknown");
    assert_eq!(args.len(), 2);
}

#[test]
fn cquery_validator_tracks_lexical_let_bindings_and_whitelists_deps_filter_some_siblings_visible_loading_files_executables_and_kind()
 {
    for source in [
        "deps(//pkg:bin)",
        "deps(//pkg:bin, 0)",
        "deps(//pkg:bin, 2147483647)",
        "rdeps(deps(//pkg:root), //pkg:bin)",
        "rdeps(deps(//pkg:root), //pkg:bin, 0)",
        "rdeps(deps(//pkg:root), //pkg:bin, '-1')",
        "rdeps(deps(//pkg:root), //pkg:bin, '-2147483648')",
        "rdeps(deps(//pkg:root), //pkg:bin, 2147483647)",
        "rdeps(deps(//pkg:root, 0), //pkg:bin)",
        "rdeps(deps(//pkg:root, 1), //pkg:bin, 0)",
        "rdeps(deps(//pkg:root, 2), //pkg:bin, 1)",
        "rdeps(deps(//pkg:root, 2147483647), //pkg:bin, 2147483647)",
        "rdeps(//pkg:root, //pkg:bin)",
        "rdeps(//pkg:root, //pkg:bin, 0)",
        "rdeps(//pkg:root, //pkg:bin, '-1')",
        "rdeps(//pkg:root, //pkg:bin, '-2147483648')",
        "rdeps(//pkg:root, //pkg:bin, 2147483647)",
        "filter('bin$', rdeps(//pkg:root, //pkg:bin))",
        "filter('bin$', rdeps(//pkg:root, //pkg:bin, 0))",
        "filter('bin$', rdeps(//pkg:root, //pkg:bin, '-2147483648'))",
        "filter('bin$', rdeps(//pkg:root, //pkg:bin, 2147483647))",
        "executables(rdeps(//pkg:root, //pkg:bin))",
        "executables(rdeps(//pkg:root, //pkg:bin, 0))",
        "executables(rdeps(//pkg:root, //pkg:bin, '-2147483648'))",
        "executables(rdeps(//pkg:root, //pkg:bin, 2147483647))",
        "kind('rule', rdeps(//pkg:root, //pkg:bin))",
        "kind('rule', rdeps(//pkg:root, //pkg:bin, 0))",
        "kind('rule', rdeps(//pkg:root, //pkg:bin, '-2147483648'))",
        "kind('rule', rdeps(//pkg:root, //pkg:bin, 2147483647))",
        "executables(deps(//pkg:bin))",
        "executables(deps(//pkg:bin, 2))",
        "filter('^//pkg:bin$', deps(//pkg:bin))",
        "filter('^//pkg:bin$', deps(//pkg:bin, 2))",
        "filter('bin$', executables(deps(//pkg:bin)))",
        "filter('bin$', executables(deps(//pkg:bin, 2147483647)))",
        "kind('rule$', deps(//pkg:bin))",
        "kind('source file', deps(//pkg:bin, 2))",
        "filter('bin$', kind('rule$', deps(//pkg:bin)))",
        "filter('bin$', kind('rule$', deps(//pkg:bin, 2147483647)))",
        "let x = set() in $x",
        "let x = //pkg:bin in let x = $x in $x",
        "let x = //pkg:bin in (let x = //pkg:lib in $x) union $x",
        "filter('^//pkg:bin$', let x = set(//pkg:bin //pkg:lib) in $x)",
        "filter('(', filter('^//pkg:', set(//pkg:bin //pkg:lib)))",
        "some(let x = set(//pkg:bin //pkg:lib) in filter('^//pkg:', $x))",
        "some(set(//pkg:bin //pkg:lib), '-2147483648')",
        "siblings(let x = set(//pkg:bin //pkg:lib) in filter('^//pkg:', $x))",
        "visible(set(//pkg:caller), let x = set(//pkg:bin //pkg:lib) in filter('^//pkg:', $x))",
        "buildfiles(let x = set(//pkg:bin //pkg:lib) in $x)",
        "loadfiles(filter('^//pkg:', //pkg:bin))",
        "executables(let x = set(//pkg:bin //pkg:lib) in some($x))",
        "executables(executables(filter('^//pkg:', //pkg:bin)))",
        "kind('^exec_rule rule$', executables(let x = //pkg:bin in $x))",
    ] {
        validate_cquery_query(&QueryExpression::parse(source).unwrap()).unwrap();
    }

    for source in [
        "deps()",
        "deps(//pkg:bin, 0, 1)",
        "deps(set(//pkg:bin))",
        "deps(let x = //pkg:bin in $x)",
        "deps($x)",
        "deps(//pkg:bin union //pkg:lib)",
        "deps(//pkg:bin, '-1')",
        "deps(//pkg:bin, 2147483648)",
        "rdeps(deps(//pkg:root, '-1'), //pkg:bin)",
        "rdeps(deps(//pkg:root, 2147483648), //pkg:bin)",
        "rdeps(deps(//pkg:root), //pkg:bin, 1, 2)",
        "rdeps(deps(//pkg:root), //pkg:bin, 2147483648)",
        "rdeps(deps(//pkg:root), //pkg:bin, '-2147483649')",
        "rdeps(set(//pkg:root), //pkg:bin)",
        "rdeps(executables(//pkg:root), //pkg:bin)",
        "rdeps(//pkg:root union //pkg:other, //pkg:bin)",
        "let universe = //pkg:root in rdeps($universe, //pkg:bin)",
        "rdeps(deps(//pkg:root), set(//pkg:bin))",
        "filter('bin', rdeps(deps(//pkg:root), //pkg:bin))",
        "filter('bin', rdeps(set(//pkg:root), //pkg:bin))",
        "filter('bin', rdeps($universe, //pkg:bin))",
        "filter('bin', rdeps(//pkg:root, set(//pkg:bin)))",
        "filter('bin', rdeps(//pkg:root, //pkg:bin, 1, 2))",
        "filter('bin', filter('bin', rdeps(//pkg:root, //pkg:bin)))",
        "kind('rule', rdeps(deps(//pkg:root), //pkg:bin))",
        "kind('rule', rdeps(set(//pkg:root), //pkg:bin))",
        "kind('rule', rdeps($universe, //pkg:bin))",
        "kind('rule', rdeps(//pkg:root, set(//pkg:bin)))",
        "kind('rule', rdeps(//pkg:root, //pkg:bin, 1, 2))",
        "kind('rule', kind('rule', rdeps(//pkg:root, //pkg:bin)))",
        "executables(rdeps(deps(//pkg:root), //pkg:bin))",
        "executables(rdeps(set(//pkg:root), //pkg:bin))",
        "executables(rdeps($universe, //pkg:bin))",
        "executables(rdeps(//pkg:root, set(//pkg:bin)))",
        "executables(rdeps(//pkg:root, //pkg:bin, 1, 2))",
        "executables(executables(rdeps(//pkg:root, //pkg:bin)))",
        "filter('bin', executables(rdeps(//pkg:root, //pkg:bin)))",
        "rdeps(deps(//pkg:root), //pkg:bin) union //pkg:other",
        "filter('bin', deps(set(//pkg:bin)))",
        "filter('bin', deps(//pkg:bin), //pkg:lib)",
        "filter('bin', kind('rule', deps(set(//pkg:bin))))",
        "kind('rule', filter('bin', deps(//pkg:bin)))",
        "executables(filter('bin', kind('rule', deps(//pkg:bin))))",
        "filter('bin', executables(executables(deps(//pkg:bin))))",
        "executables(filter('bin', deps(//pkg:bin)))",
        "executables(deps(set(//pkg:bin)))",
        "executables(executables(deps(//pkg:bin)))",
        "executables(deps(//pkg:bin), //pkg:lib)",
        "kind('rule', deps(set(//pkg:bin)))",
        "kind('rule', executables(deps(//pkg:bin)))",
        "$x",
        "let x = set() in $y",
        "let x = $x in //pkg:bin",
        "set($x)",
        "filter()",
        "filter(//pkg:bin)",
        "filter(set(//pkg:bin), //pkg:bin)",
        "some()",
        "some(//pkg:bin, //pkg:lib)",
        "some(//pkg:bin, 2147483648)",
        "siblings()",
        "siblings(//pkg:bin, //pkg:lib)",
        "visible()",
        "visible(//pkg:caller)",
        "visible(//pkg:caller, //pkg:bin, //pkg:lib)",
        "buildfiles()",
        "buildfiles(//pkg:bin, //pkg:lib)",
        "loadfiles()",
        "loadfiles(//pkg:bin, //pkg:lib)",
        "executables()",
        "executables(//pkg:bin, //pkg:lib)",
        "kind()",
        "kind(rule)",
        "kind(set(//pkg:bin), //pkg:bin)",
        "kind(rule, //pkg:bin, //pkg:lib)",
    ] {
        let error = validate_cquery_query(&QueryExpression::parse(source).unwrap())
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("undefined query variable")
                || error.contains("concrete target literals")
                || error.contains("arguments to function 'filter'")
                || error.contains("arguments to function 'deps'")
                || error.contains("cquery deps()")
                || error.contains("cquery rdeps()")
                || error.contains("arguments to function 'rdeps'")
                || error.contains("top-level cquery expression")
                || error.contains("arguments to function 'some'")
                || error.contains("arguments to function 'siblings'")
                || error.contains("arguments to function 'visible'")
                || error.contains("arguments to function 'buildfiles'")
                || error.contains("arguments to function 'loadfiles'")
                || error.contains("arguments to function 'executables'")
                || error.contains("arguments to function 'kind'")
                || error.contains("expected an integer literal")
                || error.contains("must be a word")
                || error.contains("not supported by this cquery"),
            "{source}: {error}"
        );
    }

    assert!(
        validate_cquery_query(&QueryExpression::parse("filter('(', //pkg:bin)").unwrap()).is_ok()
    );
    assert_eq!(
        cquery_literals(
            &QueryExpression::parse(
                "some(filter('^//pkg:', let x = //pkg:bin in $x union //pkg:lib), 2)"
            )
            .unwrap()
        ),
        ["//pkg:bin", "//pkg:lib"]
    );
}

#[test]
fn cquery_deps_spec_and_literal_collection_only_admit_the_top_level_concrete_operand() {
    let expression = QueryExpression::parse("deps(//pkg:bin, 2)").unwrap();
    validate_cquery_query(&expression).unwrap();
    let spec = expression.cquery_deps_spec().expect("validated deps spec");
    assert_eq!(spec.target(), "//pkg:bin");
    assert_eq!(spec.depth(), Some(2));
    assert_eq!(cquery_literals(&expression), ["//pkg:bin"]);

    let rdeps = QueryExpression::parse("rdeps(deps(//pkg:root), //pkg:bin)").unwrap();
    validate_cquery_query(&rdeps).unwrap();
    let universe = rdeps.cquery_preactivation_deps_spec().unwrap();
    assert_eq!((universe.target(), universe.depth()), ("//pkg:root", None));
    assert_eq!(cquery_literals(&rdeps), ["//pkg:root"]);
    assert_eq!(rdeps.cquery_rdeps_seed(), Some("//pkg:bin"));
    let direct = QueryExpression::parse("rdeps(//pkg:root, //pkg:bin)").unwrap();
    validate_cquery_query(&direct).unwrap();
    assert_eq!(
        direct.cquery_preactivation_deps_spec(),
        rdeps.cquery_preactivation_deps_spec()
    );
    assert_eq!(cquery_literals(&direct), ["//pkg:root"]);
    assert_eq!(direct.cquery_rdeps_seed(), Some("//pkg:bin"));
    let filtered =
        QueryExpression::parse("filter('bin$', rdeps(//pkg:root, //pkg:bin, 1))").unwrap();
    validate_cquery_query(&filtered).unwrap();
    assert_eq!(
        filtered.cquery_preactivation_deps_spec(),
        direct.cquery_preactivation_deps_spec()
    );
    assert_eq!(cquery_literals(&filtered), ["//pkg:root"]);
    assert_eq!(filtered.cquery_rdeps_seed(), Some("//pkg:bin"));
    let executables =
        QueryExpression::parse("executables(rdeps(//pkg:root, //pkg:bin, 1))").unwrap();
    validate_cquery_query(&executables).unwrap();
    assert_eq!(
        executables.cquery_preactivation_deps_spec(),
        direct.cquery_preactivation_deps_spec()
    );
    assert_eq!(cquery_literals(&executables), ["//pkg:root"]);
    assert_eq!(executables.cquery_rdeps_seed(), Some("//pkg:bin"));
    let kind = QueryExpression::parse("kind('rule', rdeps(//pkg:root, //pkg:bin, 1))").unwrap();
    validate_cquery_query(&kind).unwrap();
    assert_eq!(
        kind.cquery_preactivation_deps_spec(),
        direct.cquery_preactivation_deps_spec()
    );
    assert_eq!(cquery_literals(&kind), ["//pkg:root"]);
    assert_eq!(kind.cquery_rdeps_seed(), Some("//pkg:bin"));
    let bounded =
        QueryExpression::parse("rdeps(deps(//pkg:root, 2), //pkg:bin, '-2147483648')").unwrap();
    validate_cquery_query(&bounded).unwrap();
    let universe = bounded.cquery_preactivation_deps_spec().unwrap();
    assert_eq!((universe.target(), universe.depth()), ("//pkg:root", None));
    assert_eq!(cquery_literals(&bounded), ["//pkg:root"]);
    assert_eq!(bounded.cquery_rdeps_seed(), Some("//pkg:bin"));

    let wrapped = QueryExpression::parse("executables(deps(//pkg:bin, 2))").unwrap();
    validate_cquery_query(&wrapped).unwrap();
    assert!(wrapped.cquery_deps_spec().is_none());
    let spec = wrapped
        .cquery_preactivation_deps_spec()
        .expect("validated wrapped deps spec");
    assert_eq!(spec.target(), "//pkg:bin");
    assert_eq!(spec.depth(), Some(2));
    assert_eq!(cquery_literals(&wrapped), ["//pkg:bin"]);

    let filtered = QueryExpression::parse("filter('bin', deps(//pkg:bin, 1))").unwrap();
    validate_cquery_query(&filtered).unwrap();
    assert!(filtered.cquery_deps_spec().is_none());
    let spec = filtered
        .cquery_preactivation_deps_spec()
        .expect("validated filtered deps spec");
    assert_eq!(spec.target(), "//pkg:bin");
    assert_eq!(spec.depth(), Some(1));
    assert_eq!(cquery_literals(&filtered), ["//pkg:bin"]);

    let kind = QueryExpression::parse("kind('rule$', deps(//pkg:bin, 2147483647))").unwrap();
    validate_cquery_query(&kind).unwrap();
    assert!(kind.cquery_deps_spec().is_none());
    let spec = kind
        .cquery_preactivation_deps_spec()
        .expect("validated kind deps spec");
    assert_eq!(spec.target(), "//pkg:bin");
    assert_eq!(spec.depth(), Some(i32::MAX));
    assert_eq!(cquery_literals(&kind), ["//pkg:bin"]);

    let chained =
        QueryExpression::parse("filter('bin$', executables(deps(//pkg:bin, 2147483647)))").unwrap();
    validate_cquery_query(&chained).unwrap();
    assert!(chained.cquery_deps_spec().is_none());
    let spec = chained
        .cquery_preactivation_deps_spec()
        .expect("validated chained deps spec");
    assert_eq!(spec.target(), "//pkg:bin");
    assert_eq!(spec.depth(), Some(i32::MAX));
    assert_eq!(cquery_literals(&chained), ["//pkg:bin"]);

    let named_kind =
        QueryExpression::parse("filter('bin$', kind('rule$', deps(//pkg:bin, 2147483647)))")
            .unwrap();
    validate_cquery_query(&named_kind).unwrap();
    assert!(named_kind.cquery_deps_spec().is_none());
    let spec = named_kind
        .cquery_preactivation_deps_spec()
        .expect("validated named-kind deps spec");
    assert_eq!((spec.target(), spec.depth()), ("//pkg:bin", Some(i32::MAX)));
    assert_eq!(cquery_literals(&named_kind), ["//pkg:bin"]);

    for expression in [
        "deps(set(//pkg:bin))",
        "deps(//pkg:bin, '-1')",
        "filter('bin', deps(set(//pkg:bin)))",
    ] {
        let expression = QueryExpression::parse(expression).unwrap();
        assert!(expression.cquery_deps_spec().is_none());
        assert!(expression.cquery_preactivation_deps_spec().is_none());
    }

    let malformed = QueryExpression::parse("executables(deps(), //pkg:extra)").unwrap();
    assert!(
        validate_cquery_query(&malformed)
            .unwrap_err()
            .to_string()
            .starts_with("too many arguments to function 'executables'")
    );
    let malformed = QueryExpression::parse("filter(set(), deps())").unwrap();
    assert!(malformed.cquery_preactivation_deps_spec().is_none());
    assert!(
        validate_cquery_query(&malformed)
            .unwrap_err()
            .to_string()
            .contains("argument 1 to function 'filter' must be a word")
    );
    let malformed = QueryExpression::parse("filter('bin', deps(), //pkg:extra)").unwrap();
    assert!(
        validate_cquery_query(&malformed)
            .unwrap_err()
            .to_string()
            .starts_with("too many arguments to function 'filter'")
    );
    let malformed = QueryExpression::parse("kind(set(), deps())").unwrap();
    assert!(malformed.cquery_preactivation_deps_spec().is_none());
    assert!(
        validate_cquery_query(&malformed)
            .unwrap_err()
            .to_string()
            .contains("argument 1 to function 'kind' must be a word")
    );
    let malformed = QueryExpression::parse("kind('rule', deps(), //pkg:extra)").unwrap();
    assert!(
        validate_cquery_query(&malformed)
            .unwrap_err()
            .to_string()
            .starts_with("too many arguments to function 'kind'")
    );
    for (source, expected) in [
        (
            "filter(set(), executables(deps()))",
            "argument 1 to function 'filter' must be a word",
        ),
        (
            "filter('bin', executables(deps()), //pkg:extra)",
            "too many arguments to function 'filter'",
        ),
        (
            "filter('bin', executables(deps(), //pkg:extra))",
            "too many arguments to function 'executables'",
        ),
        (
            "filter('bin', executables(deps()))",
            "too few arguments to function 'deps'",
        ),
        (
            "filter(set(), kind(set(), deps()))",
            "argument 1 to function 'filter' must be a word",
        ),
        (
            "filter('bin', kind(set(), deps()))",
            "argument 1 to function 'kind' must be a word",
        ),
        (
            "filter('bin', kind('rule', deps()))",
            "too few arguments to function 'deps'",
        ),
    ] {
        let malformed = QueryExpression::parse(source).unwrap();
        assert!(malformed.cquery_preactivation_deps_spec().is_none());
        assert!(
            validate_cquery_query(&malformed)
                .unwrap_err()
                .to_string()
                .starts_with(expected),
            "{source}"
        );
    }
}

#[test]
fn cquery_literals_traverse_visible_loading_files_siblings_executables_and_kind_only_through_their_operands()
 {
    let expression = QueryExpression::parse(
        "visible(buildfiles(siblings(kind('rule$', executables(let x = set(//pkg:bin //pkg:lib) in some($x))))), loadfiles(set(//pkg:other //pkg:last)))",
    )
    .unwrap();
    assert_eq!(
        cquery_literals(&expression),
        ["//pkg:bin", "//pkg:lib", "//pkg:other", "//pkg:last"]
    );
}

// QueryEnvironment.DEFAULT_QUERY_FUNCTIONS at Bazel 9.2 is the loading-query
// registry source of truth. Loading-file provenance activates
// buildfiles/loadfiles, retained attribute metadata activates labels, and the
// retained rule capability activates executables and tests; attr/filter/kind
// use the accepted Rust-native regex contract.
#[test]
fn registry_rejects_unknown_and_validates_implemented_signatures() {
    assert_eq!(loading_query_functions().len(), 16);
    assert_eq!(
        loading_query_functions()
            .iter()
            .filter(|function| function.status == QueryFunctionStatus::Implemented)
            .map(|function| function.name)
            .collect::<Vec<_>>(),
        [
            "allpaths",
            "attr",
            "buildfiles",
            "deps",
            "executables",
            "filter",
            "kind",
            "labels",
            "loadfiles",
            "rdeps",
            "same_pkg_direct_rdeps",
            "siblings",
            "some",
            "somepath",
            "tests",
            "visible",
        ]
    );

    let unknown = QueryExpression::parse("not_a_bazel_query_function(//pkg:bin)").unwrap();
    assert!(
        validate_loading_query(&unknown)
            .unwrap_err()
            .to_string()
            .contains("unknown function 'not_a_bazel_query_function'")
    );
    let wrong = QueryExpression::parse("deps(//pkg:bin, 1, 2)").unwrap();
    assert!(
        validate_loading_query(&wrong)
            .unwrap_err()
            .to_string()
            .contains("too many arguments to function 'deps'")
    );
    validate_loading_query(&QueryExpression::parse("deps(//pkg:bin, 2)").unwrap()).unwrap();
    validate_loading_query(&QueryExpression::parse("executables(//pkg:bin)").unwrap()).unwrap();
    validate_loading_query(&QueryExpression::parse("attr(name, pattern, //pkg:bin)").unwrap())
        .unwrap();
    validate_loading_query(&QueryExpression::parse("filter(bin, //pkg:bin)").unwrap()).unwrap();
    validate_loading_query(&QueryExpression::parse("kind(rule, //pkg:bin)").unwrap()).unwrap();
    validate_loading_query(&QueryExpression::parse("labels(srcs, //pkg:bin)").unwrap()).unwrap();
    validate_loading_query(
        &QueryExpression::parse("rdeps(//tree/..., //tree/left:leaf, 2)").unwrap(),
    )
    .unwrap();
    validate_loading_query(
        &QueryExpression::parse("same_pkg_direct_rdeps(//tree/left:leaf)").unwrap(),
    )
    .unwrap();
    validate_loading_query(&QueryExpression::parse("siblings(//pkg:bin)").unwrap()).unwrap();
    validate_loading_query(
        &QueryExpression::parse("allpaths(//:linear_start, //:linear_end)").unwrap(),
    )
    .unwrap();
    validate_loading_query(
        &QueryExpression::parse("somepath(//:linear_start, //:linear_end)").unwrap(),
    )
    .unwrap();
    validate_loading_query(&QueryExpression::parse("some(//:single, '-1')").unwrap()).unwrap();
    validate_loading_query(&QueryExpression::parse("tests(//pkg:suite)").unwrap()).unwrap();
    validate_loading_query(&QueryExpression::parse("buildfiles(//pkg:bin)").unwrap()).unwrap();
    validate_loading_query(&QueryExpression::parse("loadfiles(//pkg:bin)").unwrap()).unwrap();
    validate_loading_query(
        &QueryExpression::parse("visible(//viewer:caller, //owner:target)").unwrap(),
    )
    .unwrap();
    assert_eq!(
        loading_query_functions()
            .iter()
            .filter(|function| function.status == QueryFunctionStatus::Deferred)
            .count(),
        0
    );
}

#[test]
fn signed_java_integer_slots_validate_without_narrowing_expression_integers() {
    for source in [
        "some(//:single, 2147483647)",
        "some(//:single, '-2147483648')",
        "deps(//:depth_root, '-1')",
        "rdeps(//..., //:depth_child, '-2147483648')",
        "some(2147483648)",
    ] {
        validate_loading_query(&QueryExpression::parse(source).unwrap()).unwrap();
    }

    for (source, raw) in [
        ("some(//:single, 2147483648)", "2147483648"),
        ("some(//:single, '-2147483649')", "-2147483649"),
        ("some(//:single, 2_147_483_647)", "2_147_483_647"),
        ("some(//:single, nope)", "nope"),
        ("deps(//:depth_root, 2147483648)", "2147483648"),
    ] {
        let error = validate_loading_query(&QueryExpression::parse(source).unwrap())
            .unwrap_err()
            .to_string();
        assert!(
            error.contains(&format!("expected an integer literal: '{raw}'")),
            "{source}: {error}"
        );
    }
    for raw in ["2147483648", "'-2147483649'"] {
        let source = format!("rdeps(deps(//:root), //:seed, {raw})");
        let error = validate_cquery_query(&QueryExpression::parse(&source).unwrap())
            .unwrap_err()
            .to_string();
        assert!(error.contains(&format!(
            "expected an integer literal: '{}'",
            raw.trim_matches('\'')
        )));
    }
    let inner = QueryExpression::parse("rdeps(deps(//:root, '-1'), //:seed, 0)").unwrap();
    assert!(
        validate_cquery_query(&inner)
            .unwrap_err()
            .to_string()
            .contains("must be nonnegative")
    );
    let outer_first =
        QueryExpression::parse("rdeps(deps(//:root, '-1'), //:seed, 2147483648)").unwrap();
    assert!(
        validate_cquery_query(&outer_first)
            .unwrap_err()
            .to_string()
            .contains("2147483648")
    );

    let error = QueryExpression::parse("some(//:single, -1)").unwrap_err();
    assert_eq!(error.span, SourceSpan { start: 19, end: 19 });
    assert_eq!(error.to_string(), "syntax error at '- 1 )' at bytes 19..19");
    assert_eq!(
        QueryExpression::parse("some(//:single, '-1')")
            .unwrap()
            .to_string(),
        "some(//:single, -1)"
    );
    for (source, tokens) in [
        ("some(//:single, -1foo)", "- 1foo )"),
        ("some(//:single, -1, 2)", "- 1 ,"),
        ("some(//:single, -1 union //:other)", "- 1 union"),
        ("some(//:single, -1é)", "- 1é )"),
        ("some(//:single, -1 é)", "- 1 é"),
        ("some(//:single, -1~foo)", "- 1~foo )"),
        ("some(//:single, -1[abc])", "- 1[abc] )"),
        ("some(//:single, -1#foo)", "- 1 #foo"),
        ("some(//:single, -1%foo)", "- 1 %foo"),
    ] {
        assert!(
            QueryExpression::parse(source)
                .unwrap_err()
                .to_string()
                .contains(&format!("syntax error at '{tokens}'")),
            "{source}"
        );
    }
}

#[test]
fn query_error_evaluation_classification_is_narrow() {
    assert!(QueryError::evaluation("selection is empty").is_evaluation_failure());
    assert!(!QueryError::syntax("bad query").is_evaluation_failure());
    assert!(!QueryError::package_loading("bad package").is_evaluation_failure());
}

#[test]
fn top_level_somepath_recognition_is_narrow_and_parentheses_lower_away() {
    for source in [
        "somepath(//:linear_start, //:linear_end)",
        "(somepath(//:linear_start, //:linear_end))",
        "((somepath(//:linear_start, //:linear_end)))",
    ] {
        assert!(
            QueryExpression::parse(source)
                .unwrap()
                .is_top_level_somepath(),
            "{source}"
        );
    }
    for source in [
        "somepath(//:linear_start, //:linear_end) union //:disconnected",
        "somepath(//:linear_start, //:linear_end) intersect set(//:linear_start //:linear_end)",
        "somepath(//:linear_start, //:linear_end) except //:linear_mid",
        "let p = somepath(//:linear_start, //:linear_end) in $p",
        "allpaths(//:linear_start, //:linear_end)",
    ] {
        assert!(
            !QueryExpression::parse(source)
                .unwrap()
                .is_top_level_somepath(),
            "{source}"
        );
    }
}

#[test]
fn parser_reports_bazel_premature_end_diagnostic_with_a_span() {
    let error = QueryExpression::parse("deps(//pkg:bin").unwrap_err();
    assert!(error.message.contains("premature end of input"));
    assert_eq!(error.span, SourceSpan { start: 14, end: 14 });
}
