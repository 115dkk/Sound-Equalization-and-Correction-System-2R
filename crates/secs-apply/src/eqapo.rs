pub const MARKER: &str = "# SECS2R: managed by SECS 2R (this line and the next)";
pub const INCLUDE: &str = r"Include: SECS2R\SECS.txt";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IncludeState {
    Absent,
    Present,
    Damaged,
}

#[derive(Debug, Clone, Copy)]
struct Line<'a> {
    raw: &'a str,
    content: &'a str,
}

fn split_bom(text: &str) -> (&str, &str) {
    text.strip_prefix('\u{feff}')
        .map_or(("", text), |rest| ("\u{feff}", rest))
}

fn lines(text: &str) -> Vec<Line<'_>> {
    text.split_inclusive('\n')
        .map(|raw| {
            let content = raw
                .strip_suffix("\r\n")
                .or_else(|| raw.strip_suffix('\n'))
                .unwrap_or(raw);
            Line { raw, content }
        })
        .collect()
}

fn is_marker(line: &Line<'_>) -> bool {
    line.content.trim_end() == MARKER
}

fn is_include(line: &Line<'_>) -> bool {
    line.content.trim_end() == INCLUDE
}

/// Whether Equalizer APO runs the lines below this one only sometimes, or not
/// for every device, channel or stage.
fn selects_what_runs(line: &Line<'_>) -> bool {
    line.content.split_once(':').is_some_and(|(command, _)| {
        [
            "If", "ElseIf", "Else", "EndIf", "Device", "Channel", "Stage",
        ]
        .iter()
        .any(|name| command.trim().eq_ignore_ascii_case(name))
    })
}

fn without_managed_lines(text: &str) -> Option<String> {
    let (bom, body) = split_bom(text);
    let lines = lines(body);
    let mut changed = false;
    let mut result = String::with_capacity(text.len());
    result.push_str(bom);

    let mut index = 0;
    while index < lines.len() {
        if is_marker(&lines[index]) {
            changed = true;
            index += 1;
            if let Some(include) = lines.get(index).filter(|line| is_include(line)) {
                index += 1;
                // An unterminated include ends the file: `with_include` ended
                // the original's last line for it, so that ending goes too.
                if include.raw == include.content && index == lines.len() {
                    let end = result
                        .strip_suffix("\r\n")
                        .or_else(|| result.strip_suffix('\n'));
                    if let Some(end) = end.filter(|end| end.len() > bom.len()) {
                        result.truncate(end.len());
                    }
                }
            }
        } else {
            result.push_str(lines[index].raw);
            index += 1;
        }
    }

    changed.then_some(result)
}

fn line_ending(text: &str) -> &'static str {
    text.find('\n').map_or("\n", |index| {
        if text.as_bytes().get(index.wrapping_sub(1)) == Some(&b'\r') {
            "\r\n"
        } else {
            "\n"
        }
    })
}

pub fn include_state(config_txt: &str) -> IncludeState {
    let (_, body) = split_bom(config_txt);
    let lines = lines(body);
    let indices = |wanted: fn(&Line<'_>) -> bool| {
        lines
            .iter()
            .enumerate()
            .filter_map(|(index, line)| wanted(line).then_some(index))
            .collect::<Vec<_>>()
    };

    // An unmarked include counts too: Equalizer APO runs the design once for
    // every include it reads.
    match (
        indices(is_marker).as_slice(),
        indices(is_include).as_slice(),
    ) {
        ([], []) => IncludeState::Absent,
        ([marker], [include]) if marker + 1 == *include => IncludeState::Present,
        // Which of the includes run cannot be told here, and taking out the one
        // that does would end the correction.
        ([marker], includes)
            if includes.contains(&(marker + 1)) && lines.iter().any(selects_what_runs) =>
        {
            IncludeState::Present
        }
        _ => IncludeState::Damaged,
    }
}

/// Marks the first managed include left in `text`, in its place, and drops the
/// others. `None` when there is none.
fn adopt_include(text: &str, ending: &str) -> Option<String> {
    let (bom, body) = split_bom(text);
    let lines = lines(body);
    let first = lines.iter().position(is_include)?;
    let mut result = String::with_capacity(text.len() + MARKER.len() + ending.len());
    result.push_str(bom);
    for (index, line) in lines.iter().enumerate() {
        if index == first {
            result.push_str(MARKER);
            result.push_str(ending);
        } else if is_include(line) {
            continue;
        }
        result.push_str(line.raw);
    }
    Some(result)
}

/// Adds or repairs the managed marker and include lines. An include that lost
/// its marker is marked again instead of getting a second one beside it.
pub fn with_include(config_txt: &str) -> Option<String> {
    if include_state(config_txt) == IncludeState::Present {
        return None;
    }

    let ending = line_ending(config_txt);
    let mut result = without_managed_lines(config_txt).unwrap_or_else(|| config_txt.to_owned());
    if let Some(adopted) = adopt_include(&result, ending) {
        return Some(adopted);
    }
    let body_is_empty = split_bom(&result).1.is_empty();
    // A file whose last line has no ending (Equalizer APO's own default) gets
    // the ending before the pair and none after it, so removing the pair
    // restores every original byte.
    let unterminated = !body_is_empty && !result.ends_with('\n');
    if unterminated {
        result.push_str(ending);
    }
    result.push_str(MARKER);
    result.push_str(ending);
    result.push_str(INCLUDE);
    if !unterminated {
        result.push_str(ending);
    }
    Some(result)
}

/// Removes marker lines and the managed include immediately following each one.
pub fn without_include(config_txt: &str) -> Option<String> {
    without_managed_lines(config_txt)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(ending: &str) -> String {
        format!("{MARKER}{ending}{INCLUDE}{ending}")
    }

    #[test]
    fn eqapo_config() {
        assert_eq!(include_state("Preamp: -3 dB\n"), IncludeState::Absent);
        assert_eq!(
            with_include("Preamp: -3 dB\n"),
            Some(format!("Preamp: -3 dB\n{}", pair("\n")))
        );
        assert_eq!(
            with_include("Preamp: -3 dB\r\n"),
            Some(format!("Preamp: -3 dB\r\n{}", pair("\r\n")))
        );
        assert_eq!(
            with_include("\u{feff}Preamp: -3 dB\n"),
            Some(format!("\u{feff}Preamp: -3 dB\n{}", pair("\n")))
        );
        assert_eq!(
            with_include("Preamp: -3 dB"),
            Some(format!("Preamp: -3 dB\n{MARKER}\n{INCLUDE}"))
        );
        assert_eq!(
            with_include("Preamp: -3 dB\r\nInclude: example.txt"),
            Some(format!(
                "Preamp: -3 dB\r\nInclude: example.txt\r\n{MARKER}\r\n{INCLUDE}"
            ))
        );
    }

    #[test]
    fn intact_pair_is_present_and_unchanged() {
        let config = format!("Preamp: -3 dB\n{}", pair("\n"));
        assert_eq!(include_state(&config), IncludeState::Present);
        assert_eq!(with_include(&config), None);

        let trailing_marker_space = format!("{MARKER}  \t\n{INCLUDE}\n");
        assert_eq!(include_state(&trailing_marker_space), IncludeState::Present);
    }

    #[test]
    fn trailing_spaces_are_managed_and_repair_revert_count_real_includes() {
        let user = "Include: user.txt\n";
        let spaced = format!("{user}{MARKER}\n{INCLUDE}  \t\n");
        assert_eq!(include_state(&spaced), IncludeState::Present);
        assert_eq!(with_include(&spaced), None);
        assert_eq!(
            without_include(&spaced),
            Some(user.to_owned()),
            "revert removes the managed include and preserves user includes"
        );

        let damaged = format!("{user}{MARKER}\n{INCLUDE}  \n{MARKER}\n{INCLUDE}\n");
        assert_eq!(include_state(&damaged), IncludeState::Damaged);
        let repaired = with_include(&damaged).expect("duplicate pairs must be repaired");
        assert_eq!(include_state(&repaired), IncludeState::Present);
        assert_eq!(
            repaired
                .lines()
                .filter(|line| line.trim_end() == INCLUDE)
                .count(),
            1
        );
        assert!(repaired.contains(user));
        let reverted = without_include(&repaired).expect("managed pair must be removed");
        assert_eq!(
            reverted
                .lines()
                .filter(|line| line.trim_end() == INCLUDE)
                .count(),
            0
        );
        assert_eq!(reverted, user);
    }

    #[test]
    fn repair_adopts_an_include_that_lost_its_marker() {
        let user = "\u{feff}Include: user.txt\r\n# keep this  \r\n";
        for damaged in [
            // The marker was deleted, a row went between, the include moved up,
            // an earlier version had doubled it, and trailing blanks.
            format!("{user}{INCLUDE}\r\n"),
            format!("{user}{MARKER}\r\nPreamp: -1 dB\r\n{INCLUDE}\r\n"),
            format!("{user}{INCLUDE}\r\n{MARKER}\r\n"),
            format!("{user}{INCLUDE}\r\n{}", pair("\r\n")),
            format!("{user}{INCLUDE} \t\r\n{INCLUDE}\r\nPreamp: -2 dB\r\n"),
            // Equalizer APO's Editor turned the row off, the service added the
            // pair again, and the Editor turned the old row on.
            format!("{user}{INCLUDE}\r\nPreamp: -3 dB\r\n{}", pair("\r\n")),
        ] {
            let own = |text: &str| {
                text.lines()
                    .filter(|line| !matches!(line.trim_end(), MARKER | INCLUDE))
                    .map(|line| format!("{line}\r\n"))
                    .collect::<String>()
            };
            assert_eq!(include_state(&damaged), IncludeState::Damaged);
            let repaired = with_include(&damaged).unwrap();
            assert_eq!(repaired.matches(INCLUDE).count(), 1, "{repaired:?}");
            assert_eq!(include_state(&repaired), IncludeState::Present);
            assert_eq!(with_include(&repaired), None);
            assert_eq!(own(&repaired), own(&damaged));
            assert_eq!(without_include(&repaired).unwrap(), own(&damaged));
        }
    }

    #[test]
    fn an_include_that_may_not_run_leaves_the_intact_pair_alone() {
        let pair = pair("\n");
        for config in [
            format!("{pair}If: 0\n{INCLUDE}\nEndIf:\n"),
            format!("If: 0\n{pair}EndIf:\n{INCLUDE}\n"),
            format!("Device: Headphones\n{INCLUDE}\nDevice: all\n{pair}"),
        ] {
            assert_eq!(include_state(&config), IncludeState::Present, "{config}");
            assert_eq!(with_include(&config), None);
        }
        // Every line of this one runs, so the design would run twice.
        let doubled = format!("Preamp: -1 dB\n{INCLUDE}\n{pair}");
        assert_eq!(include_state(&doubled), IncludeState::Damaged);
    }

    #[test]
    fn an_adopted_include_keeps_its_place() {
        let text = format!("Preamp: -1 dB\n{INCLUDE}\nFilter: ON PK Fc 100 Hz Gain -2 dB Q 1\n");
        assert_eq!(
            with_include(&text),
            Some(format!(
                "Preamp: -1 dB\n{}Filter: ON PK Fc 100 Hz Gain -2 dB Q 1\n",
                pair("\n")
            ))
        );
        // The last line has no ending.
        let repaired = with_include(&format!("Preamp: -1 dB\n{INCLUDE}")).unwrap();
        assert_eq!(repaired, format!("Preamp: -1 dB\n{MARKER}\n{INCLUDE}"));
        assert_eq!(without_include(&repaired).unwrap(), "Preamp: -1 dB");
    }

    #[test]
    fn damaged_pairs_are_repaired_once() {
        for damaged in [
            format!("alpha\n{MARKER}\nomega\n"),
            format!("alpha\n{MARKER}\nInclude: other.txt \n"),
            format!("{MARKER}\n{INCLUDE}\n{MARKER}\n{INCLUDE}\n"),
        ] {
            assert_eq!(include_state(&damaged), IncludeState::Damaged);
            let repaired = with_include(&damaged).expect("damaged text must be repaired");
            assert_eq!(include_state(&repaired), IncludeState::Present);
            assert_eq!(repaired.matches(MARKER).count(), 1);
        }
    }

    #[test]
    fn removal_preserves_other_bytes_and_handwritten_include() {
        let handwritten = format!("Preamp: -3 dB  \r\n{INCLUDE}\r\n");
        assert_eq!(without_include(&handwritten), None);

        let managed = format!("\u{feff}{handwritten}{MARKER}\r\n{INCLUDE}\r\n");
        assert_eq!(
            without_include(&managed),
            Some(format!("\u{feff}{handwritten}"))
        );

        let damaged = format!("one\n{MARKER}\nkeep me\n");
        assert_eq!(without_include(&damaged), Some("one\nkeep me\n".into()));
    }

    #[test]
    fn adding_then_removing_round_trips_every_byte() {
        for original in [
            "",
            "one\n",
            "one\r\n",
            "\u{feff}one\n",
            "one",
            "one\r\ntwo",
            "\u{feff}one",
            "\u{feff}",
        ] {
            let added = with_include(original).expect("pair is initially absent");
            assert_eq!(include_state(&added), IncludeState::Present);
            assert_eq!(without_include(&added).as_deref(), Some(original));
        }
    }
}
