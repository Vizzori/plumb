//! What little of a file's syntax plumb reads for itself: which function a line is in.

/// The name of the function a line defines, if it defines one.
fn defined(line: &str) -> Option<String> {
    for keyword in ["fn ", "function ", "def "] {
        if let Some(i) = line.find(keyword) {
            if line[..i]
                .chars()
                .last()
                .is_some_and(|c| c.is_alphanumeric() || c == '_')
            {
                continue;
            }
            let name: String = line[i + keyword.len()..]
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    None
}

/// The function that encloses a line, by name and line range, if the file's syntax shows one.
/// It reaches to the next function, so it may take in what stands between the two.
pub fn enclosing_function(content: &str, line: u32) -> Option<(String, u32, u32)> {
    let all: Vec<&str> = content.lines().collect();
    let (name, start) = (1..=line.min(all.len() as u32))
        .rev()
        .find_map(|n| defined(all[(n - 1) as usize]).map(|name| (name, n)))?;
    let end = (start + 1..=all.len() as u32)
        .find(|n| defined(all[(*n - 1) as usize]).is_some())
        .map(|n| n - 1)
        .unwrap_or(all.len() as u32);
    Some((name, start, end))
}

/// The lines of the function around `line`, from its definition to its end by braces or, without
/// any, by indentation; none when the line is past that end.
pub fn function_lines(content: &str, line: u32) -> Option<(u32, u32)> {
    let (_, start, limit) = enclosing_function(content, line)?;
    let body: Vec<&str> = content
        .lines()
        .skip(start as usize - 1)
        .take((limit - start + 1) as usize)
        .collect();
    let indent = |text: &str| text.len() - text.trim_start().len();
    let (mut depth, mut opened) = (0i64, false);
    let mut end = start;
    for (n, text) in body.iter().enumerate() {
        for c in text.chars() {
            match c {
                '{' => (depth, opened) = (depth + 1, true),
                '}' => depth -= 1,
                _ => {}
            }
        }
        if !opened && n > 0 && !text.trim().is_empty() && indent(text) <= indent(body[0]) {
            break;
        }
        if opened || !text.trim().is_empty() {
            end = start + n as u32;
        }
        if opened && depth <= 0 {
            break;
        }
    }
    (line <= end).then_some((start, end))
}

/// The lines of the function called `name`.
pub fn function_named(content: &str, name: &str) -> Option<(u32, u32)> {
    let line = content
        .lines()
        .position(|text| defined(text).as_deref() == Some(name))?;
    function_lines(content, line as u32 + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_enclosing_function() {
        let text = "fn a() {\n  1\n}\nfn b() {\n  2\n}\n";
        assert_eq!(enclosing_function(text, 5), Some(("b".into(), 4, 6)));
        assert_eq!(enclosing_function(text, 2), Some(("a".into(), 1, 3)));
        assert_eq!(enclosing_function("x\ny\n", 2), None);
    }

    #[test]
    fn a_function_ends_with_its_braces_or_its_indentation() {
        let rust =
            "fn a() {\n  if x { 1 }\n}\n\nstruct S;\n/// Doc of b.\nfn b() {}\nconst C: u8 = 1;\n";
        assert_eq!(function_lines(rust, 2), Some((1, 3)));
        assert_eq!(function_lines(rust, 5), None);
        assert_eq!(function_lines(rust, 7), Some((7, 7)));
        assert_eq!(function_lines(rust, 8), None);
        let python = "def a():\n    x = 1\n\n    return x\n\n\nY = a()\n";
        assert_eq!(function_lines(python, 4), Some((1, 4)));
        assert_eq!(function_lines(python, 7), None);
        assert_eq!(function_named(rust, "b"), Some((7, 7)));
    }
}
