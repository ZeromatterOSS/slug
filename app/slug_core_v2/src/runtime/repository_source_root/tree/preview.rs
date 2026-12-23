//! Optional read-ahead for known rule inputs. No second file-content read
//! or publication. The sealed reader must still prove each candidate.
use slug_workspace_v2::NormalizedAbsolutePath;
use slug_workspace_v2::PathObservationOperation;
use slug_workspace_v2::PathObservationResult;
use slug_workspace_v2::PathOperationResult;

use super::*;

const MAX_FILE: usize = 8 * 1024;

pub(in crate::runtime::repository_physical_root::source) struct Preview {
    pub(in crate::runtime::repository_physical_root::source) epoch: PathObservationEpoch,
    _credit: ResourceCredit,
}

pub(super) struct Capture {
    paths: &'static [&'static str],
    rows: Vec<(&'static str, usize, Vec<u8>)>,
    credit: ResourceCredit,
}

impl Capture {
    pub(super) fn new(
        reservation: &Reservation,
        resources: &Arc<RepositoryRootResources>,
        scope: &SourceServiceScope,
    ) -> Option<Self> {
        let paths = scope.source_preview(reservation.request())?;
        // Cover scratch, joined keys, map/Arc headers and the overlap when
        // moving up to three short bodies from the walk into shared storage.
        let root = reservation.display_root().as_path().as_os_str().len();
        let charge = paths.iter().try_fold(4096usize, |n, path| {
            let joined = root.checked_add(1)?.checked_add(path.len())?;
            let key = joined.checked_mul(4)?;
            n.checked_add(2048 + 2 * MAX_FILE)?.checked_add(key)
        })?;
        let credit = resources.reserve_optional(charge, 0, 0).ok()?;
        Some(Self {
            paths,
            rows: walk_storage(paths.len()).ok()?,
            credit,
        })
    }

    pub(super) fn sink(
        &mut self,
        path: &Path,
        size: i64,
    ) -> Option<impl FnMut(&[u8]) -> io::Result<()> + '_> {
        let size = usize::try_from(size).ok().filter(|&n| n <= MAX_FILE)?;
        let path = path.to_str()?;
        let &name = self.paths.iter().find(|&&name| name == path)?;
        if self.rows.len() >= self.paths.len() {
            return None;
        }
        self.rows.push((name, size, walk_storage(size).ok()?));
        let body = &mut self.rows.last_mut()?.2;
        Some(move |bytes: &[u8]| {
            if bytes.len() > size - body.len() {
                return Err(io::Error::other("source grew during digest walk"));
            }
            body.extend_from_slice(bytes);
            Ok(())
        })
    }

    pub(super) fn finish(self, reservation: &Reservation) -> Option<Box<Preview>> {
        if self.rows.is_empty() {
            return None;
        }
        let root = reservation.display_root().as_path();
        let namespace = PathObservationNamespace::Materialization(reservation.instance());
        let mut selected = walk_storage(self.rows.len()).ok()?;
        for (path, size, body) in self.rows {
            if body.len() != size {
                return None;
            }
            let key = PathObservationDemand::new(
                namespace,
                NormalizedAbsolutePath::new(root.join(path)).ok()?,
                PathObservationOperation::FileBytes,
            );
            selected.push((
                key,
                PathObservationResult::FileBytes(PathOperationResult::Present(body.into())),
            ));
        }
        Some(Box::new(Preview {
            epoch: PathObservationEpoch::new(selected).ok()?,
            _credit: self.credit,
        }))
    }
}

const LIMIT: usize = 512 * 1024 * 1024;

fn fixture() -> (
    tempfile::TempDir,
    Arc<Request>,
    Arc<RepositoryRootResources>,
    Arc<SourceServiceScope>,
) {
    use std::time::Duration;
    use std::time::Instant;

    use crate::runtime::dice::source_service::SourceServiceLimits;
    use crate::runtime::dice::workspace_source_request_for_test;

    let workspace = tempfile::tempdir().unwrap();
    let request = workspace_source_request_for_test(workspace.path(), 1);
    let resources = RepositoryRootResources::new(
        RepositoryRootResourceLimits::new(LIMIT, 512, 8 * 1024 * 1024 * 1024).unwrap(),
    )
    .unwrap();
    let work = Instant::now() + Duration::from_secs(10);
    let scope = SourceServiceScope::new_command(
        request.workspace().clone(),
        work,
        work + Duration::from_secs(1),
        SourceServiceLimits::default(),
        resources.clone(),
    )
    .unwrap();
    (workspace, request, resources, scope)
}

#[test]
fn source_preview_is_scoped_to_one_snapshot_and_restores_on_error() {
    use crate::runtime::dice::workspace_source_request_for_test;

    let (workspace, request, _, scope) = fixture();
    let other = workspace_source_request_for_test(workspace.path(), 1);
    assert_eq!(request, other);
    assert!(!Arc::ptr_eq(&request, &other));
    assert_eq!(scope.with_source_preview(&request, &[], || ()), None);
    assert_eq!(
        scope.with_source_preview(&request, &["a", "b", "c", "d"], || ()),
        None
    );
    let result = scope.with_source_preview(&request, &["a"], || {
        assert_eq!(scope.source_preview(&request), Some(["a"].as_slice()));
        assert!(scope.source_preview(&other).is_none());
        assert!(scope.with_source_preview(&other, &["b"], || ()).is_none());
        Err::<(), _>("refused")
    });
    assert_eq!(result, Some(Err("refused")));
    assert!(scope.source_preview(&request).is_none());
}

#[test]
fn source_preview_retains_only_complete_named_bytes_under_credit() {
    use slug_workspace_v2::PathObservationInstanceId;

    let (_workspace, request, resources, scope) = fixture();
    let root = NormalizedAbsolutePath::new("/__slug_repositories__/s1/kernel").unwrap();
    let slot = Reservation::new(
        request.clone(),
        root.clone(),
        PathObservationInstanceId::new(1),
    )
    .unwrap();
    let baseline = resources.snapshot().retained_bytes;
    let allocate = || Capture::new(&slot, &resources, &scope);
    assert!(allocate().is_none());
    let result = scope
        .with_source_preview(&request, &["a", "b"], || {
            let held = resources.reserve(LIMIT - baseline, 0, 0).unwrap();
            assert!(allocate().is_none());
            drop(held);
            let mut short = allocate().unwrap();
            short.sink(Path::new("a"), 4).unwrap()(b"abc").unwrap();
            assert!(short.finish(&slot).is_none());
            let mut capture = allocate().unwrap();
            assert!(capture.sink(Path::new("other/a"), 1).is_none());
            assert!(capture.sink(Path::new("a"), MAX_FILE as i64 + 1).is_none());
            assert!(capture.sink(Path::new("a"), -1).is_none());
            {
                let mut push = capture.sink(Path::new("b"), 3).unwrap();
                push(b"a").unwrap();
                push(b"bc").unwrap();
                assert!(push(b"d").is_err());
            }
            capture.sink(Path::new("a"), 1).unwrap()(b"x").unwrap();
            capture.finish(&slot).unwrap()
        })
        .unwrap();
    assert!(resources.snapshot().retained_bytes > baseline);
    for (path, expected) in [("a", &b"x"[..]), ("b", &b"abc"[..])] {
        let key = PathObservationDemand::new(
            PathObservationNamespace::Materialization(slot.instance()),
            NormalizedAbsolutePath::new(root.as_path().join(path)).unwrap(),
            PathObservationOperation::FileBytes,
        );
        assert_eq!(
            result.epoch.get(&key).unwrap().as_ref(),
            &PathObservationResult::FileBytes(PathOperationResult::Present(Arc::from(expected)))
        );
    }
    drop(result);
    assert_eq!(resources.snapshot().retained_bytes, baseline);
}
