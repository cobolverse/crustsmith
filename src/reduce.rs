//! Delta-debugging reducer: shrink a failing program statement by statement.

fn is_opener(head: &str, line: &str) -> bool {
    match head {
        "IF" | "EVALUATE" | "STRING" | "UNSTRING" | "READ" => true,
        "PERFORM" => line.contains(" UNTIL ") || line.contains(" VARYING "),
        _ => false,
    }
}

fn is_closer(head: &str) -> bool {
    matches!(
        head,
        "END-IF" | "END-PERFORM" | "END-EVALUATE" | "END-STRING" | "END-UNSTRING" | "END-READ"
    )
}

/// Without a parse: segment the PROCEDURE DIVISION body into top-level
/// statement units, returning inclusive [start, end] line indices (absolute
/// in `lines`).
fn segment_procedure(lines: &[String]) -> Vec<(usize, usize)> {
    let mut units = Vec::new();
    let mut in_proc = false;
    let mut depth = 0i32;
    let mut start: Option<usize> = None;
    for (i, raw) in lines.iter().enumerate() {
        let s = raw.trim();
        let su = s.to_ascii_uppercase();
        if su.starts_with("PROCEDURE DIVISION") {
            in_proc = true;
            depth = 0;
            start = None;
            continue;
        }
        if su.starts_with("END PROGRAM") {
            // the next program's divisions are not procedure statements
            in_proc = false;
            continue;
        }
        if !in_proc {
            continue;
        }
        if s.is_empty() || s.starts_with("*>") {
            continue;
        }
        let head = s
            .split_whitespace()
            .next()
            .unwrap_or("")
            .trim_end_matches('.')
            .to_ascii_uppercase();
        if start.is_none() {
            start = Some(i);
        }
        let opener = is_opener(&head, &su);
        let closer = is_closer(&head);
        if opener {
            depth += 1;
        }
        if closer {
            depth -= 1;
        }
        let simple_end = s.trim_end().ends_with('.') && !opener && !closer;
        if depth <= 0 && (closer || simple_end) {
            // a program's ending and paragraph or section headers stay: without
            // them the program means something else (or nothing)
            let first = lines[start.unwrap()].trim().to_ascii_uppercase();
            let keep = first.starts_with("STOP RUN")
                || first.starts_with("GOBACK")
                || first.starts_with("EXIT")
                || lines[start.unwrap()].len() - lines[start.unwrap()].trim_start().len() < 12;
            if !keep {
                units.push((start.unwrap(), i));
            }
            start = None;
            depth = 0;
        }
    }
    units
}

const VERBS: &[&str] = &[
    "MOVE", "ADD", "SUBTRACT", "MULTIPLY", "DIVIDE", "COMPUTE", "DISPLAY", "IF", "PERFORM",
    "EVALUATE", "INSPECT", "STRING", "UNSTRING", "SET", "OPEN", "CLOSE", "READ", "WRITE", "SORT",
    "CALL", "GO", "CONTINUE", "INITIALIZE",
];

/// Lines that belong to the statement before them but are not part of a
/// continuation: phrase heads and scope terminators.
fn is_clause(head: &str) -> bool {
    matches!(head, "ELSE" | "WHEN" | "AT" | "ON" | "NOT" | "INVALID") || head.starts_with("END-")
}

fn head_of(s: &str) -> String {
    s.split_whitespace().next().unwrap_or("").trim_end_matches('.').to_ascii_uppercase()
}

/// Without a parse: every statement in the procedure division, nested ones
/// included, as inclusive line ranges. A statement with a scope (IF ... END-IF, or any
/// verb followed by an AT END / ON SIZE ERROR phrase) runs to its END-verb.
fn segment_nested(lines: &[String]) -> Vec<(usize, usize)> {
    let mut units = Vec::new();
    let mut in_proc = false;
    // indices of procedure lines that matter, with their heads
    let mut body: Vec<(usize, String, usize)> = Vec::new(); // (line, head, indent)
    for (i, raw) in lines.iter().enumerate() {
        let s = raw.trim();
        let su = s.to_ascii_uppercase();
        if su.starts_with("PROCEDURE DIVISION") {
            in_proc = true;
            continue;
        }
        if su.starts_with("END PROGRAM") {
            in_proc = false;
            continue;
        }
        if !in_proc || s.is_empty() || s.starts_with("*>") {
            continue;
        }
        let indent = raw.len() - raw.trim_start().len();
        body.push((i, head_of(s), indent));
    }
    for k in 0..body.len() {
        let (line, ref head, indent) = body[k];
        if indent < 12 || !VERBS.contains(&head.as_str()) {
            continue;
        }
        // the statement's own continuation lines are indented 8 or more past it
        let mut j = k + 1;
        while j < body.len() && body[j].2 >= indent + 8 && !is_clause(&body[j].1) && !VERBS.contains(&body[j].1.as_str()) {
            j += 1;
        }
        let up = lines[line].to_ascii_uppercase();
        let scoped = is_opener(head, &up)
            || (j < body.len() && body[j].2 > indent && matches!(body[j].1.as_str(), "AT" | "ON" | "NOT" | "INVALID"));
        if !scoped {
            units.push((line, body[j - 1].0));
            continue;
        }
        // find the matching END-<verb>, counting nested statements of the same verb
        let want = format!("END-{}", head);
        let mut depth = 0;
        let mut end = None;
        for m in k + 1..body.len() {
            let h = &body[m].1;
            if h == head && body[m].2 >= 12 {
                let um = lines[body[m].0].to_ascii_uppercase();
                if head != "PERFORM" || is_opener(h, &um) {
                    depth += 1;
                }
            } else if *h == want {
                if depth == 0 {
                    end = Some(body[m].0);
                    break;
                }
                depth -= 1;
            }
        }
        if let Some(e) = end {
            units.push((line, e));
        }
    }
    units
}

/// Sentences and statements as cobfront reads them: inclusive 0-based line
/// ranges from each one's first token to its last (`Statement::end`: the
/// END-verb of a scoped statement). STOP RUN, GOBACK and EXIT, and the
/// sentences holding them, are kept. None if the program does not parse.
/// Inclusive 0-based line ranges.
type Units = Vec<(usize, usize)>;

fn segment_parsed(text: &str) -> Option<(Units, Units)> {
    use cobfront::ast::Stmt;
    let parsed = crate::parse(text);
    if parsed.has_errors() {
        return None;
    }
    let ends_run = |s: &Stmt| matches!(s, Stmt::Stop { .. } | Stmt::GoBack { .. } | Stmt::Exit { .. });
    let (mut top, mut nested) = (Vec::new(), Vec::new());
    for prog in crate::programs(&parsed.unit) {
        let Some(pd) = &prog.procedure else { continue };
        for sec in &pd.sections {
            for para in &sec.paragraphs {
                for sent in &para.sentences {
                    let (Some(first), Some(last)) = (sent.statements.first(), sent.statements.last()) else {
                        continue;
                    };
                    if first.pos.file == 0 && last.end.file == 0 && !sent.statements.iter().any(|st| ends_run(&st.stmt)) {
                        top.push((first.pos.line as usize - 1, last.end.line as usize - 1));
                    }
                }
            }
        }
        for st in prog.statements() {
            if st.pos.file == 0 && st.end.file == 0 && !ends_run(&st.stmt) {
                nested.push((st.pos.line as usize - 1, st.end.line as usize - 1));
            }
        }
    }
    Some((top, nested))
}

/// Greedily remove procedure statements, top-level sentences first and then
/// nested statements, largest first, while `still_fails`
/// holds for the smaller program; at most `budget` candidates are tried.
/// Statements are found by parsing with cobfront; a program it can't parse
/// is cut by lines instead.
pub fn minimize<F: FnMut(&str) -> bool>(text: &str, budget: i32, mut still_fails: F) -> String {
    let lines: Vec<String> = text.lines().map(String::from).collect();
    let (mut units, mut nested) =
        segment_parsed(text).unwrap_or_else(|| (segment_procedure(&lines), segment_nested(&lines)));
    nested.sort_by_key(|&(a, b)| std::cmp::Reverse(b - a));
    for u in nested {
        if !units.contains(&u) {
            units.push(u);
        }
    }
    if units.is_empty() {
        return text.to_string();
    }
    let mut removed = vec![false; lines.len()];
    let mut budget = budget;
    let mut improved = true;
    while improved && budget > 0 {
        improved = false;
        for &(s, e) in &units.clone() {
            if budget <= 0 {
                break;
            }
            let fresh: Vec<usize> = (s..=e).filter(|&k| !removed[k]).collect();
            if fresh.is_empty() {
                continue;
            }
            // tentatively remove what is left of this unit
            for &k in &fresh {
                removed[k] = true;
            }
            let cand = render(&lines, &removed);
            budget -= 1;
            if still_fails(&cand) {
                improved = true; // keep it removed
            } else {
                for &k in &fresh {
                    removed[k] = false; // restore
                }
            }
        }
    }
    render(&lines, &removed)
}

fn render(lines: &[String], removed: &[bool]) -> String {
    let mut out = String::new();
    for (i, l) in lines.iter().enumerate() {
        if !removed[i] {
            out.push_str(l);
            out.push('\n');
        }
    }
    out
}


#[cfg(test)]
mod tests {
    use super::*;

    const PROG: &str = "       PROCEDURE DIVISION.
            MOVE 1 TO A.
            PERFORM UNTIL C > 3
                MOVE 2 TO B
                DISPLAY \"X\" B
                        A
                IF A = 1
                    DISPLAY \"BAD\"
                END-IF
                ADD 1 TO C
            END-PERFORM
            STOP RUN.
";

    #[test]
    fn nested_statements_are_units() {
        let lines: Vec<String> = PROG.lines().map(String::from).collect();
        let u = segment_nested(&lines);
        assert!(u.contains(&(2, 10)), "{:?}", u); // the PERFORM block
        assert!(u.contains(&(4, 5)), "{:?}", u); // DISPLAY with its continuation
        assert!(u.contains(&(6, 8)), "{:?}", u); // the nested IF
        assert!(u.contains(&(7, 7)), "{:?}", u); // a statement inside the IF
    }

    #[test]
    fn parsed_segments_match_the_line_scanner() {
        let prog = format!(
            "       IDENTIFICATION DIVISION.\n       PROGRAM-ID. T.\n       DATA DIVISION.\n       WORKING-STORAGE SECTION.\n       01 A PIC 9.\n       01 B PIC 9.\n       01 C PIC 9.\n{}",
            PROG
        );
        let (top, nested) = segment_parsed(&prog).expect("parses");
        let lines: Vec<String> = prog.lines().map(String::from).collect();
        // every unit the line scanner finds, cobfront finds too
        for u in segment_procedure(&lines).iter().chain(&segment_nested(&lines)) {
            assert!(top.contains(u) || nested.contains(u), "{:?} missing: {:?} {:?}", u, top, nested);
        }
        // and STOP RUN's sentence stays whole
        assert!(top.iter().chain(&nested).all(|&(_, e)| e < 18), "{:?} {:?}", top, nested);
    }

    #[test]
    fn minimize_reaches_inside_blocks() {
        // "fails" while the program still displays BAD inside the loop
        let small = minimize(PROG, 100, |c| c.contains("\"BAD\"") && c.contains("PERFORM UNTIL"));
        assert!(!small.contains("MOVE 2 TO B"), "{}", small);
        assert!(!small.contains("ADD 1 TO C"), "{}", small);
        assert!(small.contains("\"BAD\""));
    }
}
