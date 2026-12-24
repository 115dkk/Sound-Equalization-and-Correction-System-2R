//! Typed engine diagnostics; presentation owns their translated text.

pub(crate) use secs_types::notes::{
    Band, GuardBand, GuardTail, Peq, RoleBand, RoleNote, RoleValue, SubFilterNote,
};
pub use secs_types::notes::{GuardCause, MimoNote, Note};

#[cfg(test)]
pub(crate) trait MimoOracleText {
    fn oracle_text(&self) -> String;
}

#[cfg(test)]
impl MimoOracleText for MimoNote {
    // Only the oracle adapter renders the legacy diagnostic strings.
    fn oracle_text(&self) -> String {
        match self {
            Self::IirSeedFallback { support, status } => {
                format!("IIR seed fallback {support}: {status}")
            }
            Self::InsufficientPositions { measured } => {
                format!("측정 위치 {measured}곳 — MIMO 는 3곳 이상일 때만")
            }
            Self::ExcludedSupports { roles } => {
                format!("서포트 제외(사용자): {}", roles.join(", "))
            }
            Self::SupportRanges { ranges } => format!(
                "서포트 대역 {}",
                ranges
                    .iter()
                    .map(|entry| match &entry.value {
                        Some(range) =>
                            format!("{} {:.0}–{:.0}", entry.role, range.lo_hz, range.hi_hz),
                        None => format!("{} 제외", entry.role),
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Self::GuardReduced { role, gain_db, .. } => {
                format!("{role}: 대역 늦은 에너지 악화로 서포트 {gain_db:.0} dB")
            }
            Self::GuardDisabled {
                role,
                support: Some(support),
                ..
            } => format!("{role}: {support} 서포트 끔(악화)"),
            Self::GuardDisabled { role, .. } => format!("{role}: MIMO 끔(악화)"),
            Self::SupportLimit { max_supports } => format!("입력당 서포트 ≤ {max_supports}"),
            Self::FirBudget {
                support_count,
                taps_total,
            } => {
                format!(
                    "FIR 서포트 {support_count}개 · 총 {}탭(48 kHz)",
                    secs_graph::emit::grouped(*taps_total)
                )
            }
        }
    }
}
