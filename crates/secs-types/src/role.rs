//! Speaker-role vocabulary shared by project files and later service layers.

use serde::{Deserialize, Serialize};

pub const SUB_ROLES: [&str; 8] = ["SW1", "SW2", "SW3", "SW4", "SW5", "SW6", "SW7", "SW8"];
pub const TOP_GROUP: &str = "탑";
pub const HEIGHT_GROUP: &str = "하이트";
pub const LEGACY_TOP_GROUP: &str = "하이트";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoleKind {
    Main,
    Sub,
    Top,
    Height,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoleInfo {
    pub label: &'static str,
    pub kind: RoleKind,
    pub group: &'static str,
}

/// Speaker metadata shared by the project and the generated screen tables.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct RoleDefinition {
    pub id: &'static str,
    pub label: &'static str,
    pub kind: RoleKind,
    pub group: &'static str,
    pub code: &'static str,
    pub position: (f64, f64),
}

/// Speaker roles in upstream order.
pub const ROLE_TABLE: [RoleDefinition; 27] = [
    RoleDefinition {
        id: "L",
        label: "Left",
        kind: RoleKind::Main,
        group: "프론트",
        code: "L",
        position: (0.27, 0.18),
    },
    RoleDefinition {
        id: "R",
        label: "Right",
        kind: RoleKind::Main,
        group: "프론트",
        code: "R",
        position: (0.73, 0.18),
    },
    RoleDefinition {
        id: "C",
        label: "Center",
        kind: RoleKind::Main,
        group: "센터",
        code: "C",
        position: (0.5, 0.12),
    },
    RoleDefinition {
        id: "SW1",
        label: "Subwoofer 1",
        kind: RoleKind::Sub,
        group: "서브",
        code: "SW1",
        position: (0.16, 0.4),
    },
    RoleDefinition {
        id: "SW2",
        label: "Subwoofer 2",
        kind: RoleKind::Sub,
        group: "서브",
        code: "SW2",
        position: (0.84, 0.4),
    },
    RoleDefinition {
        id: "SW3",
        label: "Subwoofer 3",
        kind: RoleKind::Sub,
        group: "서브",
        code: "SW3",
        position: (0.16, 0.78),
    },
    RoleDefinition {
        id: "SW4",
        label: "Subwoofer 4",
        kind: RoleKind::Sub,
        group: "서브",
        code: "SW4",
        position: (0.84, 0.78),
    },
    RoleDefinition {
        id: "SW5",
        label: "Subwoofer 5",
        kind: RoleKind::Sub,
        group: "서브",
        code: "SW5",
        position: (0.5, 0.04),
    },
    RoleDefinition {
        id: "SW6",
        label: "Subwoofer 6",
        kind: RoleKind::Sub,
        group: "서브",
        code: "SW6",
        position: (0.5, 0.97),
    },
    RoleDefinition {
        id: "SW7",
        label: "Subwoofer 7",
        kind: RoleKind::Sub,
        group: "서브",
        code: "SW7",
        position: (0.04, 0.5),
    },
    RoleDefinition {
        id: "SW8",
        label: "Subwoofer 8",
        kind: RoleKind::Sub,
        group: "서브",
        code: "SW8",
        position: (0.96, 0.5),
    },
    RoleDefinition {
        id: "Ls",
        label: "Left Surround",
        kind: RoleKind::Main,
        group: "서라운드",
        code: "Ls",
        position: (0.1, 0.62),
    },
    RoleDefinition {
        id: "Rs",
        label: "Right Surround",
        kind: RoleKind::Main,
        group: "서라운드",
        code: "Rs",
        position: (0.9, 0.62),
    },
    RoleDefinition {
        id: "Lb",
        label: "Left Rear Surround",
        kind: RoleKind::Main,
        group: "백",
        code: "Lrs",
        position: (0.22, 0.93),
    },
    RoleDefinition {
        id: "Rb",
        label: "Right Rear Surround",
        kind: RoleKind::Main,
        group: "백",
        code: "Rrs",
        position: (0.78, 0.93),
    },
    RoleDefinition {
        id: "Lw",
        label: "Left Wide",
        kind: RoleKind::Main,
        group: "와이드",
        code: "Lw",
        position: (0.06, 0.34),
    },
    RoleDefinition {
        id: "Rw",
        label: "Right Wide",
        kind: RoleKind::Main,
        group: "와이드",
        code: "Rw",
        position: (0.94, 0.34),
    },
    RoleDefinition {
        id: "Tfl",
        label: "Left Top Front",
        kind: RoleKind::Top,
        group: TOP_GROUP,
        code: "Ltf",
        position: (0.36, 0.3),
    },
    RoleDefinition {
        id: "Tfr",
        label: "Right Top Front",
        kind: RoleKind::Top,
        group: TOP_GROUP,
        code: "Rtf",
        position: (0.64, 0.3),
    },
    RoleDefinition {
        id: "Tml",
        label: "Left Top Middle",
        kind: RoleKind::Top,
        group: TOP_GROUP,
        code: "Ltm",
        position: (0.36, 0.5),
    },
    RoleDefinition {
        id: "Tmr",
        label: "Right Top Middle",
        kind: RoleKind::Top,
        group: TOP_GROUP,
        code: "Rtm",
        position: (0.64, 0.5),
    },
    RoleDefinition {
        id: "Tbl",
        label: "Left Top Rear",
        kind: RoleKind::Top,
        group: TOP_GROUP,
        code: "Ltr",
        position: (0.36, 0.84),
    },
    RoleDefinition {
        id: "Tbr",
        label: "Right Top Rear",
        kind: RoleKind::Top,
        group: TOP_GROUP,
        code: "Rtr",
        position: (0.64, 0.84),
    },
    RoleDefinition {
        id: "Hfl",
        label: "Left Front Height",
        kind: RoleKind::Height,
        group: HEIGHT_GROUP,
        code: "Lfh",
        position: (0.14, 0.08),
    },
    RoleDefinition {
        id: "Hfr",
        label: "Right Front Height",
        kind: RoleKind::Height,
        group: HEIGHT_GROUP,
        code: "Rfh",
        position: (0.86, 0.08),
    },
    RoleDefinition {
        id: "Hbl",
        label: "Left Rear Height",
        kind: RoleKind::Height,
        group: HEIGHT_GROUP,
        code: "Lrh",
        position: (0.07, 0.86),
    },
    RoleDefinition {
        id: "Hbr",
        label: "Right Rear Height",
        kind: RoleKind::Height,
        group: HEIGHT_GROUP,
        code: "Rrh",
        position: (0.93, 0.86),
    },
];

const fn role_ids() -> [&'static str; ROLE_TABLE.len()] {
    let mut ids = [""; ROLE_TABLE.len()];
    let mut index = 0;
    while index < ROLE_TABLE.len() {
        ids[index] = ROLE_TABLE[index].id;
        index += 1;
    }
    ids
}

pub const ROLES: [&str; ROLE_TABLE.len()] = role_ids();

/// Upstream `model.PRESETS` plus layouts SECS 2 does not have (docs/DEVIATIONS.md U13): the
/// quadraphonic `4.0`, `4.1`, `4.2` (5.1 without the centre) and `7.1` (7.1.4 without the
/// heights), in upstream's order.
pub const PRESETS: [(&str, &[&str]); 10] = [
    ("2.0", &["L", "R"]),
    ("2.1", &["L", "R", "SW1"]),
    ("2.2", &["L", "R", "SW1", "SW2"]),
    ("4.0", &["L", "R", "Ls", "Rs"]),
    ("4.1", &["L", "R", "SW1", "Ls", "Rs"]),
    ("4.2", &["L", "R", "SW1", "SW2", "Ls", "Rs"]),
    ("5.1", &["L", "R", "C", "SW1", "Ls", "Rs"]),
    ("7.1", &["L", "R", "C", "SW1", "Ls", "Rs", "Lb", "Rb"]),
    (
        "7.1.4",
        &[
            "L", "R", "C", "SW1", "Ls", "Rs", "Lb", "Rb", "Tfl", "Tfr", "Tbl", "Tbr",
        ],
    ),
    (
        "9.1.6",
        &[
            "L", "R", "C", "SW1", "Ls", "Rs", "Lb", "Rb", "Lw", "Rw", "Tfl", "Tfr", "Tml", "Tmr",
            "Tbl", "Tbr",
        ],
    ),
];

const CUSTOM: RoleInfo = RoleInfo {
    label: "Custom",
    kind: RoleKind::Main,
    group: "기타",
};

fn role_definition(role: &str) -> Option<&'static RoleDefinition> {
    ROLE_TABLE.iter().find(|row| row.id == role)
}

pub fn role_info(role: &str) -> RoleInfo {
    role_definition(role).map_or(CUSTOM, |row| RoleInfo {
        label: row.label,
        kind: row.kind,
        group: row.group,
    })
}

pub fn role_label(role: &str) -> &'static str {
    role_info(role).label
}

pub fn role_kind(role: &str) -> RoleKind {
    role_info(role).kind
}

pub fn role_group(role: &str) -> &'static str {
    if role_kind(role) == RoleKind::Sub {
        "sub"
    } else {
        role_info(role).group
    }
}

pub fn role_code(role: &str) -> &str {
    role_definition(role).map_or(role, |row| row.code)
}

pub fn role_order(role: &str) -> usize {
    let base = role.split(':').next().unwrap_or(role);
    ROLES
        .iter()
        .position(|known| *known == base)
        .unwrap_or(ROLES.len())
}

pub fn role_position(role: &str) -> Option<(f64, f64)> {
    role_definition(role).map(|row| row.position)
}

fn python_isalnum(ch: char) -> bool {
    // Rust's Alphabetic derived property includes some combining marks that
    // Python's str.isalnum rejects. U+0903 is the observed project-title case.
    ch != '\u{0903}' && ch.is_alphanumeric()
}

fn python_isdigit(ch: char) -> bool {
    // Python 3.13's Unicode 15.1 Digit property: Numeric_Type=Digit or Decimal.
    matches!(
        ch,
        '\u{30}'..='\u{39}'
            | '\u{b2}'..='\u{b3}'
            | '\u{b9}'
            | '\u{660}'..='\u{669}'
            | '\u{6f0}'..='\u{6f9}'
            | '\u{7c0}'..='\u{7c9}'
            | '\u{966}'..='\u{96f}'
            | '\u{9e6}'..='\u{9ef}'
            | '\u{a66}'..='\u{a6f}'
            | '\u{ae6}'..='\u{aef}'
            | '\u{b66}'..='\u{b6f}'
            | '\u{be6}'..='\u{bef}'
            | '\u{c66}'..='\u{c6f}'
            | '\u{ce6}'..='\u{cef}'
            | '\u{d66}'..='\u{d6f}'
            | '\u{de6}'..='\u{def}'
            | '\u{e50}'..='\u{e59}'
            | '\u{ed0}'..='\u{ed9}'
            | '\u{f20}'..='\u{f29}'
            | '\u{1040}'..='\u{1049}'
            | '\u{1090}'..='\u{1099}'
            | '\u{1369}'..='\u{1371}'
            | '\u{17e0}'..='\u{17e9}'
            | '\u{1810}'..='\u{1819}'
            | '\u{1946}'..='\u{194f}'
            | '\u{19d0}'..='\u{19da}'
            | '\u{1a80}'..='\u{1a89}'
            | '\u{1a90}'..='\u{1a99}'
            | '\u{1b50}'..='\u{1b59}'
            | '\u{1bb0}'..='\u{1bb9}'
            | '\u{1c40}'..='\u{1c49}'
            | '\u{1c50}'..='\u{1c59}'
            | '\u{2070}'
            | '\u{2074}'..='\u{2079}'
            | '\u{2080}'..='\u{2089}'
            | '\u{2460}'..='\u{2468}'
            | '\u{2474}'..='\u{247c}'
            | '\u{2488}'..='\u{2490}'
            | '\u{24ea}'
            | '\u{24f5}'..='\u{24fd}'
            | '\u{24ff}'
            | '\u{2776}'..='\u{277e}'
            | '\u{2780}'..='\u{2788}'
            | '\u{278a}'..='\u{2792}'
            | '\u{a620}'..='\u{a629}'
            | '\u{a8d0}'..='\u{a8d9}'
            | '\u{a900}'..='\u{a909}'
            | '\u{a9d0}'..='\u{a9d9}'
            | '\u{a9f0}'..='\u{a9f9}'
            | '\u{aa50}'..='\u{aa59}'
            | '\u{abf0}'..='\u{abf9}'
            | '\u{ff10}'..='\u{ff19}'
            | '\u{104a0}'..='\u{104a9}'
            | '\u{10a40}'..='\u{10a43}'
            | '\u{10d30}'..='\u{10d39}'
            | '\u{10e60}'..='\u{10e68}'
            | '\u{11052}'..='\u{1105a}'
            | '\u{11066}'..='\u{1106f}'
            | '\u{110f0}'..='\u{110f9}'
            | '\u{11136}'..='\u{1113f}'
            | '\u{111d0}'..='\u{111d9}'
            | '\u{112f0}'..='\u{112f9}'
            | '\u{11450}'..='\u{11459}'
            | '\u{114d0}'..='\u{114d9}'
            | '\u{11650}'..='\u{11659}'
            | '\u{116c0}'..='\u{116c9}'
            | '\u{11730}'..='\u{11739}'
            | '\u{118e0}'..='\u{118e9}'
            | '\u{11950}'..='\u{11959}'
            | '\u{11c50}'..='\u{11c59}'
            | '\u{11d50}'..='\u{11d59}'
            | '\u{11da0}'..='\u{11da9}'
            | '\u{11f50}'..='\u{11f59}'
            | '\u{16a60}'..='\u{16a69}'
            | '\u{16ac0}'..='\u{16ac9}'
            | '\u{16b50}'..='\u{16b59}'
            | '\u{1d7ce}'..='\u{1d7ff}'
            | '\u{1e140}'..='\u{1e149}'
            | '\u{1e2f0}'..='\u{1e2f9}'
            | '\u{1e4f0}'..='\u{1e4f9}'
            | '\u{1e950}'..='\u{1e959}'
            | '\u{1f100}'..='\u{1f10a}'
            | '\u{1fbf0}'..='\u{1fbf9}'
    )
}

fn python_whitespace(ch: char) -> bool {
    ch.is_whitespace() || ('\u{001c}'..='\u{001f}').contains(&ch)
}

fn title_key(text: &str) -> String {
    text.chars()
        .flat_map(char::to_uppercase)
        .filter(|ch| python_isalnum(*ch))
        .collect()
}

fn python_words(text: &str) -> Vec<&str> {
    text.split(python_whitespace)
        .filter(|word| !word.is_empty())
        .collect()
}

fn lookup_title(key: &str) -> Option<&'static str> {
    for role in ROLES {
        if [role, role_code(role), role_label(role)]
            .into_iter()
            .any(|name| title_key(name) == key)
        {
            return Some(role);
        }
    }
    let direct = match key {
        // The Korean names are the ones the app shows (ko.json measure.role.*).
        "FL" | "왼쪽" => "L",
        "FR" | "오른쪽" => "R",
        "FC" | "CEN" | "CENTER" | "센터" => "C",
        "SL" | "LSS" | "SIDEL" | "왼쪽서라운드" => "Ls",
        "SR" | "RSS" | "SIDER" | "오른쪽서라운드" => "Rs",
        "SBL" | "LSB" | "BL" | "왼쪽리어서라운드" => "Lb",
        "SBR" | "RSB" | "BR" | "오른쪽리어서라운드" => "Rb",
        "FWL" | "왼쪽와이드" => "Lw",
        "FWR" | "오른쪽와이드" => "Rw",
        "TFL" | "왼쪽탑프론트" => "Tfl",
        "TFR" | "오른쪽탑프론트" => "Tfr",
        "TML" | "왼쪽탑미들" => "Tml",
        "TMR" | "오른쪽탑미들" => "Tmr",
        "TRL" | "TBL" | "왼쪽탑리어" => "Tbl",
        "TRR" | "TBR" | "오른쪽탑리어" => "Tbr",
        "FHL" | "왼쪽프론트하이트" => "Hfl",
        "FHR" | "오른쪽프론트하이트" => "Hfr",
        "RHL" | "HRL" | "왼쪽리어하이트" => "Hbl",
        "RHR" | "HRR" | "오른쪽리어하이트" => "Hbr",
        "SUB" | "SW" | "LFE" | "SUBWOOFER" | "서브" | "서브우퍼" => "SW1",
        _ => {
            for prefix in ["LFE", "SUB", "SUBWOOFER", "서브", "서브우퍼"] {
                if let Some(number) = key.strip_prefix(prefix) {
                    for (index, role) in SUB_ROLES.into_iter().enumerate() {
                        if number == (index + 1).to_string() {
                            return Some(role);
                        }
                    }
                }
            }
            return None;
        }
    };
    Some(direct)
}

pub fn role_from_title(title: &str, roles: Option<&[&str]>) -> Option<&'static str> {
    let mut words = python_words(title);
    if words.is_empty() {
        return None;
    }
    let mut role = lookup_title(&title_key(&words.join(" ")));
    while role.is_none()
        && words.len() > 1
        && words
            .last()
            .is_some_and(|word| !word.is_empty() && word.chars().all(python_isdigit))
    {
        words.pop();
        role = lookup_title(&title_key(&words.join(" ")));
    }
    let role = role?;
    if let Some(allowed) = roles
        && !allowed
            .iter()
            .filter_map(|item| item.split(':').next())
            .any(|base| base == role)
    {
        return None;
    }
    Some(role)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_table_preserves_metadata_and_unknown_fallbacks() {
        for expected in [
            RoleDefinition {
                id: "L",
                label: "Left",
                kind: RoleKind::Main,
                group: "프론트",
                code: "L",
                position: (0.27, 0.18),
            },
            RoleDefinition {
                id: "SW3",
                label: "Subwoofer 3",
                kind: RoleKind::Sub,
                group: "서브",
                code: "SW3",
                position: (0.16, 0.78),
            },
            RoleDefinition {
                id: "Hbr",
                label: "Right Rear Height",
                kind: RoleKind::Height,
                group: "하이트",
                code: "Rrh",
                position: (0.93, 0.86),
            },
        ] {
            assert_eq!(role_definition(expected.id), Some(&expected));
            assert_eq!(
                role_info(expected.id),
                RoleInfo {
                    label: expected.label,
                    kind: expected.kind,
                    group: expected.group,
                }
            );
            assert_eq!(role_code(expected.id), expected.code);
            assert_eq!(role_position(expected.id), Some(expected.position));
        }
        let unknown = "Custom speaker";
        assert_eq!(role_definition(unknown), None);
        assert_eq!(
            role_info(unknown),
            RoleInfo {
                label: "Custom",
                kind: RoleKind::Main,
                group: "기타",
            }
        );
        assert_eq!(role_code(unknown), unknown);
        assert_eq!(role_position(unknown), None);
    }

    #[test]
    fn known_vocabulary_is_complete() {
        assert_eq!(ROLES.len(), 27);
        assert_eq!(role_group("SW8"), "sub");
        assert_eq!(role_order("L:LF"), 0);
        assert_eq!(role_from_title("LFE 2", None), Some("SW2"));
        assert_eq!(role_from_title("L １", None), Some("L"));
        assert_eq!(role_from_title("L ١", None), Some("L"));
        assert_eq!(role_from_title("L १", None), Some("L"));
        assert_eq!(role_from_title("L ፩", None), Some("L"));
        assert_eq!(role_from_title("L ²", None), Some("L"));
        assert_eq!(role_from_title("L ⑴", None), Some("L"));
        assert_eq!(role_from_title("L ½", None), None);
        assert_eq!(role_from_title("L Ⅻ", None), None);
        assert_eq!(role_from_title("L\u{0903}", None), Some("L"));
        assert_eq!(role_from_title("L\u{001f}1", None), Some("L"));
        assert_eq!(role_from_title("SUB01", None), None);
        assert_eq!(role_from_title("서브우퍼02", None), None);
        assert_eq!(role_from_title("DBA L", None), None);
    }

    #[test]
    fn titles_with_the_channel_names_on_screen_name_their_role() {
        for (title, role) in [
            ("Left", "L"),
            ("right", "R"),
            ("Center 3", "C"),
            ("Left Surround 2", "Ls"),
            ("Right Top Front", "Tfr"),
            ("왼쪽", "L"),
            ("오른쪽", "R"),
            ("센터", "C"),
            ("왼쪽 서라운드", "Ls"),
            ("오른쪽서라운드 2", "Rs"),
            ("왼쪽 리어 서라운드", "Lb"),
            ("오른쪽 리어 서라운드", "Rb"),
            ("왼쪽 와이드", "Lw"),
            ("오른쪽 와이드", "Rw"),
            ("왼쪽 탑 프론트", "Tfl"),
            ("오른쪽 탑 프론트", "Tfr"),
            ("왼쪽 탑 미들", "Tml"),
            ("오른쪽 탑 미들", "Tmr"),
            ("왼쪽 탑 리어", "Tbl"),
            ("오른쪽 탑 리어", "Tbr"),
            ("왼쪽 프론트 하이트", "Hfl"),
            ("오른쪽 프론트 하이트", "Hfr"),
            ("왼쪽 리어 하이트", "Hbl"),
            ("오른쪽 리어 하이트", "Hbr"),
        ] {
            assert_eq!(role_from_title(title, None), Some(role), "{title}");
        }
        for title in ["Hallway 1", "Left over", "왼쪽 벽", "Custom"] {
            assert_eq!(role_from_title(title, None), None, "{title}");
        }
    }
}
