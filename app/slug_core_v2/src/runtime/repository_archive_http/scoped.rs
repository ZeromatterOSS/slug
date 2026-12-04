//! Owned diagnostic archive transport. Baseline capture remains separate.
use super::*;
use crate::runtime::dice::source_service::SourceBufferSite;
use crate::runtime::dice::source_service::SourceBufferUnit;
#[cfg(all(test, target_os = "linux"))]
use crate::runtime::dice::source_service::SourceChargeDomain;
#[cfg(all(test, target_os = "linux"))]
use crate::runtime::dice::source_service::SourceChargeIdentity;
#[cfg(all(test, target_os = "linux"))]
use crate::runtime::dice::source_service::SourceChargePhase;
use crate::runtime::dice::source_service::SourceHttpAdmission;
use crate::runtime::dice::source_service::request_scoped;

fn charge_archive(
    scope: &SourceServiceScope,
    #[cfg(all(test, target_os = "linux"))] domain: SourceChargeDomain,
    #[cfg(all(test, target_os = "linux"))] checksum: ArchiveChecksum,
) -> Result<(), source_service::SourceServiceError> {
    #[cfg(all(test, target_os = "linux"))]
    {
        let (result, record) = scope.charge_source_with_record_for_test(1, domain);
        if let Some(record) = record {
            let expected = checksum.expected();
            scope.report_source_charge_for_test(
                record,
                SourceChargePhase::Unassociated,
                expected
                    .as_ref()
                    .map_or(SourceChargeIdentity::Anonymous, |digest| {
                        SourceChargeIdentity::PinnedArchive {
                            digest,
                            verification: !checksum.stores_bytes(),
                        }
                    }),
            );
        }
        result
    }
    #[cfg(not(all(test, target_os = "linux")))]
    {
        scope.charge(SourceCounter::SourceAttempts, 1)
    }
}

// The physical distdir attempt uses the same local-source census as file capture.
pub(super) fn charge_distdir_capture(
    scope: &SourceServiceScope,
    #[cfg(all(test, target_os = "linux"))] checksum: ArchiveChecksum,
) -> Result<(), String> {
    charge_archive(
        scope,
        #[cfg(all(test, target_os = "linux"))]
        SourceChargeDomain::ArchiveFile,
        #[cfg(all(test, target_os = "linux"))]
        checksum,
    )
    .map_err(|error| error.to_string())
}

pub(super) fn capture_urls(
    urls: &[String],
    integrity: [u8; 32],
    limit: u64,
    subject: &'static str,
    runtime: &tokio::runtime::Runtime,
    active: &dyn Fn() -> bool,
    scope: &Arc<SourceServiceScope>,
) -> Result<tempfile::NamedTempFile, ArchiveMaterializationError> {
    capture_urls_into(
        urls,
        limit,
        subject,
        runtime,
        active,
        scope,
        &ArchiveDestination::named(integrity),
    )
}

pub(super) fn capture_urls_into<W: Write, T, E: From<ArchiveMaterializationError>>(
    urls: &[impl AsRef<str>],
    limit: u64,
    subject: &'static str,
    runtime: &tokio::runtime::Runtime,
    active: &dyn Fn() -> bool,
    scope: &Arc<SourceServiceScope>,
    destination: &ArchiveDestination<'_, W, T, E>,
) -> Result<T, E> {
    let expected = destination.checksum.expected();
    let mut last = None;
    for url in urls {
        let url = url.as_ref();
        scope
            .check()
            .map_err(|e| ArchiveMaterializationError::transport(e.to_string()))?;
        if expected.is_none() {
            check_address(scope, url).map_err(ArchiveMaterializationError::transport)?;
            // Omitted checksums use the existing fresh URL policy. Drop address
            // scratch before the disjoint acquisition phase.
            let ignored = {
                let _address_credit = scope
                    .reserve_buffer_at(64 * 1024, SourceBufferSite::ArchiveAddress)
                    .map_err(|e| ArchiveMaterializationError::transport(e.to_string()))?;
                slug_bzlmod_v2::generated_repository_archive_is_ignored_http_url(url)
            };
            if ignored {
                continue;
            }
        }
        let failure = match capture_one_with_checksum(
            url,
            destination.checksum,
            limit,
            subject,
            runtime,
            active,
            scope,
            destination.open,
        ) {
            Ok(capture) => {
                if let Some(capture) = (destination.accept)(capture)? {
                    #[cfg(all(target_os = "linux", feature = "native-probe-observer"))]
                    if matches!(
                        destination.checksum,
                        ArchiveChecksum::Sealed(_) | ArchiveChecksum::VerifyOnly(_)
                    ) && is_file_url(url)
                    {
                        crate::runtime::probe_observer::record_source_admission(
                            crate::runtime::probe_observer::SourceAdmission::ArchiveFile,
                        );
                    }
                    return Ok(capture);
                }
                format!("BCR {subject} SHA-256 SRI mismatch")
            }
            Err(error) => error,
        };
        scope
            .check()
            .map_err(|e| ArchiveMaterializationError::transport(e.to_string()))?;
        last = Some(failure);
    }
    Err(
        ArchiveMaterializationError::transport(last.unwrap_or_else(|| {
            if expected.is_some() {
                "no archive URL"
            } else {
                "no checksum-eligible archive URL"
            }
            .into()
        }))
        .into(),
    )
}

pub(super) fn capture_one(
    original: &str,
    integrity: [u8; 32],
    limit: u64,
    subject: &str,
    runtime: &tokio::runtime::Runtime,
    active: &dyn Fn() -> bool,
    scope: &Arc<SourceServiceScope>,
) -> Result<tempfile::NamedTempFile, String> {
    capture_one_with_checksum(
        original,
        ArchiveChecksum::Streamed(integrity),
        limit,
        subject,
        runtime,
        active,
        scope,
        tempfile::NamedTempFile::new,
    )
}

fn is_file_url(original: &str) -> bool {
    original
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file:"))
}

fn capture_one_with_checksum<C: Write>(
    original: &str,
    policy: ArchiveChecksum,
    limit: u64,
    subject: &str,
    runtime: &tokio::runtime::Runtime,
    active: &dyn Fn() -> bool,
    scope: &Arc<SourceServiceScope>,
    create: fn() -> std::io::Result<C>,
) -> Result<C, String> {
    let live = || {
        scope.check().map_err(|e| e.to_string())?;
        if !active() {
            return Err("repository session is no longer active".into());
        }
        Ok(())
    };
    live()?;
    check_address(scope, original)?;
    // Covers the bounded parsed URL plus old/new redirect spellings concurrently.
    let _address_credit = scope
        .reserve_buffer_at(64 * 1024, SourceBufferSite::ArchiveAddress)
        .map_err(|e| e.to_string())?;
    if is_file_url(original) {
        charge_archive(
            scope,
            #[cfg(all(test, target_os = "linux"))]
            SourceChargeDomain::ArchiveFile,
            #[cfg(all(test, target_os = "linux"))]
            policy,
        )
        .map_err(|e| e.to_string())?;
        let capture = create().map_err(|_| "creating source capture failed")?;
        let capture = super::super::repository_archive_file::capture_file_with_checksum(
            original,
            capture,
            policy,
            limit,
            subject,
            active,
            Some(scope),
        )?;
        live()?;
        return Ok(capture);
    }
    let mut url = url::Url::parse(original).map_err(|_| "invalid source URL")?;
    validate_https(&url)?;
    #[cfg(all(test, target_os = "linux"))]
    if let Some(path) = policy
        .expected()
        .and_then(|integrity| scope.offline_archive_path_for_test(original, &integrity))
    {
        charge_archive(scope, SourceChargeDomain::ArchiveFile, policy)
            .map_err(|e| e.to_string())?;
        let capture = create().map_err(|_| "creating source capture failed")?;
        let capture = super::super::repository_archive_file::capture_path_with_checksum(
            path.as_path(),
            capture,
            policy,
            limit,
            subject,
            active,
            Some(scope),
        )
        .map_err(super::super::repository_archive_file::FileCaptureError::into_message)?;
        live()?;
        return Ok(capture);
    }
    charge_archive(
        scope,
        #[cfg(all(test, target_os = "linux"))]
        SourceChargeDomain::ArchiveHttps,
        #[cfg(all(test, target_os = "linux"))]
        policy,
    )
    .map_err(|e| e.to_string())?;
    let mut capture = create().map_err(|_| "creating source capture failed")?;
    for redirect in 0..=MAX_REDIRECTS {
        live()?;
        validate_https(&url)?;
        if redirect != 0 {
            charge_archive(
                scope,
                #[cfg(all(test, target_os = "linux"))]
                SourceChargeDomain::ArchiveRedirect,
                #[cfg(all(test, target_os = "linux"))]
                policy,
            )
            .map_err(|e| e.to_string())?;
        }
        let mut response =
            runtime.block_on(request_scoped(scope, &url, SourceHttpAdmission::Archive))?;
        let status = response.status();
        if redirect_status(status) {
            let location = response
                .headers()
                .get(hyper::header::LOCATION)
                .map(|v| {
                    if v.as_bytes().len() > 8192 {
                        return Err(scope
                            .poison_buffer_limit_at(
                                SourceBufferSite::RedirectLength,
                                v.as_bytes().len(),
                                8192,
                                SourceBufferUnit::Bytes,
                            )
                            .to_string());
                    }
                    v.to_str()
                        .map(str::to_owned)
                        .map_err(|_| "invalid redirect Location".to_owned())
                })
                .transpose()
                .map_err(|_| "invalid redirect Location");
            let disposal = runtime.block_on(response.dispose());
            let location = location?.ok_or("redirect response missing Location")?;
            disposal?;
            live()?;
            if redirect == MAX_REDIRECTS {
                return Err("BCR archive rejected the 40th redirect".into());
            }
            url = url.join(&location).map_err(|_| "invalid redirect URL")?;
            check_address(scope, url.as_str())?;
            continue;
        }
        if status != hyper::StatusCode::OK && status != hyper::StatusCode::PARTIAL_CONTENT {
            let _ = runtime.block_on(response.dispose());
            live()?;
            return Err(format!("HTTP status {status}"));
        }
        let length = response
            .headers()
            .get(hyper::header::CONTENT_LENGTH)
            .map(|v| {
                v.to_str()
                    .ok()
                    .and_then(|s| s.parse::<u64>().ok())
                    .ok_or("invalid Content-Length")
            })
            .transpose();
        let body_result = (|| {
            if length?.is_some_and(|n| n > limit) {
                return Err(scope
                    .poison(source_service::SourceServiceError::Limit(
                        SourceCounter::TransferBytes,
                    ))
                    .to_string());
            }
            let mut written = 0u64;
            let mut checksum = policy.streaming();
            loop {
                live()?;
                let Some(bytes) = runtime.block_on(response.next_data())? else {
                    break;
                };
                scope
                    .charge(SourceCounter::TransferBytes, bytes.len() as u64)
                    .map_err(|e| e.to_string())?;
                written = written
                    .checked_add(bytes.len() as u64)
                    .filter(|n| *n <= limit)
                    .ok_or_else(|| {
                        scope
                            .poison(source_service::SourceServiceError::Limit(
                                SourceCounter::TransferBytes,
                            ))
                            .to_string()
                    })?;
                if policy.stores_bytes() {
                    source_service::write_counted(&mut capture, &bytes, active, Some(scope))
                        .map_err(|e| e.to_string())?;
                }
                checksum.update(&bytes);
            }
            if policy.stores_bytes() {
                capture
                    .flush()
                    .map_err(|_| "flushing source capture failed")?;
            }
            if !checksum.matches_expected() {
                return Err(format!("BCR {subject} SHA-256 SRI mismatch"));
            }
            live()
        })();
        let disposal = runtime.block_on(response.dispose());
        body_result?;
        disposal?;
        live()?;
        return Ok(capture);
    }
    Err("BCR archive rejected the 40th redirect".into())
}

fn check_address(scope: &Arc<SourceServiceScope>, text: &str) -> Result<(), String> {
    scope.check().map_err(|e| e.to_string())?;
    if text.len() > 8192 {
        return Err(scope
            .poison_buffer_limit_at(
                SourceBufferSite::ArchiveUrlLength,
                text.len(),
                8192,
                SourceBufferUnit::Bytes,
            )
            .to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use slug_workspace_v2::NormalizedAbsolutePath;

    use super::*;
    use crate::runtime::dice::source_service::SourceServiceError;
    use crate::runtime::dice::source_service::SourceServiceLimits;
    fn scope() -> Arc<SourceServiceScope> {
        let work = Instant::now() + Duration::from_secs(2);
        SourceServiceScope::new_for_test(
            NormalizedAbsolutePath::new("/workspace").unwrap(),
            work,
            work + Duration::from_secs(1),
            SourceServiceLimits::default(),
        )
        .unwrap()
    }
    #[test]
    fn diagnostic_address_bound_refuses_before_capture_or_source_attempt() {
        let own = scope();
        check_address(&own, &"x".repeat(8192)).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        assert!(
            capture_one(
                &"x".repeat(8193),
                [0; 32],
                1,
                "test",
                &runtime,
                &|| true,
                &own
            )
            .is_err()
        );
        assert_eq!(own.check(), Err(SourceServiceError::BufferLimit));
        assert_eq!(own.snapshot().source_attempts, 0);
        assert_eq!(own.snapshot().transferred_bytes, 0);
        assert_eq!(own.snapshot().written_bytes, 0);
        assert_eq!(own.snapshot().live_buffer_bytes, 0);
    }
}
