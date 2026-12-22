use std::path::PathBuf;
use std::sync::Arc;

use secs_export::{MdatScope, MimoResponses};
use secs_types::calibration::{CalibrationSettings, SampleRatePolicy};
use secs_types::chain::{MimoPaths, SignalChain};
use secs_types::compute::ComputeReport;
use secs_types::ipc::{CamillaDevices, ExportKind, Notice};

use crate::export_run::ExportDescription;
use crate::session::ProjectSnapshot;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExportPurpose {
    Export,
    Apply,
}

impl ExportPurpose {
    pub(crate) fn job_kind(self) -> secs_types::ipc::JobKind {
        match self {
            Self::Export => secs_types::ipc::JobKind::Export,
            Self::Apply => secs_types::ipc::JobKind::Apply,
        }
    }
}

/// What an export writes. Each kind of content carries what its writer needs,
/// so a job never asks again for something the plan already settled.
#[derive(Debug)]
pub(crate) enum ExportContent {
    /// A bundle of DSP filters with its design record.
    Filter(Box<FilterExport>),
    /// An mdat of the design's computed responses.
    Design(Box<DesignMdatExport>),
    /// An mdat of the original measurements, which needs no calibration (F19).
    Measurements(Box<ProjectSnapshot>),
}

#[derive(Debug)]
pub(crate) struct FilterExport {
    pub format: FilterFormat,
    pub chain: DesignChain,
    pub mimo: Option<MimoPaths>,
    pub description: ExportDescription,
    pub manifest: ManifestMeta,
}

#[derive(Debug)]
pub(crate) enum FilterFormat {
    CamillaDsp {
        devices: Option<CamillaDevices>,
    },
    FilterText,
    EqualizerApo {
        outputs: Option<Vec<(String, usize)>>,
    },
    Convolution {
        extra_rates: Vec<u32>,
        design_name: Option<String>,
    },
}

/// The signal chain of a design computed in this session, or the one the
/// project's cache kept.
#[derive(Debug)]
pub(crate) enum DesignChain {
    Live(Arc<secs_engine::Design>),
    Cached(SignalChain),
}

impl DesignChain {
    pub(crate) fn get(&self) -> &SignalChain {
        match self {
            Self::Live(design) => design.signal_chain(),
            Self::Cached(chain) => chain,
        }
    }
}

#[derive(Debug)]
pub(crate) struct ManifestMeta {
    pub project_name: Option<String>,
    pub app_version: String,
    pub created_utc: String,
    pub display_design_name: String,
    pub output_rate_auto: bool,
    pub design_id: String,
}

#[derive(Debug)]
pub(crate) struct DesignMdatExport {
    pub items: MdatItems,
    pub design: MdatDesign,
    /// The project the design belongs to, with its measurements' sources.
    pub project: ProjectSnapshot,
    pub spl_offset: Option<f64>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum MdatItems {
    /// The responses after each design stage.
    Staged,
    /// The responses before and after, with the originals the scope asks for.
    BeforeAfter(MdatScope),
}

#[derive(Debug)]
pub(crate) enum MdatDesign {
    Live {
        design: Arc<secs_engine::Design>,
        settings: CalibrationSettings,
        mimo: Option<MimoResponses>,
    },
    /// The cache keeps the filters but not the responses, so the job
    /// calculates the design again from the stored measurements.
    Replay {
        sample_rate_policy: SampleRatePolicy,
        mimo: Option<MimoPaths>,
        description: ExportDescription,
    },
}

#[derive(Debug)]
pub(crate) struct Destination {
    pub staging: PathBuf,
    /// The service named `staging` for this job. Otherwise it is the folder
    /// the caller chose, which may hold the user's own files.
    pub staging_is_ours: bool,
    pub final_folder: PathBuf,
    pub index_root: Option<PathBuf>,
    pub explicit_unnamed: bool,
}

impl Destination {
    /// A named design is written beside its folder and then takes the folder's
    /// place, so an earlier export of the name leaves nothing behind.
    pub(crate) fn replaces_folder(&self) -> bool {
        self.staging != self.final_folder
    }
}

#[derive(Debug)]
pub(crate) struct LastExportRecord {
    pub mode: String,
    pub includes_mimo: bool,
    pub design_name: Option<String>,
}

#[derive(Debug)]
pub(crate) struct ExportPlan {
    pub kind: ExportKind,
    pub purpose: ExportPurpose,
    pub content: ExportContent,
    pub destination: Destination,
    pub record: Option<LastExportRecord>,
    pub output_rate: u32,
    pub output_rate_notes: Vec<Notice>,
    /// How the MIMO part of the design was computed.
    pub compute: Option<ComputeReport>,
    pub stale: bool,
    pub now_ms: i64,
}
