//! Read Go declarations for stack navigation and gutter actions without running Go.
use gosyn::{
    ast::{Declaration, Expression, File, FuncDecl},
    token::{Keyword, LitKind, Operator, Token},
};

fn parse(text: &str) -> Option<File> {
    if let Ok(file) = gosyn::parse_source(text) {
        return Some(file);
    }
    // gosyn 0.3 consumes the closing paren of a compact import ("pkg").
    // Use a dummy import path with an explicit separator. Keep the original
    // scalar offsets, including when a path contains non-ASCII characters.
    if !text.contains("import") {
        return None;
    }
    let tokens = gosyn::tokenize_source(text).ok()?;
    let mut header = tokens
        .iter()
        .filter(|t| !matches!(t.token, Token::Comment(_)))
        .peekable();
    let mut fixed: Vec<_> = text.chars().collect();
    let mut changed = false;
    while let Some(t) = header.next() {
        match t.token {
            Token::Keyword(Keyword::Func | Keyword::Var | Keyword::Type | Keyword::Const) => break,
            Token::Literal(LitKind::String, _)
                if t.end >= t.start + 3
                    && header
                        .peek()
                        .is_some_and(|n| n.token == Token::Operator(Operator::ParenRight)) =>
            {
                fixed[t.start..t.end].fill(' ');
                fixed[t.start..t.start + 3].copy_from_slice(&['"', '"', ';']);
                changed = true;
            }
            _ => {}
        }
    }
    if !changed {
        return None;
    }
    gosyn::parse_source(fixed.into_iter().collect::<String>()).ok()
}

fn receiver(typ: &Expression) -> Option<&str> {
    match typ {
        Expression::Ident(id) => Some(&id.name),
        Expression::TypePointer(p) => receiver(&p.typ),
        Expression::Star(p) => receiver(&p.right),
        Expression::Index(i) => receiver(&i.left),
        Expression::IndexList(i) => receiver(&i.left),
        Expression::Paren(p) => receiver(&p.expr),
        _ => None,
    }
}

// Follow cmd/go/internal/load/test.go's isTest and isTestFunc checks. Go
// accepts *T or *alias.T, as well as an unnamed parameter.
fn mode(f: &FuncDecl, test: bool) -> Option<&'static str> {
    if f.recv.is_some()
        || f.body.is_none()
        || !f.typ.result.list.is_empty()
        || !f.typ.typ_params.list.is_empty()
    {
        return None;
    }
    let name = &f.name.name;
    let params = &f.typ.params.list;
    if !test {
        return (name == "main" && params.is_empty()).then_some("app");
    }
    let [param] = params.as_slice() else {
        return None;
    };
    if param.name.len() > 1 {
        return None;
    }
    let pointed = match &param.typ {
        Expression::TypePointer(p) => &*p.typ,
        Expression::Star(s) => &*s.right,
        _ => return None,
    };
    let ty = match pointed {
        Expression::Selector(s) => s.sel.name.as_str(),
        Expression::Ident(id) => id.name.as_str(),
        _ => return None,
    };
    let (prefix, mode) = match ty {
        "T" => ("Test", "test"),
        "B" => ("Benchmark", "benchmark"),
        _ => return None,
    };
    (!name.strip_prefix(prefix)?.starts_with(char::is_lowercase)).then_some(mode)
}

pub(super) fn entries(path: &str, text: &str) -> Vec<(u32, &'static str, String)> {
    let test = path.ends_with("_test.go");
    if !path.ends_with(".go")
        || text.len() > 2 << 20
        || !text.contains("func")
        || (test && !text.contains("Test") && !text.contains("Benchmark"))
        || (!test && !text.contains("main"))
    {
        return vec![];
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Some(file) = parse(text) else {
        return vec![];
    };
    if !test && file.pkg_name.name != "main" {
        return vec![];
    }
    let mut chars = text.chars();
    let mut offset = 0;
    let mut line = 0;
    file.decl
        .into_iter()
        .filter_map(|decl| {
            let Declaration::Function(f) = decl else {
                return None;
            };
            let mode = mode(&f, test)?;
            line += chars
                .by_ref()
                .take(f.typ.pos - offset)
                .filter(|c| *c == '\n')
                .count() as u32;
            offset = f.typ.pos;
            Some((line, mode, f.name.name))
        })
        .take(256)
        .collect()
}

fn matches_member(member: &str, expected: &str) -> bool {
    let mut name = member.to_owned();
    if let Some(start) = name.find('[') {
        let base = expected.split('.').next().unwrap();
        if name[..start].strip_prefix("(*").unwrap_or(&name[..start]) != base {
            return false;
        }
        let mut depth = 1;
        let Some(end) = name[start + 1..].char_indices().find_map(|(i, c)| {
            match c {
                '[' => depth += 1,
                ']' => depth -= 1,
                _ => {}
            }
            (depth == 0).then_some(start + 1 + i)
        }) else {
            return false;
        };
        if end == start + 1 {
            return false;
        }
        name.replace_range(start..=end, "");
    }
    if let Some((recv, method)) = name.strip_prefix("(*").and_then(|s| s.split_once(").")) {
        name = format!("{recv}.{method}");
    }
    let Some(rest) = name.strip_prefix(expected) else {
        return false;
    };
    if rest.is_empty() || rest == "-fm" {
        return true;
    }
    // Compiler-generated closures and wrappers have numbered suffixes.
    rest.strip_prefix('.').is_some_and(|tail| {
        tail.split('.').enumerate().all(|(index, part)| {
            let number = part.trim_start_matches(|c: char| c.is_ascii_alphabetic());
            !number.is_empty()
                && number.bytes().all(|b| b.is_ascii_digit())
                && match &part[..part.len() - number.len()] {
                    "" => index != 0 || expected == "init",
                    "func" | "gowrap" | "deferwrap" | "range" => true,
                    _ => false,
                }
        })
    })
}

pub(super) fn matches(
    text: &str,
    path: &str,
    line: u32,
    symbol: &str,
    import: Option<&str>,
) -> bool {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    // parse_source leaves line_info empty in gosyn 0.3. Only this one
    // one-based line is needed, and AST offsets count Unicode scalars.
    let mut lines = text.split_inclusive('\n');
    let start = lines
        .by_ref()
        .take(line.saturating_sub(1) as usize)
        .map(|s| s.chars().count())
        .sum::<usize>();
    let Some(content) = lines.next() else {
        return false;
    };
    let end = start + content.chars().count();
    let Some(file) = parse(text) else {
        return false;
    };
    let package = &file.pkg_name.name;
    let member = symbol.strip_prefix(&format!("{package}.")).or_else(|| {
        let import = import?;
        let test = if path.ends_with("_test.go") && package.ends_with("_test") {
            "_test"
        } else {
            ""
        };
        // The Go linker escapes dots in the last import path component.
        let last = import.rfind('/').map_or(0, |i| i + 1);
        let encoded = format!("{}{}", &import[..last], import[last..].replace('.', "%2e"));
        symbol
            .strip_prefix(&format!("{import}{test}."))
            .or_else(|| symbol.strip_prefix(&format!("{encoded}{test}.")))
    });
    let Some(member) = member else { return false };
    file.decl.iter().any(|decl| {
        let Declaration::Function(f) = decl else {
            return false;
        };
        let Some(body) = &f.body else { return false };
        if f.typ.pos >= end || body.pos.1 < start {
            return false;
        }
        match &f.recv {
            Some(fields) => fields
                .list
                .first()
                .and_then(|field| receiver(&field.typ))
                .is_some_and(|ty| matches_member(member, &format!("{ty}.{}", f.name.name))),
            None => matches_member(member, &f.name.name),
        }
    })
}
