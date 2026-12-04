//! Shared projection from a structural configuration and selected platform.

use std::fmt;
use std::sync::Arc;

use allocative::Allocative;
use async_trait::async_trait;
use dice::DiceComputations;
use dice::Key;
use dice_futures::cancellation::CancellationContext;
use slug_configuration_v2::SlugConfiguration;
use slug_identity_v2::CanonicalLabel;

use super::AnalysisError;
use crate::key::ConfigurationKey;

/// Execution projection is independent of the requesting rule and group.
/// The full source configuration and selected platform determine its result.
#[derive(Debug, Clone, Eq, PartialEq, Hash, Allocative)]
struct ExecutionConfigurationKey {
    source: ConfigurationKey,
    platform: CanonicalLabel,
}

impl fmt::Display for ExecutionConfigurationKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "execution-configuration:{}", self.platform)
    }
}

#[async_trait]
impl Key for ExecutionConfigurationKey {
    type Value = Result<SlugConfiguration, Arc<AnalysisError>>;

    async fn compute(
        &self,
        _ctx: &mut DiceComputations,
        _cancellations: &CancellationContext,
    ) -> Self::Value {
        self.source
            .slug_configuration()
            .expect("execution projection requires a structural configuration")
            .to_exec_for_platform(&self.platform)
            .map_err(|error| Arc::new(AnalysisError::message(error.to_string())))
    }

    fn equality(left: &Self::Value, right: &Self::Value) -> bool {
        matches!((left, right), (Ok(left), Ok(right)) if left == right)
    }

    fn validity(value: &Self::Value) -> bool {
        value.is_ok()
    }
}

pub(super) async fn execution_configuration(
    ctx: &mut DiceComputations<'_>,
    source: &ConfigurationKey,
    platform: &CanonicalLabel,
) -> Result<ConfigurationKey, AnalysisError> {
    ctx.compute(&ExecutionConfigurationKey {
        source: source.clone(),
        platform: platform.clone(),
    })
    .await
    .map_err(|error| AnalysisError::message(error.to_string()))?
    .map(ConfigurationKey::from_slug)
    .map_err(|error| error.as_ref().clone())
}

#[cfg(test)]
mod tests {
    use dice::DetectCycles;
    use dice::Dice;
    use slug_configuration_v2::HostPathFlavor;
    use slug_configuration_v2::native::host::ActionEnvironmentHost;
    use slug_configuration_v2::native::host::ActionEnvironmentHostOs;
    use slug_configuration_v2::native::host::AutoCpuToken;
    use slug_configuration_v2::native::host::HostConversionInputs;

    use super::*;

    #[tokio::test]
    async fn execution_projection_shares_storage_using_full_source_and_platform() {
        let host = HostConversionInputs::new(
            Some(AutoCpuToken::K8),
            Some(HostPathFlavor::Unix),
            None,
            Arc::from([]),
            Arc::from([]),
        )
        .unwrap()
        .with_action_environment_host(ActionEnvironmentHost::without_environment(
            ActionEnvironmentHostOs::Linux,
        ));
        let target = SlugConfiguration::default_target(&host).unwrap();
        let first = CanonicalLabel::parse("@@//platform:first").unwrap();
        let second = CanonicalLabel::parse("@@//platform:second").unwrap();
        let dice = Dice::builder().build(DetectCycles::Enabled);
        let mut ctx = dice.updater().commit().await;
        let initial = execution_configuration(
            &mut ctx,
            &ConfigurationKey::from_slug(target.clone()),
            &first,
        )
        .await
        .unwrap();
        let equal_target = SlugConfiguration::default_target(&host).unwrap();
        assert!(!Arc::ptr_eq(
            target.canonical_bytes_backing(),
            equal_target.canonical_bytes_backing(),
        ));
        let initial = initial.slug_configuration().unwrap();
        let mut ctx = ctx.into_updater().commit().await;
        let replay =
            execution_configuration(&mut ctx, &ConfigurationKey::from_slug(equal_target), &first)
                .await
                .unwrap();
        assert!(Arc::ptr_eq(
            initial.canonical_bytes_backing(),
            replay
                .slug_configuration()
                .unwrap()
                .canonical_bytes_backing(),
        ));
        let toggled = !target.incompatible_auto_exec_groups().unwrap();
        let modified = target.with_incompatible_auto_exec_groups(toggled);
        for (source, platform) in [(&target, &second), (&modified, &first), (initial, &first)] {
            let result = execution_configuration(
                &mut ctx,
                &ConfigurationKey::from_slug(source.clone()),
                platform,
            )
            .await
            .unwrap();
            assert_eq!(
                result.slug_configuration().unwrap(),
                &source.to_exec_for_platform(platform).unwrap(),
            );
        }
        assert_eq!(initial, &target.to_exec_for_platform(&first).unwrap());
    }
}
