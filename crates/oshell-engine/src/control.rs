use glob::glob;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlProgram {
    If {
        condition: String,
        then_body: String,
        else_body: Option<String>,
    },
    While {
        condition: String,
        body: String,
    },
    For {
        variable: String,
        words: Vec<String>,
        body: String,
    },
}

pub fn parse(source: &str) -> Option<ControlProgram> {
    let segments = source
        .split(';')
        .flat_map(|segment| segment.split('\n'))
        .map(str::trim)
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>();
    let first = segments.first()?.strip_prefix("if ")?;
    let then = segments
        .iter()
        .position(|segment| *segment == "then" || segment.starts_with("then "))?;
    let fi = segments.iter().rposition(|segment| *segment == "fi")?;
    if then == 0 || fi <= then {
        return None;
    }
    let condition = normalize_condition(&segments, 0, then, Some(first));
    let else_index = segments
        .iter()
        .enumerate()
        .skip(then + 1)
        .take(fi.saturating_sub(then + 1))
        .find_map(|(index, segment)| {
            (*segment == "else" || segment.starts_with("else ")).then_some(index)
        });
    let then_end = else_index.unwrap_or(fi);
    let then_body = body_after_keyword(&segments, then, then_end, "then");
    let else_body = else_index.map(|index| body_after_keyword(&segments, index, fi, "else"));
    Some(ControlProgram::If {
        condition,
        then_body,
        else_body,
    })
}

pub fn parse_while(source: &str) -> Option<ControlProgram> {
    let segments = split_segments(source);
    let first = segments.first()?.strip_prefix("while ")?;
    let do_index = segments
        .iter()
        .position(|segment| *segment == "do" || segment.starts_with("do "))?;
    let done = segments.iter().rposition(|segment| *segment == "done")?;
    if do_index == 0 || done <= do_index {
        return None;
    }
    Some(ControlProgram::While {
        condition: normalize_condition(&segments, 0, do_index, Some(first)),
        body: body_after_keyword(&segments, do_index, done, "do"),
    })
}

pub fn parse_for(source: &str) -> Option<ControlProgram> {
    let segments = split_segments(source);
    let first = segments.first()?.strip_prefix("for ")?;
    let (variable, words) = first.split_once(" in ")?;
    if variable.is_empty() || words.is_empty() {
        return None;
    }
    let do_index = segments
        .iter()
        .position(|segment| *segment == "do" || segment.starts_with("do "))?;
    let done = segments.iter().rposition(|segment| *segment == "done")?;
    if do_index == 0 || done <= do_index {
        return None;
    }
    Some(ControlProgram::For {
        variable: variable.trim().to_owned(),
        words: words.split_whitespace().map(str::to_owned).collect(),
        body: body_after_keyword(&segments, do_index, done, "do"),
    })
}

fn split_segments(source: &str) -> Vec<&str> {
    source
        .split(';')
        .flat_map(|segment| segment.split('\n'))
        .map(str::trim)
        .filter(|segment| !segment.is_empty())
        .collect()
}

fn normalize_condition(segments: &[&str], start: usize, end: usize, first: Option<&str>) -> String {
    let mut parts = Vec::new();
    if let Some(first) = first {
        parts.push(first.to_owned());
    }
    parts.extend(
        segments[start + 1..end]
            .iter()
            .map(|value| (*value).to_owned()),
    );
    parts.join("; ")
}

fn body_after_keyword(segments: &[&str], start: usize, end: usize, keyword: &str) -> String {
    let mut parts = Vec::new();
    let first = segments[start]
        .strip_prefix(keyword)
        .unwrap_or(segments[start])
        .trim();
    if !first.is_empty() {
        parts.push(first.to_owned());
    }
    parts.extend(
        segments[start + 1..end]
            .iter()
            .map(|value| (*value).to_owned()),
    );
    parts.join("; ")
}

pub fn glob_words(words: &[String], cwd: &std::path::Path) -> Vec<String> {
    let mut expanded = Vec::new();
    for word in words {
        if word.contains(['*', '?', '[']) {
            let pattern = cwd.join(word).to_string_lossy().into_owned();
            let mut matches = glob(&pattern)
                .ok()
                .into_iter()
                .flatten()
                .filter_map(Result::ok)
                .collect::<Vec<_>>();
            matches.sort();
            if matches.is_empty() {
                expanded.push(word.clone());
            } else {
                expanded.extend(matches.into_iter().map(|path| {
                    path.strip_prefix(cwd)
                        .unwrap_or(&path)
                        .to_string_lossy()
                        .into_owned()
                }));
            }
        } else {
            expanded.push(word.clone());
        }
    }
    expanded
}

#[cfg(test)]
mod tests {
    use super::{ControlProgram, parse};

    #[test]
    fn parses_minimal_if() {
        let source = "if true; then printf yes; else printf no; fi";
        let program = parse(source);

        assert_eq!(
            program,
            Some(ControlProgram::If {
                condition: "true".to_owned(),
                then_body: "printf yes".to_owned(),
                else_body: Some("printf no".to_owned()),
            })
        );
    }

    #[test]
    fn parses_minimal_while() {
        assert_eq!(
            super::parse_while("while false; do printf no; done"),
            Some(ControlProgram::While {
                condition: "false".to_owned(),
                body: "printf no".to_owned(),
            })
        );
    }
}
