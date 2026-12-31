use std::path::{Path, PathBuf};
use std::time::Instant;

use base64::Engine;
use secs_types::ipc::{
    ErrorCode, HOST_PROTOCOL, HostLogLine, HostManaged, HostRequest, HostResponse, HostStatus,
    IpcError, ManagedProcess,
};

use secs_types::rules::HostLogEvent;
pub use secs_types::rules::local_drive_path;

use crate::transitions::State as TransitionState;
use serde::Deserialize;
use sha2::{Digest, Sha256};

const MEMORY_LOG_LIMIT: usize = 1_000;
const LOG_FIELD_VALUE_LIMIT: usize = 4 * 1024;
const LOG_TRUNCATION_SUFFIX: &str = " … [truncated]";
// Leave 64 KiB for the pipe frame and future response fields below its 1 MiB cap.
const LOG_RESPONSE_LIMIT: usize = 960 * 1024;
pub const INSTALLED_HOST_DIRECTORY: &str = "SECS 2R Host";
pub const INSTALLED_HOST_EXECUTABLE: &str = "secs2r-host.exe";
pub const STAGED_HOST_EXECUTABLE: &str = ".secs2r-host.exe.tmp";
pub const UPDATE_MANIFEST: &str = "secs2r-host.json";
pub const UPDATE_SIGNATURE: &str = "secs2r-host.json.sig";
pub const UPDATE_STAGED_EXECUTABLE: &str = "secs2r-host.new.exe";
pub const UPDATE_OLD_EXECUTABLE: &str = "secs2r-host.old.exe";
pub const MANIFEST_LIMIT: u64 = 64 * 1024;
pub const HOST_EXECUTABLE_LIMIT: u64 = 64 * 1024 * 1024;
/// Everything the service reads from its state folder.
pub const STATE_FILES: [&str; 3] = ["host.json", "host.log", "host.log.1"];

/// Base64 of the complete minisign public-key file used by release builds.
pub const UPDATER_PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IENCRThGOTI4NTc2RUYyRUUKUldUdThtNVhLUG5veTJ0eHM0dzZ4V1ArNlNRWjRJbzJrVE96NGpESXZIY1VtVHg2SWp1Qk85QloK";

/// PR builds use a temporary signing key because they cannot read the
/// `updater-signing` environment. `ci.yml` supplies its matching public key
/// through this variable; `release.yml` does not set it and uses the checked-in key.
pub fn updater_pubkey() -> &'static str {
    match option_env!("SECS2R_UPDATER_PUBKEY") {
        Some(key) if !key.is_empty() => key,
        _ => UPDATER_PUBKEY,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostManifest {
    pub version: String,
    pub sha256: String,
    pub file: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateReject {
    BadSignature,
    UnsignedVersion,
    BadManifest(String),
    NotNewer { own: String, offered: String },
    HashMismatch,
    TooLarge,
    Io(String),
}

impl UpdateReject {
    pub fn log_reason(&self) -> &'static str {
        match self {
            Self::BadSignature => "bad_signature",
            Self::UnsignedVersion => "unsigned_version",
            Self::BadManifest(_) => "bad_manifest",
            Self::NotNewer { .. } => "not_newer",
            Self::HashMismatch => "hash_mismatch",
            Self::TooLarge => "too_large",
            Self::Io(_) => "io",
        }
    }

    pub fn detail(&self) -> String {
        match self {
            Self::BadSignature => "the host update manifest signature is invalid".into(),
            Self::UnsignedVersion => {
                "the signed version does not match the host update manifest".into()
            }
            Self::BadManifest(detail) => format!("invalid host update manifest: {detail}"),
            Self::NotNewer { own, offered } => {
                format!("host update {offered} is not newer than {own}")
            }
            Self::HashMismatch => "the staged host executable hash does not match".into(),
            Self::TooLarge => "the host update file exceeds its size limit".into(),
            Self::Io(detail) => format!("host update I/O failed: {detail}"),
        }
    }
}

pub fn verify_manifest(
    pubkey: &str,
    manifest_bytes: &[u8],
    signature_text: &str,
) -> Result<HostManifest, UpdateReject> {
    let decoded_key = base64::engine::general_purpose::STANDARD
        .decode(pubkey.trim())
        .map_err(|_| UpdateReject::BadSignature)?;
    let decoded_key = std::str::from_utf8(&decoded_key).map_err(|_| UpdateReject::BadSignature)?;
    let key_line = decoded_key
        .lines()
        .nth(1)
        .ok_or(UpdateReject::BadSignature)?;
    let public_key = minisign_verify::PublicKey::from_base64(key_line)
        .map_err(|_| UpdateReject::BadSignature)?;

    let decoded_signature = base64::engine::general_purpose::STANDARD
        .decode(signature_text.trim())
        .map_err(|_| UpdateReject::BadSignature)?;
    let decoded_signature =
        std::str::from_utf8(&decoded_signature).map_err(|_| UpdateReject::BadSignature)?;
    let signature = minisign_verify::Signature::decode(decoded_signature)
        .map_err(|_| UpdateReject::BadSignature)?;
    public_key
        .verify(manifest_bytes, &signature, true)
        .map_err(|_| UpdateReject::BadSignature)?;

    let manifest = serde_json::from_slice::<HostManifest>(manifest_bytes)
        .map_err(|error| UpdateReject::BadManifest(error.to_string()))?;
    let offered = semver::Version::parse(&manifest.version)
        .map_err(|error| UpdateReject::BadManifest(error.to_string()))?;
    if manifest.file != INSTALLED_HOST_EXECUTABLE {
        return Err(UpdateReject::BadManifest(
            "file must be secs2r-host.exe".into(),
        ));
    }
    if manifest.sha256.len() != 64
        || !manifest
            .sha256
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(UpdateReject::BadManifest(
            "sha256 must be 64 lowercase hexadecimal characters".into(),
        ));
    }

    let signed_version = signature
        .trusted_comment()
        .split('\t')
        .find_map(|field| field.strip_prefix("version:"))
        .and_then(|version| semver::Version::parse(version.trim_start_matches('v')).ok());
    if signed_version.as_ref() != Some(&offered) {
        return Err(UpdateReject::UnsignedVersion);
    }

    Ok(manifest)
}

pub fn accept_update(
    own: &str,
    manifest: &HostManifest,
    staged_sha256: &str,
) -> Result<(), UpdateReject> {
    let own_version = semver::Version::parse(own)
        .map_err(|error| UpdateReject::BadManifest(format!("running version: {error}")))?;
    let offered = semver::Version::parse(&manifest.version)
        .map_err(|error| UpdateReject::BadManifest(error.to_string()))?;
    if offered.cmp_precedence(&own_version).is_le() {
        return Err(UpdateReject::NotNewer {
            own: own.to_owned(),
            offered: manifest.version.clone(),
        });
    }
    if staged_sha256 != manifest.sha256 {
        return Err(UpdateReject::HashMismatch);
    }
    Ok(())
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        hex.push(char::from(DIGITS[usize::from(byte >> 4)]));
        hex.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    hex
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostUpdatePaths {
    pub executable: PathBuf,
    pub staged: PathBuf,
    pub old: PathBuf,
}

pub fn host_update_paths(directory: &Path) -> HostUpdatePaths {
    HostUpdatePaths {
        executable: directory.join(INSTALLED_HOST_EXECUTABLE),
        staged: directory.join(UPDATE_STAGED_EXECUTABLE),
        old: directory.join(UPDATE_OLD_EXECUTABLE),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostInstallPaths {
    pub directory: std::path::PathBuf,
    pub executable: std::path::PathBuf,
    pub staged: std::path::PathBuf,
    /// The previous executable, which the new service removes when it starts.
    pub old: std::path::PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallAction {
    Register,
    ReplaceAndUpdate,
}

pub fn host_install_paths(program_files: &Path) -> HostInstallPaths {
    let directory = program_files.join(INSTALLED_HOST_DIRECTORY);
    HostInstallPaths {
        executable: directory.join(INSTALLED_HOST_EXECUTABLE),
        staged: directory.join(STAGED_HOST_EXECUTABLE),
        old: directory.join(UPDATE_OLD_EXECUTABLE),
        directory,
    }
}

pub fn install_action(service_exists: bool) -> InstallAction {
    if service_exists {
        InstallAction::ReplaceAndUpdate
    } else {
        InstallAction::Register
    }
}

/// Refuses the paths of a request before the service opens any of them.
/// `registered` is the Equalizer APO folder in the machine's registry, which
/// only an administrator chooses.
pub fn validate_managed_paths(
    update: &HostManaged,
    registered: Option<&str>,
) -> Result<(), IpcError> {
    let refuse = |path: &str, field: &str| {
        Err(IpcError::new(
            ErrorCode::InvalidRequest,
            format!("the service opens local drives only: {path}"),
        )
        .with_param("reason", "not_local_drive")
        .with_param("field", field))
    };
    if let Some(camilla) = &update.camilla {
        if !local_drive_path(&camilla.exe_path) {
            return refuse(&camilla.exe_path, "apply.camilla.exe_path");
        }
        if !local_drive_path(&camilla.config_path) {
            return refuse(&camilla.config_path, "apply.camilla.config_path");
        }
    }
    if let Some(eqapo) = &update.eqapo
        && !local_drive_path(&eqapo.config_path)
        && !registered.is_some_and(|registered| {
            eqapo_path_allowed(Path::new(&eqapo.config_path), Path::new(registered))
        })
    {
        return refuse(&eqapo.config_path, "eqapo.config_path");
    }
    Ok(())
}

/// A saved state names programs and folders as a request does, and an older
/// version saved it without this check. A target that is refused is dropped and
/// its reason returned; the other one stays managed.
pub fn accept_saved_state(
    mut saved: HostManaged,
    registered: Option<&str>,
) -> (HostManaged, Vec<IpcError>) {
    let mut refused = Vec::new();
    let camilla = HostManaged {
        camilla: saved.camilla.clone(),
        ..HostManaged::default()
    };
    if let Err(error) = validate_managed_paths(&camilla, registered) {
        saved.camilla = None;
        refused.push(error);
    }
    let eqapo = HostManaged {
        eqapo: saved.eqapo.clone(),
        ..HostManaged::default()
    };
    if let Err(error) = validate_managed_paths(&eqapo, registered) {
        saved.eqapo = None;
        refused.push(error);
    }
    (saved, refused)
}

pub fn eqapo_path_allowed(requested: &Path, detected: &Path) -> bool {
    fn normalized(path: &Path) -> String {
        path.to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase()
    }
    normalized(requested) == normalized(detected)
}

/// Only the active console session may change anything. `reason` tells the
/// caller that this is not a matter of file access.
pub fn authorize_mutation(
    active_session: Option<u32>,
    client_session: u32,
    client_pid: u32,
) -> Result<(), IpcError> {
    if client_session_allowed(active_session, client_session) {
        return Ok(());
    }
    Err(IpcError::new(
        ErrorCode::PermissionDenied,
        "managed-host mutation requires the active console session",
    )
    .with_param("reason", "console_session")
    .with_param("client_pid", client_pid.to_string())
    .with_param("client_session", client_session.to_string()))
}

pub fn client_session_allowed(active_session: Option<u32>, client_session: u32) -> bool {
    active_session == Some(client_session)
}

/// Whether the console user is the one who asked for management. Session IDs
/// change at every logon, so only the SID decides.
pub fn managed_user_allowed(owner_user_sid: Option<&str>, active_user_sid: &str) -> bool {
    owner_user_sid == Some(active_user_sid)
}

/// Whether only SYSTEM and Administrators can have put what is in the state
/// folder there. `other_access` is every right granted to anyone else, `None`
/// when unknown.
pub fn state_contents_trusted(dacl_is_protected: bool, other_access: Option<u32>) -> bool {
    /// winnt.h: FILE_WRITE_DATA, FILE_APPEND_DATA, FILE_WRITE_EA,
    /// FILE_DELETE_CHILD, FILE_WRITE_ATTRIBUTES, DELETE, WRITE_DAC,
    /// WRITE_OWNER, GENERIC_ALL and GENERIC_WRITE.
    const CHANGES: u32 = 0x2
        | 0x4
        | 0x10
        | 0x40
        | 0x100
        | 0x1_0000
        | 0x4_0000
        | 0x8_0000
        | 0x1000_0000
        | 0x4000_0000;
    dacl_is_protected && other_access.is_some_and(|access| access & CHANGES == 0)
}

/// Whether the service may read a file in its state folder. The folder alone
/// cannot tell: an attempt that locked it may have failed to remove what
/// someone else had put there before.
pub fn state_file_trusted(
    is_file: bool,
    is_reparse_point: bool,
    owner_is_system_or_administrators: bool,
) -> bool {
    is_file && !is_reparse_point && owner_is_system_or_administrators
}

pub fn state_directory_allowed(
    is_directory: bool,
    is_reparse_point: bool,
    owner_is_system_or_administrators: bool,
) -> bool {
    is_directory && !is_reparse_point && owner_is_system_or_administrators
}

pub fn service_directory_allowed(
    is_directory: bool,
    is_reparse_point: bool,
    owner_is_system_administrators_or_trusted_installer: bool,
) -> bool {
    is_directory && !is_reparse_point && owner_is_system_administrators_or_trusted_installer
}

#[derive(Debug)]
pub struct Core {
    version: String,
    pub camilla: ManagedProcess,
    logs: Vec<HostLogLine>,
}

fn truncate_log_field_value(value: &mut String) {
    if value.len() <= LOG_FIELD_VALUE_LIMIT {
        return;
    }
    let mut keep = LOG_FIELD_VALUE_LIMIT - LOG_TRUNCATION_SUFFIX.len();
    while !value.is_char_boundary(keep) {
        keep -= 1;
    }
    value.truncate(keep);
    value.push_str(LOG_TRUNCATION_SUFFIX);
}

fn bounded_log_response(mut lines: Vec<HostLogLine>) -> HostResponse {
    let encoded_len = |start: usize| {
        serde_json::to_vec(&HostResponse::Log(lines[start..].to_vec()))
            .map_or(usize::MAX, |encoded| encoded.len())
    };
    if encoded_len(0) <= LOG_RESPONSE_LIMIT {
        return HostResponse::Log(lines);
    }

    let mut low = 0;
    let mut high = lines.len();
    while low < high {
        let middle = low + (high - low) / 2;
        if encoded_len(middle) <= LOG_RESPONSE_LIMIT {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    lines.drain(..low);
    HostResponse::Log(lines)
}

impl Core {
    pub fn new(version: impl Into<String>) -> Self {
        Self {
            version: version.into(),
            camilla: ManagedProcess::default(),
            logs: Vec::new(),
        }
    }

    pub fn status(&self, transitions: &TransitionState) -> HostStatus {
        HostStatus {
            version: self.version.clone(),
            protocol: HOST_PROTOCOL,
            managed: transitions.managed.clone(),
            camilla: ManagedProcess {
                restarts_in_window: transitions.restarts_in_window(Instant::now()),
                ..self.camilla.clone()
            },
            eqapo_include: transitions.eqapo_include,
            last_repair: transitions.last_repair.clone(),
            eqapo_error: transitions.eqapo_error().map(str::to_owned),
        }
    }

    pub fn handle(&mut self, request: HostRequest, transitions: &TransitionState) -> HostResponse {
        match request {
            HostRequest::Status => HostResponse::Status(Box::new(self.status(transitions))),
            HostRequest::SetManaged(_)
            | HostRequest::StopManaging
            | HostRequest::ReleaseTarget { .. } => HostResponse::Error(IpcError::new(
                ErrorCode::Unsupported,
                "managed mutations require transition context",
            )),
            HostRequest::Log { lines } => {
                let keep = usize::try_from(lines).unwrap_or(usize::MAX);
                let start = self.logs.len().saturating_sub(keep);
                bounded_log_response(self.logs[start..].to_vec())
            }
            // Replacing the executable is the pipe handler's job (P133).
            HostRequest::UpdateSelf { .. } => HostResponse::Error(IpcError::new(
                ErrorCode::Unsupported,
                "the service cannot update itself yet",
            )),
        }
    }

    pub fn record(&mut self, mut line: HostLogLine) {
        for value in line.fields.values_mut() {
            truncate_log_field_value(value);
        }
        self.logs.push(line);
        if self.logs.len() > MEMORY_LOG_LIMIT {
            self.logs.drain(..self.logs.len() - MEMORY_LOG_LIMIT);
        }
    }
}

/// Returns repaired text only when the marker pair is absent or damaged.
pub fn repair_text(config: &str) -> Option<String> {
    secs_apply::eqapo::with_include(config)
}

pub fn log_line(
    event: HostLogEvent,
    fields: impl IntoIterator<Item = (String, String)>,
) -> HostLogLine {
    let now = secs_service::utc_rfc3339(std::time::SystemTime::now());
    HostLogLine::new(now, event, fields)
}

#[cfg(test)]
mod tests {

    use secs_types::ipc::{HostManaged, HostTarget, IncludeState, ManagedCamilla, ManagedEqApo};

    use super::*;

    fn managed() -> HostManaged {
        HostManaged {
            camilla: Some(ManagedCamilla {
                exe_path: "camilladsp.exe".into(),
                config_path: "room.yml".into(),
                port: 1234,
                design_id: "camilla-design".into(),
            }),
            eqapo: Some(ManagedEqApo {
                config_path: "apo".into(),
                design_id: "apo-design".into(),
            }),
            owner_session_id: Some(7),
            owner_user_sid: Some("sid-a".into()),
        }
    }

    fn line(event: &str, detail: &str) -> HostLogLine {
        HostLogLine {
            timestamp: String::new(),
            event: event.to_owned(),
            fields: [("detail".to_owned(), detail.to_owned())].into(),
        }
    }

    fn transition_state(managed: HostManaged) -> TransitionState {
        TransitionState::new(managed, None)
    }

    #[test]
    fn updater_key_matches_the_app_configuration() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../../secs2r/tauri.conf.json")).unwrap();
        assert_eq!(config["plugins"]["updater"]["pubkey"], UPDATER_PUBKEY);
        assert_eq!(
            updater_pubkey(),
            option_env!("SECS2R_UPDATER_PUBKEY")
                .filter(|key| !key.is_empty())
                .unwrap_or(UPDATER_PUBKEY)
        );
    }

    #[test]
    fn signed_manifest_requires_valid_bytes_shape_and_signed_version() {
        let public_key = include_str!("../tests/data/signed-host-manifest.pub").trim();
        let manifest_bytes = include_bytes!("../tests/data/signed-host-manifest.json");
        let signature = include_str!("../tests/data/signed-host-manifest.json.sig");
        let manifest = verify_manifest(public_key, manifest_bytes, signature).unwrap();
        assert_eq!(manifest.version, "9.8.7");
        assert_eq!(manifest.file, INSTALLED_HOST_EXECUTABLE);

        let wrong_version = include_str!("../tests/data/signed-host-manifest-wrong-version.sig");
        assert_eq!(
            verify_manifest(public_key, manifest_bytes, wrong_version),
            Err(UpdateReject::UnsignedVersion)
        );
        let mut tampered = manifest_bytes.to_vec();
        tampered[0] ^= 1;
        assert_eq!(
            verify_manifest(public_key, &tampered, signature),
            Err(UpdateReject::BadSignature)
        );
    }

    #[test]
    fn update_acceptance_uses_semver_and_the_copied_hash() {
        let manifest = HostManifest {
            version: "1.2.0".into(),
            sha256: "a".repeat(64),
            file: INSTALLED_HOST_EXECUTABLE.into(),
        };
        assert_eq!(accept_update("1.1.9", &manifest, &"a".repeat(64)), Ok(()));
        assert_eq!(
            accept_update("1.2.0", &manifest, &"a".repeat(64)),
            Err(UpdateReject::NotNewer {
                own: "1.2.0".into(),
                offered: "1.2.0".into(),
            })
        );
        assert_eq!(
            accept_update("1.1.9", &manifest, &"b".repeat(64)),
            Err(UpdateReject::HashMismatch)
        );
        let build_metadata = HostManifest {
            version: "1.2.0+build.2".into(),
            ..manifest
        };
        assert_eq!(
            accept_update("1.2.0+build.1", &build_metadata, &"a".repeat(64)),
            Err(UpdateReject::NotNewer {
                own: "1.2.0+build.1".into(),
                offered: "1.2.0+build.2".into(),
            })
        );
    }

    #[test]
    fn core_rejects_mutating_requests_without_transition_context() {
        let managed = managed();
        let mut core = Core::new("1");
        let transitions = transition_state(managed.clone());

        for request in [
            HostRequest::SetManaged(HostManaged::default()),
            HostRequest::StopManaging,
            HostRequest::ReleaseTarget {
                target: HostTarget::Camilla,
            },
        ] {
            let HostResponse::Error(error) = core.handle(request, &transitions) else {
                panic!("Core accepted a mutating request without transition context")
            };
            assert_eq!(error.code, ErrorCode::Unsupported);
        }
        assert_eq!(core.status(&transitions).managed, managed);
    }

    #[test]
    fn status_reads_eqapo_state_and_last_repair_from_transitions() {
        let managed = managed();
        let core = Core::new("1");
        let mut transitions = transition_state(managed);
        transitions.eqapo_include = IncludeState::Present;
        transitions.last_repair = Some("2026-12-10T00:00:00Z".into());

        let status = core.status(&transitions);

        assert_eq!(status.eqapo_include, IncludeState::Present);
        assert_eq!(status.last_repair.as_deref(), Some("2026-12-10T00:00:00Z"));
    }

    #[test]
    fn status_says_why_the_equalizer_apo_lines_are_not_kept_td380() {
        let core = Core::new("1");
        let (transitions, _) = crate::transitions::decide(
            &transition_state(managed()),
            crate::transitions::Input::RepairFinished {
                target: managed().eqapo,
                result: Err(IpcError::new(
                    ErrorCode::ApplyFailed,
                    "config.txt is UTF-16",
                )),
            },
        );

        let status = core.status(&transitions);

        assert_eq!(status.eqapo_include, IncludeState::Damaged);
        assert_eq!(status.eqapo_error.as_deref(), Some("config.txt is UTF-16"));
    }

    #[test]
    fn status_reports_the_restarts_of_the_transition_state_td379() {
        let core = Core::new("1");
        let (transitions, _) = crate::transitions::decide(
            &TransitionState::new(managed(), Some(7)),
            crate::transitions::Input::ChildExited {
                pid: Some(42),
                exit_code: Some(1),
                now: Instant::now(),
            },
        );

        assert_eq!(core.status(&transitions).camilla.restarts_in_window, 1);
    }

    #[test]
    fn file_change_repairs_only_absent_or_damaged_pairs() {
        let absent = "Preamp: -3 dB\n";
        let repaired = repair_text(absent).unwrap();
        assert_eq!(
            secs_apply::eqapo::include_state(&repaired),
            secs_apply::eqapo::IncludeState::Present
        );
        assert!(repair_text(&repaired).is_none());
        let damaged = format!("{}\nwrong\n", secs_apply::eqapo::MARKER);
        assert!(repair_text(&damaged).is_some());
    }

    #[test]
    fn managed_paths_must_be_on_a_local_drive() {
        let refused = [
            r"\\server\share\x",
            r"\\attacker\share\cfg.yml",
            "//server/share/x",
            r"\\?\UNC\s\x",
            r"\\.\pipe\x",
            "camilladsp.exe",
            "room.yml",
            "C:camilladsp.exe",
            "-v",
            "-o",
            "",
        ];
        let update = |exe_path: &str, camilla_config_path: &str, eqapo_config_path: &str| {
            let mut update = managed();
            let camilla = update.camilla.as_mut().unwrap();
            camilla.exe_path = exe_path.into();
            camilla.config_path = camilla_config_path.into();
            update.eqapo.as_mut().unwrap().config_path = eqapo_config_path.into();
            update
        };
        let local = r"D:\audio";
        let local_cfg = r"C:\ProgramData\SECS2R\room.yml";
        for path in refused {
            assert!(!local_drive_path(path), "{path}");
            for (update, field) in [
                (update(path, local_cfg, local), "apply.camilla.exe_path"),
                (update(local, path, local), "apply.camilla.config_path"),
                (update(local, local_cfg, path), "eqapo.config_path"),
            ] {
                let error = validate_managed_paths(&update, Some(r"C:\EqualizerAPO\config"))
                    .expect_err(path);
                assert_eq!(error.code, ErrorCode::InvalidRequest);
                assert_eq!(error.params["reason"], "not_local_drive");
                assert_eq!(error.params["field"], field);
            }
        }
        for path in [r"C:\x\camilladsp.exe", "D:/x"] {
            validate_managed_paths(&update(path, local_cfg, path), None).unwrap();
        }
        // An administrator registered this folder.
        let share = r"\\audio\eqapo\config";
        validate_managed_paths(
            &update(local, local_cfg, r"\\audio\eqapo\config\"),
            Some(share),
        )
        .unwrap();
        assert!(validate_managed_paths(&update(share, local_cfg, share), Some(share)).is_err());
        assert!(validate_managed_paths(&update(local, share, share), Some(share)).is_err());
    }

    #[test]
    fn remote_session_denial_identifies_the_console_requirement() {
        assert!(authorize_mutation(Some(7), 7, 42).is_ok());
        for active in [None, Some(9)] {
            let error = authorize_mutation(active, 7, 42).unwrap_err();
            assert_eq!(error.code, ErrorCode::PermissionDenied);
            assert_eq!(
                error.params.get("reason").map(String::as_str),
                Some("console_session")
            );
            assert_eq!(error.params["client_session"], "7");
            assert_eq!(error.params["client_pid"], "42");
        }
    }

    #[test]
    fn a_state_folder_others_can_write_is_not_trusted() {
        // What `secure_state_directory` grants: FR for Users, or nothing.
        assert!(state_contents_trusted(true, Some(0x12_0089)));
        assert!(state_contents_trusted(true, Some(0)));
        for access in [
            0x13_01bf, // Modify, as folders under C:\ often grant it
            0x10_0116, // what Users inherit in C:\ProgramData
            0x2,
            0x4,
            0x10,
            0x40,
            0x100,
            0x1_0000,
            0x4_0000,
            0x8_0000,
            0x1000_0000,
            0x4000_0000,
        ] {
            assert!(!state_contents_trusted(true, Some(access)), "{access:#x}");
        }
        assert!(!state_contents_trusted(false, Some(0)));
        assert!(!state_contents_trusted(true, None));
    }

    #[test]
    fn only_a_plain_file_of_the_service_is_a_trusted_state_file() {
        assert!(state_file_trusted(true, false, true));
        assert!(!state_file_trusted(true, false, false), "another owner");
        assert!(!state_file_trusted(true, true, true), "a link");
        assert!(!state_file_trusted(false, false, true), "a folder");
    }

    #[test]
    fn a_saved_state_is_held_to_the_paths_a_request_may_name() {
        let mut saved = managed();
        saved.camilla.as_mut().unwrap().exe_path = r"C:\audio\camilladsp.exe".into();
        saved.camilla.as_mut().unwrap().config_path = r"C:\ProgramData\SECS2R\room.yml".into();
        saved.eqapo.as_mut().unwrap().config_path = r"C:\apo".into();
        assert_eq!(
            accept_saved_state(saved.clone(), None),
            (saved.clone(), Vec::new())
        );
        assert_eq!(
            accept_saved_state(HostManaged::default(), None),
            (HostManaged::default(), Vec::new())
        );

        // Only the target with the refused path is dropped.
        let mut bad_camilla = saved.clone();
        bad_camilla.camilla.as_mut().unwrap().exe_path = r"\\server\share\x.exe".into();
        let (kept, refused) = accept_saved_state(bad_camilla, None);
        assert_eq!(refused.len(), 1);
        assert_eq!(refused[0].params["field"], "apply.camilla.exe_path");
        assert_eq!(
            kept,
            HostManaged {
                camilla: None,
                ..saved.clone()
            }
        );
        let mut bad_eqapo = saved.clone();
        bad_eqapo.eqapo.as_mut().unwrap().config_path = r"\\server\share".into();
        let (kept, refused) = accept_saved_state(bad_eqapo, None);
        assert_eq!(refused.len(), 1);
        assert_eq!(refused[0].params["field"], "eqapo.config_path");
        assert_eq!(
            kept,
            HostManaged {
                eqapo: None,
                ..saved
            }
        );
    }

    #[test]
    fn camilla_config_path_rejects_unc_device_relative_and_option_forms() {
        let mut base = managed();
        base.camilla.as_mut().unwrap().exe_path = r"C:\audio\camilladsp.exe".into();
        base.camilla.as_mut().unwrap().config_path = r"C:\ProgramData\SECS2R\room.yml".into();
        base.eqapo.as_mut().unwrap().config_path = r"C:\apo".into();
        validate_managed_paths(&base, None).unwrap();
        assert!(accept_saved_state(base.clone(), None).1.is_empty());

        for bad_config in [
            r"\\attacker\share\cfg.yml",
            r"\\.\pipe\x",
            "room.yml",
            "-v",
            "-o",
        ] {
            let mut invalid = base.clone();
            invalid.camilla.as_mut().unwrap().config_path = bad_config.into();

            let req_err = validate_managed_paths(&invalid, None).expect_err(bad_config);
            assert_eq!(req_err.code, ErrorCode::InvalidRequest);
            assert_eq!(req_err.params["reason"], "not_local_drive");
            assert_eq!(req_err.params["field"], "apply.camilla.config_path");

            let (kept, refused) = accept_saved_state(invalid, None);
            assert_eq!(kept.camilla, None, "{bad_config}");
            let [saved_err] = refused.as_slice() else {
                panic!("{bad_config}: {refused:?}")
            };
            assert_eq!(saved_err.code, ErrorCode::InvalidRequest);
            assert_eq!(saved_err.params["reason"], "not_local_drive");
            assert_eq!(saved_err.params["field"], "apply.camilla.config_path");
        }
    }

    #[test]
    fn privileged_boundaries_accept_only_the_detected_path_owner_and_user() {
        assert!(eqapo_path_allowed(
            Path::new(r"C:\Program Files\EqualizerAPO\config\"),
            Path::new(r"c:/program files/equalizerapo/config")
        ));
        assert!(!eqapo_path_allowed(
            Path::new(r"C:\Windows\System32"),
            Path::new(r"C:\Program Files\EqualizerAPO\config")
        ));

        assert!(client_session_allowed(Some(7), 7));
        assert!(!client_session_allowed(Some(8), 7));
        assert!(!client_session_allowed(None, 7));
        assert!(managed_user_allowed(Some("sid-a"), "sid-a"));
        assert!(!managed_user_allowed(Some("sid-a"), "sid-b"));
        assert!(!managed_user_allowed(None, "sid-a"));

        assert!(state_directory_allowed(true, false, true));
        assert!(!state_directory_allowed(true, true, true));
        assert!(!state_directory_allowed(false, false, true));
        assert!(!state_directory_allowed(true, false, false));
        assert!(service_directory_allowed(true, false, true));
        assert!(!service_directory_allowed(true, true, true));
        assert!(!service_directory_allowed(false, false, true));
        assert!(!service_directory_allowed(true, false, false));
    }

    #[test]
    fn core_keeps_one_thousand_logs_and_bounds_the_serialized_response() {
        let mut core = Core::new("1");
        let transitions = transition_state(HostManaged::default());
        for index in 0..1_005 {
            core.record(line(&index.to_string(), ""));
        }
        let HostResponse::Log(lines) = core.handle(HostRequest::Log { lines: 2_000 }, &transitions)
        else {
            panic!("expected log response");
        };
        assert_eq!(lines.len(), 1_000);
        assert_eq!(lines.first().map(|line| line.event.as_str()), Some("5"));
        assert_eq!(lines.last().map(|line| line.event.as_str()), Some("1004"));

        let large = "x".repeat(2_000);
        for index in 0..1_000 {
            core.record(line(&index.to_string(), &large));
        }
        let response = core.handle(HostRequest::Log { lines: 2_000 }, &transitions);
        let encoded = serde_json::to_vec(&response).unwrap();
        assert!(encoded.len() <= 960 * 1024, "{} bytes", encoded.len());
        let HostResponse::Log(lines) = response else {
            panic!("expected log response");
        };
        assert_eq!(lines.last().map(|line| line.event.as_str()), Some("999"));
    }

    #[test]
    fn oversized_latest_log_is_truncated_instead_of_omitted() {
        let mut core = Core::new("1");
        let transitions = transition_state(HostManaged::default());
        core.record(line("latest", &"🙂".repeat(524_289)));

        let response = core.handle(HostRequest::Log { lines: 1 }, &transitions);
        let encoded = serde_json::to_vec(&response).unwrap();
        assert!(encoded.len() <= 960 * 1024, "{} bytes", encoded.len());
        let HostResponse::Log(lines) = response else {
            panic!("expected log response");
        };
        assert_eq!(lines.len(), 1);
        let detail = &lines[0].fields["detail"];
        assert!(detail.len() <= 4 * 1024, "{} bytes", detail.len());
        assert!(detail.ends_with("[truncated]"));
    }
}
