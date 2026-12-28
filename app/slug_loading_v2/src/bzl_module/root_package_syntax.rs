//! Pure BUILD syntax below the normal parent's fresh source and observation frontier.
use super::*;
use crate::source_parse_observation::SourceParseDomain;
use crate::source_parse_observation::SourceParseTicket;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Allocative)]
pub(super) struct RootPackageSyntaxKey {
    pub(super) package: RootPackageLoadKey,
    pub(super) mode: HostPackageLoadMode,
}
impl fmt::Display for RootPackageSyntaxKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "root-package-syntax:{:?}:{}", self.mode, self.package)
    }
}

#[derive(Allocative)]
pub(super) struct RootPackageSyntax {
    pub(super) bytes: Arc<[u8]>,
    pub(super) logical_path: NormalizedAbsolutePath,
    pub(super) relative_build: Arc<[u8]>,
    pub(super) result: Result<Arc<[String]>, RootPackageLoadError>,
}
impl fmt::Debug for RootPackageSyntax {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RootPackageSyntax")
            .field("logical_path", &self.logical_path)
            .field("source_bytes", &self.bytes.len())
            .field(
                "load_count",
                &self.result.as_ref().ok().map(|loads| loads.len()),
            )
            .finish()
    }
}
impl PartialEq for RootPackageSyntax {
    fn eq(&self, other: &Self) -> bool {
        (Arc::ptr_eq(&self.bytes, &other.bytes) || self.bytes == other.bytes)
            && self.logical_path == other.logical_path
            && self.relative_build == other.relative_build
            && self.result == other.result
    }
}
impl Eq for RootPackageSyntax {}

pub(super) fn parse_root_package_source(
    source: &RootPackageSource,
    package: &PackagePath,
) -> Result<AstModule, RootPackageLoadError> {
    // UTF-8 failure precedes filename conversion and parsing, as in the parent.
    let shared = SharedSource::new(source.bytes().dupe()).map_err(|_| {
        RootPackageLoadError::new(RootPackageLoadErrorInner::Input(
            HostSourceInputError::UnsupportedSourceEncoding {
                logical_path: source.logical_path().dupe(),
            },
        ))
    })?;
    let name = host_source_name(source)
        .map_err(|error| RootPackageLoadError::new(RootPackageLoadErrorInner::Input(error)))?;
    AstModule::parse_shared_with_string_encoding(
        &name,
        shared,
        &Dialect::Bazel,
        StringEncoding::BazelInternal,
    )
    .map_err(|error| {
        RootPackageLoadError::new(RootPackageLoadErrorInner::Parse {
            package: package.clone(),
            message: Arc::from(error.to_string()),
        })
    })
}

impl RootPackageSyntax {
    #[cfg(test)]
    pub(super) fn from_source(source: &RootPackageSource, package: &PackagePath) -> Self {
        Self::from_source_observed(source, package, None)
    }

    fn from_source_observed(
        source: &RootPackageSource,
        package: &PackagePath,
        mut ticket: Option<SourceParseTicket>,
    ) -> Self {
        let parsed = parse_root_package_source(source, package);
        if let Some(ticket) = ticket.as_mut() {
            ticket.after_parse(parsed.is_ok());
        }
        let result = parsed.map(|ast| {
            let loads: Arc<[String]> = ast
                .loads()
                .into_iter()
                .map(|load| load.module_id.to_owned())
                .collect::<Vec<_>>()
                .into();
            drop(ast);
            loads
        });
        if let Some(ticket) = ticket.as_mut() {
            // On errors no complete AstModule existed; this reports scratch completion only.
            ticket.after_scratch_drop();
        }
        Self {
            bytes: source.bytes().dupe(),
            logical_path: source.logical_path().dupe(),
            relative_build: source.relative_path().dupe(),
            result,
        }
    }
}

// Only complete source-bound metadata, including pure parse/input errors, is reusable.
pub(super) type RootPackageSyntaxOutcome =
    Result<Arc<RootPackageSyntax>, RootPackageLoadDriverOutcome>;
#[async_trait]
impl Key for RootPackageSyntaxKey {
    type Value = RootPackageSyntaxOutcome;
    async fn compute(&self, ctx: &mut DiceComputations, _: &CancellationContext) -> Self::Value {
        let child = match self.mode {
            HostPackageLoadMode::Legacy => host_dice_invariant(
                ctx.compute(&RootPackageSourceKey::for_build(
                    self.package.workspace.dupe(),
                    self.package.package.clone(),
                ))
                .await,
            )
            .map(|value| Ok((value.as_ref().clone(), PathObservationEpoch::empty()))),
            HostPackageLoadMode::Observed => host_dice_invariant(
                ctx.compute(&RootPackageSourceObservationKey::for_build(
                    self.package.workspace.dupe(),
                    self.package.package.clone(),
                ))
                .await,
            )
            .map(|value| {
                value.map(|observed| (observed.result().clone(), observed.observations().dupe()))
            }),
        };
        let (source, observations) = match child {
            SourcePreparationOutcome::Need(need) => {
                return Err(SourcePreparationOutcome::Need(need));
            }
            SourcePreparationOutcome::Complete(Err(error)) => {
                return Err(SourcePreparationOutcome::Complete(Err(error)));
            }
            SourcePreparationOutcome::Complete(Ok(value)) => value,
        };
        let source = source.map_err(|error| {
            root_package_driver_complete(
                Err(RootPackageLoadError::new(
                    RootPackageLoadErrorInner::Source(error),
                )),
                observations,
            )
        })?;
        let parse_ticket = ModuleArenaObserver::from_context(ctx).and_then(|observer| {
            observer.admit_source_parse(SourceParseDomain::RootDiscovery, source.bytes().len())
        });
        let syntax = Arc::new(RootPackageSyntax::from_source_observed(
            &source,
            &self.package.package,
            parse_ticket,
        ));
        #[cfg(test)]
        if ctx
            .per_transaction_data()
            .data
            .get::<CaptureEvaluationEvents>()
            .is_ok()
        {
            ctx.store_evaluation_data(Arc::downgrade(&syntax))
                .expect("root syntax stores one Weak ownership witness");
        }
        Ok(syntax)
    }
    fn equality(x: &Self::Value, y: &Self::Value) -> bool {
        matches!((x, y), (Ok(x), Ok(y)) if Arc::ptr_eq(x, y) || x == y)
    }
    fn validity(value: &Self::Value) -> bool {
        value.is_ok()
    }
}
