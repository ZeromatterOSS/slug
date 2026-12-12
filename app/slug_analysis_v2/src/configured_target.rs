/*
 * Copyright (c) Meta Platforms, Inc. and affiliates.
 *
 * This source code is dual-licensed under either the MIT license found in the
 * LICENSE-MIT file in the root directory of this source tree or the Apache
 * License, Version 2.0 found in the LICENSE-APACHE file in the root directory
 * of this source tree. You may select, at your option, one of the
 * above-listed licenses.
 */

use std::sync::Arc;

use allocative::Allocative;
use compact_str::CompactString;
use slug_identity_v2::CanonicalLabel;
use slug_loading_v2::AttributeProvenance;

use crate::exec_group::ConfiguredExecGroup;
use crate::key::ConfiguredNodeKey;
use crate::key::ConfiguredTargetKey;

#[derive(Debug, Clone, Eq, PartialEq, Allocative)]
pub struct ConfiguredEdge {
    target: ConfiguredNodeKey,
    kind: ConfiguredEdgeKind,
    attribute_visibility: Option<AttributeVisibility>,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Allocative)]
struct AttributeVisibility {
    provenance: AttributeProvenance,
    implicit: bool,
}

impl ConfiguredEdge {
    pub fn new(target: ConfiguredNodeKey, kind: ConfiguredEdgeKind) -> Self {
        Self {
            target,
            kind,
            attribute_visibility: None,
        }
    }

    pub(crate) fn with_attribute_visibility(
        mut self,
        provenance: AttributeProvenance,
        implicit: bool,
    ) -> Self {
        debug_assert!(matches!(&self.kind, ConfiguredEdgeKind::Attribute { .. }));
        self.attribute_visibility = Some(AttributeVisibility {
            provenance,
            implicit,
        });
        self
    }

    pub fn attribute_provenance(&self) -> Option<AttributeProvenance> {
        self.attribute_visibility.map(|value| value.provenance)
    }
    pub fn target(&self) -> &ConfiguredNodeKey {
        &self.target
    }
    pub fn kind(&self) -> &ConfiguredEdgeKind {
        &self.kind
    }
    pub fn configured_target(&self) -> Option<&ConfiguredTargetKey> {
        self.target.configured_target()
    }
    pub fn implicit(&self) -> bool {
        self.attribute_visibility
            .map_or_else(|| self.kind.implicit(), |value| value.implicit)
    }
    pub fn tool(&self) -> bool {
        self.kind.tool()
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Allocative)]
pub enum ConfiguredAttributeDependency {
    Target,
    Exec(ConfiguredExecGroup),
    Starlark {
        outputs: Arc<[CanonicalLabel]>,
        exec_group: Option<ConfiguredExecGroup>,
    },
}

impl ConfiguredAttributeDependency {
    pub fn tool(&self) -> bool {
        matches!(
            self,
            Self::Exec(_)
                | Self::Starlark {
                    exec_group: Some(_),
                    ..
                }
        )
    }

    pub fn exec_group(&self) -> Option<&ConfiguredExecGroup> {
        match self {
            Self::Exec(group) => Some(group),
            Self::Starlark {
                exec_group: Some(group),
                ..
            } => Some(group),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Allocative)]
pub enum ConfiguredEdgeKind {
    Attribute {
        attribute: CompactString,
        index: u32,
        hidden: bool,
        dependency: ConfiguredAttributeDependency,
    },
    AliasActual {
        rule_class: Option<CompactString>,
    },
    GeneratedBy,
    Source,
    DeclaringVisibility,
    PackageDefaultVisibility,
    PackageGroupInclude {
        index: u32,
    },
    ToolchainRequirement,
    SelectedToolchainImplementation,
    CandidateExecutionPlatform {
        index: u32,
    },
    HostPlatform,
    PlatformConstraint {
        index: u32,
    },
    ConstraintSetting,
    FunctionTransitionAllowlist,
    /// The configured target tested by a direct select() condition.
    SelectorCondition,
}

impl ConfiguredEdgeKind {
    pub(crate) fn rule_visibility(source: &slug_loading_v2::VisibilitySource) -> Self {
        match source {
            slug_loading_v2::VisibilitySource::PackageDefault => Self::PackageDefaultVisibility,
            _ => Self::DeclaringVisibility,
        }
    }

    pub fn implicit(&self) -> bool {
        matches!(
            self,
            Self::Attribute { hidden: true, .. }
                | Self::PackageDefaultVisibility
                | Self::PackageGroupInclude { .. }
                | Self::ToolchainRequirement
                | Self::SelectedToolchainImplementation
                | Self::CandidateExecutionPlatform { .. }
                | Self::HostPlatform
                | Self::PlatformConstraint { .. }
                | Self::ConstraintSetting
                | Self::FunctionTransitionAllowlist
        )
    }
    pub fn tool(&self) -> bool {
        matches!(
            self,
            Self::Attribute {
                dependency,
                ..
            } if dependency.tool()
        )
    }
}
