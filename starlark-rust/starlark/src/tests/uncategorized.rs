/*
 * Copyright 2018 The Starlark in Rust Authors.
 * Copyright (c) Facebook, Inc. and its affiliates.
 *
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 *
 *     https://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */

use std::cell::RefCell;
use std::fmt::Write;

use allocative::Allocative;
use anyhow::Context;
use derive_more::Display;
use starlark_derive::starlark_module;
use starlark_derive::starlark_value;
use starlark_syntax::golden_test_template::golden_test_template;

use crate as starlark;
use crate::any::ProvidesStaticType;
use crate::assert;
use crate::assert::Assert;
use crate::collections::SmallMap;
use crate::environment::Globals;
use crate::environment::GlobalsBuilder;
use crate::environment::Module;
use crate::eval::Evaluator;
use crate::eval::compiler::def::FrozenDef;
use crate::starlark_simple_value;
use crate::syntax::AstModule;
use crate::syntax::Dialect;
use crate::tests::util::trim_rust_backtrace;
use crate::values::Freeze;
use crate::values::FreezeResult;
use crate::values::Freezer;
use crate::values::Heap;
use crate::values::NoSerialize;
use crate::values::StarlarkValue;
use crate::values::Trace;
use crate::values::UnpackValue;
use crate::values::Value;
use crate::values::list_or_tuple::UnpackListOrTuple;
use crate::values::none::NoneType;

#[test]
fn alias_test() {
    assert::is_true(
        r#"
a = [1, 2, 3]
b = a
a[2] = 0
a == [1, 2, 0] and b == [1, 2, 0]
"#,
    )
}

#[test]
fn test_bad_break() {
    assert::fails("break", &["break", "outside of", "loop"]);
    assert::fails(
        "def foo(x):\n  if 1:\n    break",
        &["break", "outside of", "loop"],
    );
    assert::fails(
        "def foo(x):\n  if 1:\n    continue",
        &["continue", "outside of", "loop"],
    );
    assert::fail(
        "
def foo(x):
    for y in x:
        def bar(y):
            continue",
        "outside of",
    );
    assert::fail("return 1", "outside of a `def`");
    assert::fail("for x in []:\n  return 1", "outside of a `def`");
}

#[test]
fn test_tabs_fail() {
    let a = Assert::new();
    a.fail("def f():\n\tpass", "Parse error");
    a.fail("def f():\n x\t=3", "Parse error");
}

#[test]
fn test_top_level_statements() {
    assert::pass(
        r#"
j = 0
for i in range(10):
    if i % 2 == 0:
        j += i
assert_eq(j, 20)
"#,
    );
}

#[test]
fn test_compiled_literals() {
    assert::pass(
        r#"
direct: dict = {"first": 1, "second": 2}
assert_eq(list(direct.items()), [("first", 1), ("second", 2)])
direct["first"] = 3
direct["third"] = 4
assert_eq(list(direct.items()), [("first", 3), ("second", 2), ("third", 4)])
empty = {}
empty["added"] = 5
assert_eq(empty, {"added": 5})
events = []
def record(value):
    events.append(value)
    return value
mixed = {record("key1"): record("value1"), record("key2"): record("value2")}
assert_eq(events, ["key1", "value1", "key2", "value2"])
assert_eq(list(mixed.items()), [("key1", "value1"), ("key2", "value2")])
"#,
    );
    assert::fails("d = {42: 2, 42: 3}", &["key repeated", "42"]);
    assert::is_true(
        "
def f():
    return [[]]
y = f()
y.append(1)
y == [[],1]",
    );
    assert::is_true(
        "
def f():
    return {1:2}
y = f()
y[3] = 4
y == {1:2, 3:4}",
    );
    let mut a = Assert::new();
    let module = a.module(
        "constant_dict.star",
        r#"
def make():
    return {"first": 1, ("tuple", 2): "last"}
"#,
    );
    let make = module.get("make").unwrap().downcast::<FrozenDef>().unwrap();
    let dump = make.bc().dump_debug();
    let instruction = dump
        .lines()
        .find(|line| line.contains("DictOfConsts"))
        .expect("frozen function must retain constant dictionary bytecode");
    assert!(instruction.contains(r#" {"first": 1, ("tuple", 2): "last"}"#));
    a.pass(
        r#"
load("constant_dict.star", "make")
first = make()
second = make()
first["first"] = 99
first[("tuple", 2)] = "changed"
first["added"] = 3
third = make()
expected = [("first", 1), (("tuple", 2), "last")]
assert_eq(list(second.items()), expected)
assert_eq(list(third.items()), expected)
assert_eq(list(first.items()), [("first", 99), (("tuple", 2), "changed"), ("added", 3)])
"#,
    );
    use std::hash::Hasher;
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;

    use crate::collections::StarlarkHasher;
    use crate::values::ValueLike;
    use crate::values::dict::DictRef;

    #[derive(Debug, Display, ProvidesStaticType, NoSerialize, Allocative)]
    #[display("key({})", _0)]
    struct EqKey(u32, Arc<AtomicUsize>);
    starlark_simple_value!(EqKey);

    #[starlark_value(type = "collision_key")]
    impl<'v> StarlarkValue<'v> for EqKey {
        fn write_hash(&self, hasher: &mut StarlarkHasher) -> crate::Result<()> {
            hasher.write_u32(0);
            Ok(())
        }

        fn equals(&self, other: Value<'v>) -> crate::Result<bool> {
            self.1.fetch_add(1, Ordering::Relaxed);
            Ok(EqKey::from_value(other).is_some_and(|other| self.0 == other.0))
        }
    }

    let eq_calls = Arc::new(AtomicUsize::new(0));
    a.globals_add(|globals| {
        globals.set("key_a", EqKey(1, eq_calls.clone()));
        globals.set("key_b", EqKey(2, eq_calls.clone()));
    });
    let collision_module = a.module(
        "collision_dict.star",
        "def make_collision(): return {key_a: 1, key_b: 2}",
    );
    let make_collision = collision_module.get("make_collision").unwrap();
    let dump = make_collision
        .value()
        .downcast_ref::<FrozenDef>()
        .unwrap()
        .bc()
        .dump_debug();
    assert!(dump.contains("DictOfConsts"));
    assert!(eq_calls.load(Ordering::Relaxed) > 0);
    eq_calls.store(0, Ordering::Relaxed);
    let env = Module::new();
    let mut eval = Evaluator::new(&env);
    for _ in 0..2 {
        let result = eval
            .eval_function(make_collision.value(), &[], &[])
            .unwrap();
        let dict = DictRef::from_value(result).unwrap();
        assert_eq!(dict.len(), 2);
        assert_eq!(
            dict.keys()
                .map(|key| EqKey::from_value(key).unwrap().0)
                .collect::<Vec<_>>(),
            [1, 2]
        );
        assert_eq!(eq_calls.load(Ordering::Relaxed), 0);
    }
    // This test breaks if we compile constants deep compile the literals
    // and don't deep thaw them
    assert::is_true(
        "
def f():
    return [[]]
y = f()[0]
y.append(1)
y == [1]",
    );
}

#[test]
fn test_frozen_iteration() {
    // nested iteration
    assert::is_true(
        r#"
def loop():
    xs = [1, 2, 3]
    z = 0
    for x in xs:
        for y in xs:
            z += x + y
    return z
loop() == 36"#,
    );
    // iterate, mutate, iterate
    assert::is_true(
        r#"
def loop():
    y = 0
    xs = [1, 2, 3]
    for x in xs:
        y += x
    xs.append(4)
    for x in xs:
        y += x
    return y
loop() == 16"#,
    );
    // iterate and mutate at the same time
    assert::fail(
        r#"
def loop():
    xs = [1, 2, 3]
    for x in xs:
        if len(xs) == 3:
            xs.append(4)
loop()"#,
        "mutates an iterable",
    );
}

#[test]
fn test_lvalue_once() {
    assert::is_true(
        r#"
ys = [1]
xs = [1,2,3,4]

def f():
    return ys[0]

def g():
    ys[0] = 2;
    return 10

xs[f()] += g()
# f must be evaluated first, and only once
xs == [1,12,3,4]
"#,
    );
    assert::is_true(
        r#"
ys = [1]
xs = [1,2,3,4]

def f():
    return ys[0]

def g():
    ys[0] = 2;
    return 10

xs[f()] = g()
xs == [1, 2, 10, 4]
"#,
    );
}

#[test]
fn test_add_assign() {
    // += behaves differently on different types
    assert::pass(
        r#"
x = 1
x += 8
assert_eq(x, 9)"#,
    );
    assert::pass(
        r#"
orig = [1, 2]
x = orig
x += [3]
assert_eq(x, [1, 2, 3])
assert_eq(orig, [1, 2, 3])
"#,
    );
    assert::pass(
        r#"
orig = (1, 2)
x = orig
# TODO(nga): typechecker should accept it.
x = noop(x)
x += (3,)
assert_eq(x, (1, 2, 3))
assert_eq(orig, (1, 2))
"#,
    );
    assert::fail(
        r#"
x = {1: 2}
x += {3: 4}
"#,
        "not supported",
    );
    assert::pass(
        r#"
x = [1, 2]
x[0] += 5
assert_eq(x, [6, 2])
"#,
    );
    assert::pass(
        r#"
x = {1: 2}
x[1] += 5
assert_eq(x, {1: 7})
"#,
    );
    assert::fail(
        r#"
def foo():
    xs = [1, 2]
    for x in xs:
        xs += [1]
        break
foo()
"#,
        "mutates an iterable",
    );
    assert::fail(
        r#"
xs = (1, 2)
xs[1] += 1
"#,
        "Immutable",
    );
}

#[test]
fn test_radd() {
    // We want select append to always produce a select, much like the
    // Bazel/Buck `select` function.
    #[derive(Debug, Display, Clone, ProvidesStaticType, NoSerialize, Allocative)]
    #[display("${:?}", _0)]
    struct Select(Vec<i32>);
    starlark_simple_value!(Select);

    impl<'v> UnpackValue<'v> for Select {
        type Error = crate::Error;

        fn unpack_value_impl(value: Value<'v>) -> crate::Result<Option<Self>> {
            match Select::from_value(value) {
                Some(x) => Ok(Some(x.clone())),
                None => {
                    let Some(list_or_tuple) = UnpackListOrTuple::unpack_value(value)? else {
                        return Ok(None);
                    };
                    Ok(Some(Select(list_or_tuple.items)))
                }
            }
        }
    }

    impl Select {
        fn add(mut self, x: &Select) -> Self {
            self.0.extend(x.0.iter().copied());
            self
        }
    }

    #[starlark_value(type = "select")]
    impl<'v> StarlarkValue<'v> for Select {
        fn radd(&self, lhs: Value<'v>, heap: Heap<'v>) -> Option<crate::Result<Value<'v>>> {
            let lhs: Select = Select::unpack_value(lhs).unwrap().unwrap();
            Some(Ok(heap.alloc(lhs.add(self))))
        }
        fn add(&self, rhs: Value<'v>, heap: Heap<'v>) -> Option<crate::Result<Value<'v>>> {
            let rhs: Select = UnpackValue::unpack_value(rhs).unwrap().unwrap();
            Some(Ok(heap.alloc(self.clone().add(&rhs))))
        }
        fn collect_repr(&self, collector: &mut String) {
            write!(collector, "{self}").unwrap()
        }
    }

    #[starlark_module]
    fn module(build: &mut GlobalsBuilder) {
        fn select(xs: UnpackListOrTuple<i32>) -> anyhow::Result<Select> {
            Ok(Select(xs.items))
        }
    }

    let mut a = Assert::new();
    a.globals_add(module);
    a.pass(
        r#"
s1 = select([1])
s2 = select([2])
assert_eq(repr(s1), "$[1]")
assert_eq(repr(s1 + [3]), "$[1, 3]")
assert_eq(repr([3] + s1), "$[3, 1]")
assert_eq(repr(s1 + s2), "$[1, 2]")

s1 += [3]
v = [4]
v += s2
s2 += s1
assert_eq(repr(s1), "$[1, 3]")
assert_eq(repr(v), "$[4, 2]")
assert_eq(repr(s2), "$[2, 1, 3]")
"#,
    );
}

#[test]
fn test_compound_assignment() {
    assert::pass(
        r#"
x = 1
x <<= 8
assert_eq(x, 256)"#,
    );
    assert::pass(
        r#"
x = 1
x ^= 8
assert_eq(x, 9)"#,
    );
}

#[test]
fn test_static_name_checks() {
    let a = Assert::new();
    a.fail(
        r#"
def f():
    no_name()
True"#,
        "no_name",
    );
}

#[test]
fn test_function_to_name() {
    let mut a = Assert::new();
    a.module(
        "x",
        r#"
def mine():
    pass
names = {repr: "repr", str: "str", mine: "mine"}
assert_eq(names[repr], "repr")
assert_eq(names[mine], "mine")
assert_eq(names[str], "str")
"#,
    );
    a.pass(
        r#"
load("x", "mine", "names")
assert_eq(names[repr], "repr")
assert_eq(names[mine], "mine")
assert_eq(names[str], "str")
"#,
    );
}

#[test]
// Tests diagnostics error display.
fn test_diagnostics_display() {
    fn fail1() -> anyhow::Result<()> {
        Err(anyhow::anyhow!("fail 1"))
    }

    fn fail2() -> anyhow::Result<()> {
        fail1().context("fail 2")
    }

    fn fail3() -> anyhow::Result<()> {
        fail2().context("fail 3")
    }

    #[starlark_module]
    fn module(builder: &mut GlobalsBuilder) {
        fn rust_failure() -> anyhow::Result<NoneType> {
            fail3().context("rust failure")?;
            Ok(NoneType)
        }
    }

    let mut a = Assert::new();
    a.globals_add(module);

    a.module(
        "imported",
        r#"
# blank lines to make line numbers bigger and more obvious
#
#
#
#
x = []
def should_fail():
    rust_failure()"#,
    );

    let err = a.fail(
        r#"
load('imported', 'should_fail')
should_fail()"#,
        "rust failure",
    );

    golden_test_template(
        "src/tests/uncategorized_diagnostics_display_default.golden",
        trim_rust_backtrace(&format!("{err}")),
    );

    golden_test_template(
        "src/tests/uncategorized_diagnostics_display_hash.golden",
        trim_rust_backtrace(&format!("{err:#}")),
    );

    golden_test_template(
        "src/tests/uncategorized_diagnostics_display_debug.golden",
        trim_rust_backtrace(&format!("{err:?}")),
    );
}

#[test]
// Check that errors print out "nicely"
fn test_error_display() {
    let mut a = Assert::new();
    a.module(
        "imported",
        r#"
# blank lines to make line numbers bigger and more obvious
#
#
#
#
x = []
def add2(z):
  add(z)
def add(z):
  x.append(z)"#,
    );

    let err = a.fail(
        r#"
load('imported', 'add2')
def add3(z):
    add2(z)
add3(8)"#,
        "Immutable",
    );

    golden_test_template(
        "src/tests/uncategorized_error_display.golden",
        trim_rust_backtrace(&format!("{err}")),
    );

    golden_test_template(
        "src/tests/uncategorized_error_display_hash.golden",
        trim_rust_backtrace(&format!("{err:#}")),
    );

    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::Ordering;

    use crate::collections::symbol::map::SymbolMap;
    use crate::collections::symbol::symbol::Symbol;
    use crate::environment::GlobalsStatic;
    use crate::values::FrozenHeap;
    use crate::values::list::AllocList;

    let word = std::mem::size_of::<usize>();
    assert_eq!(std::mem::size_of::<triomphe::ThinArc<(), usize>>(), word);
    assert_eq!(std::mem::size_of::<Symbol>(), word);
    for text in [
        String::new(),
        "éλ".to_owned(),
        "x".repeat(word - 1),
        "x".repeat(word),
        "x".repeat(word + 1),
    ] {
        let original = Symbol::new(&text);
        assert_eq!(original.hash(), original.small_hash().promote());
        let hash = original.hash();
        let pointer = original.as_str().as_ptr();
        let key = original.clone();
        assert_eq!(key, original);
        assert_eq!(key.as_str().as_ptr(), pointer);
        drop(original);
        assert_eq!(key.as_str(), text);
        assert_eq!(key.hash(), hash);
        let mut map = SymbolMap::new();
        assert_eq!(map.insert_symbol(key.clone(), 1), None);
        assert_eq!(map.iter().next().unwrap().0.as_str().as_ptr(), pointer);
        assert_eq!(map.insert_symbol(Symbol::new(&text), 2), Some(1));
        assert_eq!(map.iter().next().unwrap().0.as_str().as_ptr(), pointer);
        assert_eq!(map.get(&key), Some(&2));
        assert_eq!(map.insert(&text, 3), Some(2));
        assert_eq!(map.iter().next().unwrap().0.as_str().as_ptr(), pointer);
        assert_eq!(map.get(&key), Some(&3));
        let mut borrowed = SymbolMap::new();
        assert_eq!(borrowed.insert(&text, 4), None);
        let borrowed_pointer = borrowed.iter().next().unwrap().0.as_str().as_ptr();
        assert_eq!(borrowed.insert(&text, 5), Some(4));
        assert_eq!(
            borrowed.iter().next().unwrap().0.as_str().as_ptr(),
            borrowed_pointer
        );
        let heap_owner = Module::new();
        let heap = heap_owner.heap();
        assert_eq!(
            map.get_hashed_string_value(heap.alloc_str_intern(&text).get_hashed()),
            Some(&3)
        );
        drop(map);
        assert_eq!(key.as_str(), text);
        assert_eq!(key.hash(), hash);
    }

    for bits in [0, u32::MAX] {
        let hash = starlark_map::StarlarkHashValue::new_unchecked(bits);
        let symbol = Symbol::new_hashed(starlark_map::Hashed::new_unchecked(hash, "supplied"));
        assert_eq!(symbol.small_hash(), hash);
        assert_eq!(symbol.hash(), hash.promote());
        let pointer = symbol.as_str().as_ptr();
        let survivor = symbol.clone();
        drop(symbol);
        assert_eq!(survivor.as_str().as_ptr(), pointer);
        assert_eq!(survivor.as_str(), "supplied");
        assert_eq!(survivor.as_str_hashed().hash(), hash);
        assert_eq!(survivor.hash(), hash.promote());
        let different_hash = starlark_map::StarlarkHashValue::new_unchecked(!bits);
        assert_eq!(
            survivor,
            Symbol::new_hashed(starlark_map::Hashed::new_unchecked(
                different_hash,
                "supplied"
            ))
        );
        for different_text in ["suppliex", "suppliedx"] {
            assert_ne!(
                survivor,
                Symbol::new_hashed(starlark_map::Hashed::new_unchecked(hash, different_text))
            );
        }
    }

    let mut collision = SymbolMap::new();
    let hash = starlark_map::Hashed::new("target").hash();
    // Force an unequal key into the same candidate bucket, even without a natural collision.
    collision.insert_symbol(
        Symbol::new_hashed(starlark_map::Hashed::new_unchecked(hash, "other")),
        1,
    );
    assert_eq!(collision.insert("target", 2), None);
    assert_eq!(collision.insert("target", 3), Some(2));
    assert_eq!(collision.len(), 2);
    assert_eq!(
        collision.get_hashed_str(starlark_map::Hashed::new_unchecked(hash, "other")),
        Some(&1)
    );

    static DIRECT_NAMES: GlobalsStatic = GlobalsStatic::new();
    let direct_names = ["native", "attr", "config", "platform_common", "depset"];
    let make_direct = || {
        let mut builder = GlobalsBuilder::new();
        DIRECT_NAMES.populate(
            |seed| {
                for name in direct_names {
                    seed.set(name, NoneType);
                }
            },
            &mut builder,
        );
        for name in direct_names {
            builder.set(name, AllocList([1]));
        }
        builder.build()
    };
    let lookup = |globals: &crate::environment::Globals, name: &str| {
        globals.iter().find(|(key, _)| *key == name).unwrap().1
    };
    let direct = make_direct();
    let another = make_direct();
    for name in direct_names {
        assert!(!lookup(&direct, name).to_value().is_none());
        assert!(
            !lookup(&direct, name)
                .to_value()
                .ptr_eq(lookup(&another, name).to_value())
        );
        assert_eq!(
            direct
                .names()
                .find(|key| key.as_str() == name)
                .unwrap()
                .as_str()
                .as_ptr(),
            another
                .names()
                .find(|key| key.as_str() == name)
                .unwrap()
                .as_str()
                .as_ptr()
        );
        assert_eq!(
            direct
                .iter()
                .find(|(key, _)| *key == name)
                .unwrap()
                .0
                .as_ptr(),
            another
                .iter()
                .find(|(key, _)| *key == name)
                .unwrap()
                .0
                .as_ptr()
        );
    }
    drop(direct);
    for name in direct_names {
        assert_eq!(lookup(&another, name).to_value().to_repr(), "[1]");
    }
    drop(another);

    #[derive(Debug)]
    struct HeapDrop(Arc<AtomicUsize>);
    impl Drop for HeapDrop {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let make_owner = || {
        let drops = Arc::new(AtomicUsize::new(0));
        let source = FrozenHeap::new();
        source.alloc_any(HeapDrop(drops.clone()));
        let name = source.alloc_str_intern("seeded_global_name");
        (name, source.into_ref(), drops)
    };
    let (name, owner, drops) = make_owner();
    let (duplicate, unused_owner, unused_drops) = make_owner();
    let destination = FrozenHeap::new();
    let arena_bytes = destination.allocated_bytes();
    let imported = destination.intern_frozen_string(name, &owner);
    assert_eq!(imported.as_str().as_ptr(), name.as_str().as_ptr());
    let hit = destination.intern_frozen_string(duplicate, &unused_owner);
    assert_eq!(hit.as_str().as_ptr(), imported.as_str().as_ptr());
    assert_eq!(destination.allocated_bytes(), arena_bytes);
    drop(unused_owner);
    assert_eq!(unused_drops.load(Ordering::SeqCst), 1);
    drop(owner);
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    let retained_owner = destination.into_ref();
    assert_eq!(imported.as_str(), "seeded_global_name");
    drop(retained_owner);
    assert_eq!(drops.load(Ordering::SeqCst), 1);

    #[cfg(target_pointer_width = "64")]
    {
        use crate::values::FrozenStringValue;
        use crate::values::FrozenValue;
        use crate::values::namespace::value::MaybeDocHiddenValue;

        assert_eq!(std::mem::size_of::<(Symbol, FrozenValue)>(), 16);
        assert_eq!(
            std::mem::size_of::<(Symbol, MaybeDocHiddenValue<'static, FrozenValue>)>(),
            24
        );
        assert_eq!(std::mem::size_of::<Vec<FrozenStringValue>>(), 24);
        assert_eq!(std::mem::size_of::<Box<[FrozenStringValue]>>(), 16);
    }
    let mut visible = GlobalsBuilder::new();
    let visible_names = [
        "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p",
    ];
    for name in visible_names {
        visible.set(name, 1);
    }
    let visible = visible.build();
    assert_eq!(
        visible.names().map(|n| n.as_str()).collect::<Vec<_>>(),
        visible_names
    );
    assert_eq!(visible.documentation().members.len(), visible_names.len());

    static FLAGS: GlobalsStatic = GlobalsStatic::new();
    let populate_flags = |g: &mut GlobalsBuilder| {
        g.set_docstring("sparse flag docs");
        g.set("plain", 17);
        g.namespace_no_docs("hé_hidden", |n| n.set("leaf", 1));
        g.namespace_no_docs("z_hidden", |n| n.set("leaf", 2));
    };
    for stage in 0..3 {
        let mut builder = GlobalsBuilder::new();
        let first = builder.frozen_heap().alloc_str_intern("hé_hidden");
        // Static visible overwrites hidden, and static hidden overwrites visible.
        builder.namespace_no_docs("plain", |n| n.set("old", 0));
        builder.set("hé_hidden", 0);
        FLAGS.populate(populate_flags, &mut builder);
        FLAGS.populate(populate_flags, &mut builder);
        builder.namespace("nested", |n| FLAGS.populate(populate_flags, n));
        if stage > 0 {
            builder.set("hé_hidden", 11);
            builder.namespace_no_docs("plain", |n| n.set("leaf", 3));
            builder.set("plain", 22);
        }
        if stage == 2 {
            builder.namespace_no_docs("hé_hidden", |n| n.set("leaf", 4));
            builder.namespace_no_docs("plain", |n| n.set("leaf", 5));
        }
        let globals = builder.build();
        let survivor = globals.clone();
        drop(globals);
        assert_eq!(
            survivor.names().map(|n| n.as_str()).collect::<Vec<_>>(),
            ["hé_hidden", "nested", "plain", "z_hidden"]
        );
        assert_eq!(
            survivor.names().next().unwrap().as_str().as_ptr(),
            first.as_str().as_ptr()
        );
        assert_eq!(survivor.docstring(), Some("sparse flag docs"));
        let docs = survivor.documentation();
        let mut members = docs.members.keys().map(|n| n.as_str()).collect::<Vec<_>>();
        members.sort();
        let expected: &[&str] = match stage {
            0 => &["nested", "plain"],
            1 => &["hé_hidden", "nested", "plain"],
            _ => &["nested"],
        };
        assert_eq!(members, expected);
        let crate::docs::DocItem::Module(nested) = docs.members.get("nested").unwrap() else {
            panic!("expected namespace docs");
        };
        assert_eq!(
            nested
                .members
                .keys()
                .map(|n| n.as_str())
                .collect::<Vec<_>>(),
            ["plain"]
        );
        // Documentation hiding never hides the actual namespace/value lookup.
        assert!(survivor.get("z_hidden").is_some());
        let consumer = Module::new();
        if stage == 2 {
            assert_eq!(
                survivor
                    .get("plain")
                    .unwrap()
                    .get_attr("leaf", consumer.heap())
                    .unwrap()
                    .unwrap()
                    .to_repr(),
                "5"
            );
            assert_eq!(
                survivor
                    .get("hé_hidden")
                    .unwrap()
                    .get_attr("leaf", consumer.heap())
                    .unwrap()
                    .unwrap()
                    .to_repr(),
                "4"
            );
        } else {
            assert_eq!(
                survivor.get("plain").unwrap().to_repr(),
                if stage == 0 { "17" } else { "22" }
            );
        }
    }

    static NAMES: GlobalsStatic = GlobalsStatic::new();
    let populate = |g: &mut GlobalsBuilder| {
        g.set_docstring("static name docs");
        g.set("zeta", 1);
        g.set("alpha", 2);
        g.namespace_no_docs("hidden", |n| n.set("x", 3));
    };
    let mut builds = Vec::new();
    for _ in 0..2 {
        let mut builder = GlobalsBuilder::new();
        let first = builder.frozen_heap().alloc_str_intern("alpha");
        NAMES.populate(populate, &mut builder);
        builder.set("alpha", 7);
        builder.set("direct", AllocList([1]));
        builder.namespace("nested", |n| NAMES.populate(populate, n));
        let globals = builder.build();
        let names = globals.names().collect::<Vec<_>>();
        assert_eq!(
            names.iter().map(|n| n.as_str()).collect::<Vec<_>>(),
            ["alpha", "direct", "hidden", "nested", "zeta"]
        );
        assert_eq!(names[0].as_str().as_ptr(), first.as_str().as_ptr());
        assert_eq!(globals.docstring(), Some("static name docs"));
        assert!(
            !globals
                .documentation()
                .members
                .contains_key(&"hidden".to_owned())
        );
        let consumer = Module::new();
        assert_eq!(globals.get("alpha").unwrap().to_repr(), "7");
        assert_eq!(
            globals
                .get("nested")
                .unwrap()
                .get_attr("alpha", consumer.heap())
                .unwrap()
                .unwrap()
                .to_repr(),
            "2"
        );
        builds.push(globals);
    }
    assert_eq!(
        builds[0].names().last().unwrap().as_str().as_ptr(),
        builds[1].names().last().unwrap().as_str().as_ptr()
    );
    let first_key = builds[0]
        .iter()
        .find(|(name, _)| *name == "zeta")
        .unwrap()
        .0;
    let second_key = builds[1]
        .iter()
        .find(|(name, _)| *name == "zeta")
        .unwrap()
        .0;
    assert_eq!(first_key.as_ptr(), second_key.as_ptr());
    assert!(
        !builds[0]
            .get("direct")
            .unwrap()
            .ptr_eq(builds[1].get("direct").unwrap())
    );
    let static_zeta = builds[0].names().last().unwrap();
    let mut nested_only = GlobalsBuilder::new();
    nested_only.namespace("namespace", |n| NAMES.populate(populate, n));
    let nested_zeta = nested_only.frozen_heap().alloc_str_intern("zeta");
    assert_eq!(nested_zeta.as_str().as_ptr(), static_zeta.as_str().as_ptr());
    let nested_globals = nested_only.build();
    assert_eq!(
        nested_globals
            .names()
            .map(|n| n.as_str())
            .collect::<Vec<_>>(),
        ["namespace"]
    );
    let mut recipient = GlobalsBuilder::new();
    let recipient_zeta = recipient.frozen_heap().alloc_str_intern("zeta");
    recipient.namespace("namespace", |n| {
        NAMES.populate(populate, n);
        NAMES.populate(populate, n);
        n.set("zeta", 9);
    });
    assert_eq!(
        recipient
            .frozen_heap()
            .alloc_str_intern("zeta")
            .as_str()
            .as_ptr(),
        recipient_zeta.as_str().as_ptr()
    );
    assert_ne!(
        recipient_zeta.as_str().as_ptr(),
        static_zeta.as_str().as_ptr()
    );
    let recipient_globals = recipient.build();
    assert!(
        !builds[0]
            .get("nested")
            .unwrap()
            .ptr_eq(builds[1].get("nested").unwrap())
    );
    assert_eq!(recipient_globals.docstring(), Some("static name docs"));
    let docs = recipient_globals.documentation();
    let crate::docs::DocItem::Module(namespace_docs) = docs.members.get("namespace").unwrap()
    else {
        panic!("expected namespace documentation");
    };
    let mut namespace_members = namespace_docs
        .members
        .keys()
        .map(|name| name.as_str())
        .collect::<Vec<_>>();
    namespace_members.sort();
    assert_eq!(namespace_members, ["alpha", "zeta"]);
    let consumer = Module::new();
    assert_eq!(
        recipient_globals
            .get("namespace")
            .unwrap()
            .get_attr("zeta", consumer.heap())
            .unwrap()
            .unwrap()
            .to_repr(),
        "9"
    );
    // The held recipient heap owns the imported name handles after Globals drops.
    let held_owner = nested_globals.heap().clone();
    let held_namespace = nested_globals.get_frozen("namespace").unwrap();
    let nested_retained = {
        let module = Module::new();
        let mut eval = Evaluator::new(&module);
        eval.eval_module(
            AstModule::parse(
                "nested-seeded-globals",
                "def read_nested():\n    return namespace.zeta\n".to_owned(),
                &Dialect::Standard,
            )
            .unwrap(),
            &nested_globals,
        )
        .unwrap();
        drop(eval);
        module.freeze().unwrap()
    };
    drop(nested_globals);
    assert_eq!(nested_zeta.as_str(), "zeta");
    assert_eq!(
        held_namespace
            .to_value()
            .get_attr("zeta", consumer.heap())
            .unwrap()
            .unwrap()
            .to_repr(),
        "1"
    );
    drop(held_owner);
    drop(recipient_globals);
    let caller = Module::new();
    let function = nested_retained.get("read_nested").unwrap();
    let mut eval = Evaluator::new(&caller);
    assert_eq!(
        eval.eval_function(function.value(), &[], &[])
            .unwrap()
            .to_repr(),
        "1"
    );
    let retained = {
        let module = Module::new();
        let mut eval = Evaluator::new(&module);
        eval.eval_module(
            AstModule::parse(
                "seeded-globals",
                "def read():\n    return alpha\n".to_owned(),
                &Dialect::Standard,
            )
            .unwrap(),
            &builds[0],
        )
        .unwrap();
        drop(eval);
        module.freeze().unwrap()
    };
    drop(builds);
    let caller = Module::new();
    let function = retained.get("read").unwrap();
    let mut eval = Evaluator::new(&caller);
    assert_eq!(
        eval.eval_function(function.value(), &[], &[])
            .unwrap()
            .to_repr(),
        "7"
    );
}

#[test]
fn test_compact_def_metadata_ownership() {
    let mut a = Assert::new();
    a.disable_static_typechecking();
    a.dialect_set(|d| {
        d.enable_types = crate::syntax::DialectTypes::Enable;
        d.enable_positional_only_arguments = true;
        d.enable_keyword_only_arguments = true;
    });
    for (signature, call, name) in [
        (
            "p: int, /, q: int, *, r: int",
            "f(noop('bad'), 2, r=3)",
            "p",
        ),
        (
            "p: int, /, q: int, *, r: int",
            "f(1, q=noop('bad'), r=3)",
            "q",
        ),
        (
            "p: int, /, q: int, *, r: int",
            "f(1, 2, r=noop('bad'))",
            "r",
        ),
        ("*actual_args: int", "f()", "actual_args"),
        ("**actual_kwargs: int", "f()", "actual_kwargs"),
    ] {
        a.fail(
            &format!("def f({signature}): pass\n{call}"),
            &format!("for argument `{name}`"),
        );
    }
    let error = a.fail(
        "def f(named: int = noop('bad')): pass",
        "for argument `named`",
    );
    assert_eq!(error.span().unwrap().filename(), "assert.bzl");
    assert_eq!(
        error.span().unwrap().source_span(),
        "named: int = noop('bad')"
    );
    let module = a.module(
        "compact-def",
        r#"
def empty(): return 0
def factory():
    x, y, z = 1, 2, 3
    def one(arg: int): return x + arg
    def many(p: int, /, q: int = 2, *, r: int = 3):
        return x + y + z + p + q + r
    x = 10
    assert_eq(one(1), 11)
    assert_eq(many(1), 21)
    return one, many
one, many = factory()
fresh_one, fresh_many = factory()
assert_ne(one, fresh_one)
assert_ne(many, fresh_many)
"#,
    );
    let empty = module.get("empty").unwrap();
    let one = module.get("one").unwrap();
    let many = module.get("many").unwrap();
    // OwnedFrozenValue keeps DefInfo names and captured cells alive independently.
    drop(module);
    drop(a);
    let crate::docs::DocItem::Member(crate::docs::DocMember::Function(docs)) =
        many.value().documentation()
    else {
        panic!("expected function documentation");
    };
    assert_eq!(
        docs.params
            .doc_params()
            .map(|p| (p.name.as_str(), p.typ.to_string()))
            .collect::<Vec<_>>(),
        [
            ("p", "int".to_owned()),
            ("q", "int".to_owned()),
            ("r", "int".to_owned())
        ]
    );
    let caller = Module::new();
    let mut eval = Evaluator::new(&caller);
    for (function, args, expected) in [
        (&empty, &[][..], "0"),
        (&one, &[1][..], "11"),
        (&many, &[1][..], "21"),
    ] {
        let positional = args
            .iter()
            .map(|x| caller.heap().alloc(*x))
            .collect::<Vec<_>>();
        assert_eq!(
            eval.eval_function(function.value(), &positional, &[])
                .unwrap()
                .to_repr(),
            expected
        );
    }
    let error = eval
        .eval_function(many.value(), &[caller.heap().alloc("bad")], &[])
        .unwrap_err();
    assert!(
        error
            .without_diagnostic()
            .to_string()
            .ends_with("for argument `p`")
    );
}

#[test]
fn test_load_reexport() {
    let mut a = Assert::new();
    a.dialect_set(|d| d.enable_load_reexport = true);
    a.module("a", "x = 1");
    a.module("b", "load('a', 'x')");
    a.pass("load('b', 'x')\nassert_eq(x, 1)");

    let mut a = Assert::new();
    a.dialect_set(|d| d.enable_load_reexport = false);
    a.module("a", "x = 1");
    a.module("b", "load('a', 'x')");
    a.fail(
        "load('b', 'x')\nassert_eq(x, 1)",
        "Module symbol `x` is not exported",
    );
}

#[test]
fn test_module_visibility_preserved_by_evaluator() -> crate::Result<()> {
    // Make sure that when we use a module in the evaluator, the entering / exiting the
    // module with ScopeData preserves the visibility of symbols.

    let globals = Globals::standard();

    let import = Module::new();
    import.set("a", Value::testing_new_int(1));
    import.set_private(
        import.frozen_heap().alloc_str_intern("b"),
        Value::testing_new_int(2),
    );

    {
        let mut eval = Evaluator::new(&import);
        let ast = AstModule::parse("prelude.bzl", "c = 3".to_owned(), &Dialect::Standard).unwrap();
        // This mutates the original module named `import`
        let _: Value = eval.eval_module(ast, &globals)?;
    }
    let frozen_import = import.freeze()?;

    let m_uses_public = Module::new();
    m_uses_public.import_public_symbols(&frozen_import);
    {
        let mut eval = Evaluator::new(&m_uses_public);
        let ast = AstModule::parse("code.bzl", "d = a".to_owned(), &Dialect::Standard).unwrap();
        let _: Value = eval.eval_module(ast, &globals)?;
    }

    let m_uses_private = Module::new();
    m_uses_private.import_public_symbols(&frozen_import);
    {
        let mut eval = Evaluator::new(&m_uses_private);
        let ast = AstModule::parse("code.bzl", "d = b".to_owned(), &Dialect::Standard).unwrap();
        let err = eval
            .eval_module(ast, &globals)
            .expect_err("Evaluation should have failed using a private symbol");

        let msg = err.to_string();
        let expected_msg = "Variable `b` not found";
        assert!(
            msg.contains(expected_msg),
            "Expected `{expected_msg}` to be in error message `{msg}`"
        );
    }

    Ok(())
}

#[test]
fn test_cancellation() -> crate::Result<()> {
    // Make sure that when we use a module in the evaluator, the entering / exiting the
    // module with ScopeData preserves the visibility of symbols.

    let globals = Globals::standard();
    let import = Module::new();

    let mut eval = Evaluator::new(&import);
    eval.set_check_cancelled(Box::new(|| true));

    let ast = AstModule::parse(
        "prelude.bzl",
        // Note that the exact range here is unimportant, so long as it's small enough to not trigger the "infrequent" checks
        "def loop():\n    for i in range(10):\n       pass\nloop()".to_owned(),
        &Dialect::Standard,
    )
    .unwrap();
    eval.eval_module(ast, &globals).unwrap();

    let ast = AstModule::parse(
        "prelude.bzl",
        // Note that the exact range here is unimportant, so long as it's large enough to trigger the "infrequent" checks
        "def loop():\n    for i in range(1000000):\n       pass\nloop()".to_owned(),
        &Dialect::Standard,
    )
    .unwrap();
    let err = eval.eval_module(ast, &globals);

    let expected = "Evaluation cancelled";
    let err_msg = format!("{err:#?}");
    if !err_msg.contains(expected) {
        panic!("Error:\n{err:#?}\nExpected:\n{expected:?}")
    }

    Ok(())
}

#[test]
fn test_load_did_you_mean() {
    let mut a = Assert::new();
    a.module("categories", "colour = 1");
    a.fail(
        "load('categories', 'color')",
        "Module has no symbol `color`, did you mean `colour`?",
    );
}

#[test]
fn test_getattr_did_you_mean_builtin() {
    assert::fail(
        "[].appen",
        "Object of type `list` has no attribute `appen`, did you mean `append`?",
    );
}

#[test]
fn test_getattr_did_you_mean_custom() {
    assert::fail(
        "noop(struct(grey=1)).gray",
        "Object of type `struct` has no attribute `gray`, did you mean `grey`?",
    );
    assert::fail(
        "Rec = record(grey=int); Rec(grey=1).gray",
        "Object of type `record` has no attribute `gray`, did you mean `grey`?",
    );
}

#[test]
fn test_globals_did_you_mean() {
    assert::fail("true", "Variable `true` not found, did you mean `True`?");
}

#[test]
fn test_module_level_did_you_mean() {
    assert::fail(
        "_x = 1; print(x)",
        "Variable `x` not found, did you mean `_x`?",
    );
}

#[test]
fn test_module_level_from_def_did_you_mean() {
    assert::fail(
        "def _func(): return func",
        "Variable `func` not found, did you mean `_func`?",
    );
}

#[test]
fn test_local_from_def_did_you_mean() {
    assert::fail(
        "def f(discreet): return discrete",
        "Variable `discrete` not found, did you mean `discreet`?",
    );
}

#[test]
fn test_compr_did_you_mean() {
    assert::fail(
        "[val for value in []]",
        "Variable `val` not found, did you mean `value`?",
    );
}

#[test]
fn test_unassigned() {
    assert::fails("y = x; x = 1", &["referenced before assignment", "`x`"]);
    assert::fails(
        "def f():\n y = x; x = 1\nf()",
        &["referenced before assignment", "`x`"],
    );
    assert::fails(
        "
def f():
    y = x
    x = 1
def g(q = 1):
    f()
g()",
        &["referenced before assignment", "`x`"],
    );
    assert::fails_skip_typecheck(
        "[1 for _ in [1] for y in y]",
        &["referenced before assignment", "`y`"],
    );
    assert::fails_skip_typecheck(
        "def f():\n [1 for _ in [1] for y in y]\nf()",
        &["referenced before assignment", "`y`"],
    );
}

#[test]
fn test_self_assign() {
    // Starlark spec is not clear whether it is allowed or not.
    assert::pass("x = [1,2]\na, x[0] = x");
    assert::pass("x = {0:0,1:1}\na, x[0] = x");
}

#[test]
fn test_nested_loops() {
    // Nested loops with returns used to cause problems in some cases, add a test
    assert::pass(
        r#"
def foo(y):
    for x in [1,2,3,4]:
        if x == 3:
            return y

def bar(xs):
    res = []
    for x in xs:
        if type(x) == type(1):
            fail("Type confusion")
        res.append(foo(x))
    assert_eq(xs, res)
bar(["a","b","c"])
"#,
    );
}

#[test]
fn test_label_assign() {
    // Test the a.b = c construct.
    // No builtin Starlark types support it, so we have to define a custom type (wapping a dictionary)

    #[derive(Debug, Trace, ProvidesStaticType, Display, NoSerialize, Allocative)]
    #[display("{:?}", self)]
    struct Wrapper<'v>(RefCell<SmallMap<String, Value<'v>>>);

    #[starlark_value(type = "wrapper")]
    impl<'v> StarlarkValue<'v> for Wrapper<'v> {
        fn get_attr(&self, attribute: &str, _heap: Heap<'v>) -> Option<Value<'v>> {
            Some(*self.0.borrow().get(attribute).unwrap())
        }

        fn set_attr(&self, attribute: &str, new_value: Value<'v>) -> starlark::Result<()> {
            self.0.borrow_mut().insert(attribute.to_owned(), new_value);
            Ok(())
        }
    }

    #[derive(Debug, ProvidesStaticType, Display, NoSerialize, Allocative)]
    #[display("FrozenWrapper")]
    struct FrozenWrapper;

    #[starlark_value(type = "wrapper")]
    impl<'v> StarlarkValue<'v> for FrozenWrapper {
        type Canonical = Wrapper<'v>;
    }

    impl<'v> Freeze for Wrapper<'v> {
        type Frozen = FrozenWrapper;
        fn freeze(self, _freezer: &Freezer) -> FreezeResult<Self::Frozen> {
            Ok(FrozenWrapper)
        }
    }

    #[starlark_module]
    fn module(builder: &mut GlobalsBuilder) {
        fn wrapper<'v>(heap: Heap<'v>) -> anyhow::Result<Value<'v>> {
            Ok(heap.alloc_complex(Wrapper(RefCell::new(SmallMap::new()))))
        }
    }

    let mut a = Assert::new();
    a.globals_add(module);
    a.pass(
        r#"
a = wrapper()
b = wrapper()
a.foo = 100
a.bar = 93
b.foo = 7
assert_eq(a.bar + b.foo, a.foo)

a.foo += 8
assert_eq(a.foo, 108)

count = []
def mk_wrapper():
    count.append(1)
    res = wrapper()
    res.x = 9
    return res

mk_wrapper().x += 5
assert_eq(len(count), 1)
"#,
    );
}

#[test]
fn test_self_mutate_list() {
    // Check functions that mutate and access self on lists
    let mut a = Assert::new();
    // TODO(nga): fix and enable.
    a.disable_static_typechecking();
    a.is_true(
        r#"
xs = [1, 2, 3]
xs.extend(xs)
xs == [1, 2, 3, 1, 2, 3]
"#,
    );
    a.is_true(
        r#"
xs = [1, 2, 3]
xs += xs
xs == [1, 2, 3, 1, 2, 3]
"#,
    );
    a.fail(
        r#"
xs = [1, 2, 3]
xs.pop(xs)
"#,
        "Type of parameter `index` doesn't match",
    );
    a.fail(
        r#"
xs = [1, 2, 3]
xs.remove(xs)
"#,
        "not found in list",
    );
    a.is_true(
        r#"
xs = [1, 2, 3]
xs.append(xs)
xs.remove(xs)
xs == [1, 2, 3]
"#,
    );
    a.is_true(
        r#"
xs = [1, 2, 3]
xs += xs
xs == [1, 2, 3, 1, 2, 3]
"#,
    );
    a.fail(
        r#"
xs = []
xs[xs]
"#,
        "Expected `int`, but got",
    );
    a.fail(
        r#"
xs = []
xs[xs] = xs
"#,
        "Expected `int`, but got",
    );
}

#[test]
fn test_list_slice_does_not_accept_bool() {
    // TODO(nga): this should fail.
    assert::fail("[1][False]", "Expected `int`, but got `bool");
}

#[test]
fn test_self_mutate_dict() {
    // Check functions that mutate and access self on dicts
    assert::is_true(
        r#"
xs = {1: 2}
xs |= xs
xs == {1: 2}
"#,
    );
    assert::fail(
        r#"
xs = {}
xs[xs]
"#,
        "not hashable",
    );
    assert::fail(
        r#"
xs = {}
xs[xs] = 1
"#,
        "not hashable",
    );
    assert::is_true(
        r#"
xs = {}
xs[1] = xs
len(xs[1]) == 1
"#,
    );
    assert::is_true(
        r#"
xs = {}
xs.update(xs)
len(xs) == 0
"#,
    );
}

#[test]
fn test_dict_union() {
    assert::is_true(
        r#"
xs = {1: 2, 3: 4}
xs |= {5: 6}
xs |= {1: 7}
xs.items() == [(1, 7), (3, 4), (5, 6)]
"#,
    );
}

#[test]
fn test_dict_with_frozen_list_key_inlined() {
    let mut a = Assert::new();
    a.module(
        "m.star",
        "\
li = []
def f():
    # This should fail at runtime.
    return {li: 1}
    ",
    );
    a.fail(
        "\
load('m.star', 'f')
f()
    ",
        "Value of type `list` is not hashable",
    );
}

#[test]
fn test_joe() {
    // Based on discussions at https://github.com/facebook/starlark-rust/issues/22
    let code = r#"
def animal(id):
    return {
        "kind": "giraffe",
        "name": "giraffe-%s" % id,
        "feeding": [
            {
                "name": "feeder",
                "image": "photos-%s" % id,
                "commands": [
                    "lift",
                    "roll-over",
                ],
            },
        ],
    }
animal("Joe")
"#;
    let m = Module::new();
    let globals = Globals::standard();
    let mut eval = Evaluator::new(&m);
    let ast = AstModule::parse("code.bzl", code.to_owned(), &Dialect::Standard).unwrap();
    let res: Value = eval.eval_module(ast, &globals).unwrap();
    let animal = SmallMap::<String, Value>::unpack_value(res).unwrap();
    println!("animal = {animal:?}");
}

#[test]
fn test_fuzzer_59102() {
    // From https://bugs.chromium.org/p/oss-fuzz/issues/detail?id=59102
    let src = "\"\u{e0070}";
    let res: Result<AstModule, crate::Error> =
        AstModule::parse("hello_world.star", src.to_owned(), &Dialect::Standard);
    // The panic actually only happens when we format the result
    let _unused = format!("{res:?}");
}

#[test]
fn test_fuzzer_59371() {
    // From https://bugs.chromium.org/p/oss-fuzz/issues/detail?id=59371
    let src = "\"\u{2009}\\x";
    let res: Result<AstModule, crate::Error> =
        AstModule::parse("hello_world.star", src.to_owned(), &Dialect::Standard);
    // The panic actually only happens when we format the result
    let _unused = format!("{res:?}");
}

#[test]
fn test_fuzzer_59839() {
    // From https://bugs.chromium.org/p/oss-fuzz/issues/detail?id=59839
    let src = "\"{20000000000000000396}\".format()";
    let ast = AstModule::parse("hello_world.star", src.to_owned(), &Dialect::Standard).unwrap();
    let globals: Globals = Globals::standard();
    let module: Module = Module::new();
    let mut eval: Evaluator = Evaluator::new(&module);
    assert!(eval.eval_module(ast, &globals).is_err());
}
