/*
 * Copyright 2019 The Starlark in Rust Authors.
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

//! Compile and evaluate module top-level statements.

use starlark_syntax::eval_exception::EvalException;
use starlark_syntax::syntax::ast::AssignTargetP;
use starlark_syntax::syntax::ast::LoadP;
use starlark_syntax::syntax::ast::StmtP;
use starlark_syntax::syntax::top_level_stmts::top_level_stmts_mut;

use crate::codemap::Spanned;
use crate::const_frozen_string;
use crate::environment::slots::ModuleSlotId;
use crate::eval::bc::bytecode::Bc;
use crate::eval::bc::frame::alloca_frame;
use crate::eval::compiler::Compiler;
use crate::eval::compiler::add_span_to_expr_error;
use crate::eval::compiler::expr_throw;
use crate::eval::compiler::scope::ScopeId;
use crate::eval::compiler::scope::Slot;
use crate::eval::compiler::scope::payload::CstAssignTarget;
use crate::eval::compiler::scope::payload::CstPayload;
use crate::eval::compiler::scope::payload::CstStmt;
use crate::eval::runtime::frame_span::FrameSpan;
use crate::eval::runtime::frozen_file_span::FrozenFileSpan;
use crate::typing::Ty;
use crate::typing::TypingOracleCtx;
use crate::typing::bindings::BindingsCollect;
use crate::typing::error::InternalError;
use crate::typing::fill_types_for_lint::ModuleVarTypes;
use crate::typing::mode::TypecheckMode;
use crate::typing::typecheck::solve_bindings;
use crate::values::FrozenRef;
use crate::values::FrozenStringValue;
use crate::values::Value;

pub(crate) struct PreparedModuleBytecode {
    pub(crate) local_names: FrozenRef<'static, [FrozenStringValue]>,
    pub(crate) bytecode: Vec<PreparedStatement>,
}

pub(crate) struct PreparedStatement {
    bytecode: Bc,
    exports: Vec<(ModuleSlotId, FrozenStringValue)>,
    span: FrameSpan,
}

fn export_bindings(
    eval: &mut crate::eval::Evaluator<'_, '_, '_>,
    bindings: &[(ModuleSlotId, FrozenStringValue)],
    span: FrameSpan,
) -> Result<(), EvalException> {
    if eval.function_export_mode == crate::eval::FunctionExportMode::TopLevelAssignments {
        for (slot, name) in bindings {
            let value = eval
                .get_slot_module(*slot)
                .map_err(|e| add_span_to_expr_error(e, span, eval))?;
            crate::eval::function_symbol::export_function(
                value,
                &eval.function_symbols,
                name.as_str(),
            )
            .map_err(|e| add_span_to_expr_error(e, span, eval))?;
        }
    }
    Ok(())
}

pub(crate) fn eval_prepared_module<'v>(
    eval: &mut crate::eval::Evaluator<'v, '_, '_>,
    prepared: &PreparedModuleBytecode,
) -> Result<Value<'v>, EvalException> {
    let mut last = Value::new_none();
    let local_count = prepared.local_names.len().try_into().unwrap();
    for statement in &prepared.bytecode {
        let bc = &statement.bytecode;
        last = alloca_frame(
            eval,
            local_count,
            bc.max_stack_size,
            bc.max_loop_depth,
            |eval| eval.eval_bc(const_frozen_string!("module").to_value(), bc),
        )?;
        export_bindings(eval, &statement.exports, statement.span)?;
    }
    Ok(last)
}

#[derive(Debug, thiserror::Error)]
enum ModuleError {
    #[error("No imports are available, you tried `{0}` (no call to `Evaluator.set_loader`)")]
    NoImportsAvailable(String),
    #[error("Unexpected statement (internal error)")]
    UnexpectedStatement,
    #[error("Top level stmt count mismatch (internal error)")]
    TopLevelStmtCountMismatch,
}

impl<'v> Compiler<'v, '_, '_, '_> {
    fn function_exports(&self, stmt: &CstStmt) -> Vec<(ModuleSlotId, FrozenStringValue)> {
        fn visit(
            compiler: &Compiler<'_, '_, '_, '_>,
            target: &CstAssignTarget,
            result: &mut Vec<(ModuleSlotId, FrozenStringValue)>,
        ) {
            match &target.node {
                AssignTargetP::Identifier(ident) => {
                    if let Slot::Module(slot) = compiler
                        .scope_data
                        .get_assign_ident_slot(ident, &compiler.codemap)
                        .0
                    {
                        result.push((
                            slot,
                            compiler
                                .eval
                                .module_env
                                .frozen_heap()
                                .alloc_str(&ident.node.ident),
                        ));
                    }
                }
                AssignTargetP::Tuple(values) => {
                    for value in values {
                        visit(compiler, value, result);
                    }
                }
                AssignTargetP::Dot(..) | AssignTargetP::Index(..) => {}
            }
        }
        let mut result = Vec::new();
        match &stmt.node {
            StmtP::Assign(assign) => visit(self, &assign.lhs, &mut result),
            StmtP::Def(def) => {
                if let Slot::Module(slot) = self
                    .scope_data
                    .get_assign_ident_slot(&def.name, &self.codemap)
                    .0
                {
                    result.push((
                        slot,
                        self.eval
                            .module_env
                            .frozen_heap()
                            .alloc_str(&def.name.node.ident),
                    ));
                }
            }
            _ => {}
        }
        result
    }

    fn eval_load(&mut self, load: Spanned<&LoadP<CstPayload>>) -> Result<(), EvalException> {
        let name = &load.node.module.node;

        let span = FrameSpan::new(FrozenFileSpan::new(self.codemap, load.span));

        let loadenv = match self.eval.loader.as_ref() {
            None => {
                return Err(add_span_to_expr_error(
                    crate::Error::new_other(ModuleError::NoImportsAvailable(name.to_owned())),
                    span,
                    self.eval,
                ));
            }
            Some(loader) => expr_throw(loader.load(name), span, self.eval)?,
        };

        for load_arg in &load.node.args {
            let (slot, _captured) = self
                .scope_data
                .get_assign_ident_slot(&load_arg.local, &self.codemap);
            let slot = match slot {
                Slot::Local(..) => unreachable!("symbol need to be resolved to module"),
                Slot::Module(slot) => slot,
            };
            let value = expr_throw(
                self.eval
                    .module_env
                    .load_symbol(&loadenv, &load_arg.their.node),
                FrameSpan::new(FrozenFileSpan::new(self.codemap, load_arg.span())),
                self.eval,
            )?;
            self.eval.set_slot_module_from_load(slot, value)
        }

        Ok(())
    }

    /// Compile and evaluate regular statement.
    /// Regular statement is a statement which is not `load` or a sequence of statements.
    fn eval_regular_top_level_stmt(
        &mut self,
        stmt: &mut CstStmt,
        local_names: FrozenRef<'static, [FrozenStringValue]>,
    ) -> Result<Value<'v>, EvalException> {
        let exports = self.function_exports(stmt);
        let export_span = FrameSpan::new(FrozenFileSpan::new(self.codemap, stmt.span));
        if matches!(stmt.node, StmtP::Statements(_) | StmtP::Load(_)) {
            return Err(EvalException::new_anyhow(
                ModuleError::UnexpectedStatement.into(),
                stmt.span,
                &self.codemap,
            ));
        }

        let compiled = self
            .module_top_level_stmt(stmt)
            .map_err(|e| e.into_eval_exception())?;
        // Lowered IR owns its values and spans; retire syntax before bytecode
        // construction. Keep definitions for dynamically enabled final typechecking.
        if !matches!(stmt.node, StmtP::Def(_)) {
            stmt.node = StmtP::Pass;
        }
        let bc = compiled.as_bc(
            &self.compile_context(false),
            local_names,
            0,
            self.eval.module_env.frozen_heap(),
        );
        drop(compiled);
        // We don't preserve locals between top level statements.
        // That is OK for now: the only locals used in module evaluation
        // are comprehension bindings.
        let local_count = local_names.len().try_into().unwrap();
        let result = alloca_frame(
            self.eval,
            local_count,
            bc.max_stack_size,
            bc.max_loop_depth,
            |eval| eval.eval_bc(const_frozen_string!("module").to_value(), &bc),
        )?;
        export_bindings(self.eval, &exports, export_span)?;
        Ok(result)
    }

    fn prepare_regular_top_level_stmt(
        &mut self,
        stmt: &mut CstStmt,
        local_names: FrozenRef<'static, [FrozenStringValue]>,
    ) -> Result<PreparedStatement, EvalException> {
        if matches!(stmt.node, StmtP::Statements(_) | StmtP::Load(_)) {
            return Err(EvalException::new_anyhow(
                ModuleError::UnexpectedStatement.into(),
                stmt.span,
                &self.codemap,
            ));
        }
        let exports = self.function_exports(stmt);
        let span = FrameSpan::new(FrozenFileSpan::new(self.codemap, stmt.span));
        let stmt = self
            .module_top_level_stmt(stmt)
            .map_err(|e| e.into_eval_exception())?;
        Ok(PreparedStatement {
            exports,
            span,
            bytecode: stmt.as_bc(
                &self.compile_context(false),
                local_names,
                0,
                self.eval.module_env.frozen_heap(),
            ),
        })
    }

    #[allow(clippy::mut_mut)] // Another false positive.
    fn eval_top_level_stmt(
        &mut self,
        stmt: &mut CstStmt,
        local_names: FrozenRef<'static, [FrozenStringValue]>,
    ) -> Result<Value<'v>, EvalException> {
        let mut stmts = top_level_stmts_mut(stmt);

        if stmts.len() != self.top_level_stmt_count {
            return Err(EvalException::new_anyhow(
                ModuleError::TopLevelStmtCountMismatch.into(),
                stmt.span,
                &self.codemap,
            ));
        }

        let mut last = Value::new_none();
        for stmt in stmts.iter_mut() {
            self.populate_types_in_stmt(stmt)?;

            match &mut stmt.node {
                StmtP::Load(load) => {
                    self.eval_load(Spanned {
                        node: load,
                        span: stmt.span,
                    })?;
                    last = Value::new_none();
                }
                _ => last = self.eval_regular_top_level_stmt(stmt, local_names)?,
            }
        }

        self.typecheck(&mut stmts)?;

        Ok(last)
    }

    fn typecheck(&mut self, stmts: &mut [&mut CstStmt]) -> Result<(), EvalException> {
        let typecheck = self.eval.static_typechecking || self.typecheck;
        if !typecheck {
            return Ok(());
        }

        let oracle = TypingOracleCtx {
            codemap: &self.codemap,
        };
        let module_var_types = self.mk_module_var_types();
        for top in stmts.iter_mut() {
            if let StmtP::Def(_) = &mut top.node {
                let BindingsCollect { bindings, .. } = BindingsCollect::collect_one(
                    top,
                    TypecheckMode::Compiler,
                    &self.codemap,
                    &mut Vec::new(),
                )
                .map_err(InternalError::into_eval_exception)?;
                let (errors, ..) = match solve_bindings(bindings, oracle, &module_var_types) {
                    Ok(x) => x,
                    Err(e) => return Err(e.into_eval_exception()),
                };

                if let Some(error) = errors.into_iter().next() {
                    return Err(error.into_eval_exception());
                }
            }
        }

        Ok(())
    }

    fn mk_module_var_types(&self) -> ModuleVarTypes {
        let types = self
            .eval
            .module_env
            .values_by_slot_id()
            .into_iter()
            .map(|(module_slot_id, value)| (module_slot_id, Ty::of_value(value)))
            .collect();
        ModuleVarTypes { types }
    }

    pub(crate) fn eval_module(
        &mut self,
        mut stmt: CstStmt,
        local_names: FrozenRef<'static, [FrozenStringValue]>,
    ) -> Result<Value<'v>, EvalException> {
        self.enter_scope(ScopeId::module());
        let value = self.eval_top_level_stmt(&mut stmt, local_names)?;
        self.exit_scope();
        assert!(self.locals.is_empty());
        Ok(value)
    }

    pub(crate) fn prepare_module(
        &mut self,
        mut stmt: CstStmt,
        local_names: FrozenRef<'static, [FrozenStringValue]>,
    ) -> Result<PreparedModuleBytecode, EvalException> {
        self.enter_scope(ScopeId::module());
        let result = (|| {
            let mut stmts = top_level_stmts_mut(&mut stmt);
            if stmts.len() != self.top_level_stmt_count {
                return Err(EvalException::new_anyhow(
                    ModuleError::TopLevelStmtCountMismatch.into(),
                    stmt.span,
                    &self.codemap,
                ));
            }
            let mut bytecode = Vec::with_capacity(stmts.len());
            for stmt in stmts.iter_mut() {
                self.populate_types_in_stmt(stmt)?;
                bytecode.push(self.prepare_regular_top_level_stmt(stmt, local_names)?);
            }
            Ok(PreparedModuleBytecode {
                local_names,
                bytecode,
            })
        })();
        self.exit_scope();
        assert!(self.locals.is_empty());
        result
    }
}
