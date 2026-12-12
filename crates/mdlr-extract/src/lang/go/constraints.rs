//! Which files the go tool builds on this machine: `_GOOS`/`_GOARCH` file
//! name suffixes, `//go:build` (or legacy `// +build`) lines, and the
//! "Code generated ... DO NOT EDIT" marker of generated files.

const KNOWN_OS: &[&str] = &[
    "aix",
    "android",
    "darwin",
    "dragonfly",
    "freebsd",
    "hurd",
    "illumos",
    "ios",
    "js",
    "linux",
    "nacl",
    "netbsd",
    "openbsd",
    "plan9",
    "solaris",
    "wasip1",
    "windows",
    "zos",
];

const KNOWN_ARCH: &[&str] = &[
    "386",
    "amd64",
    "amd64p32",
    "arm",
    "armbe",
    "arm64",
    "arm64be",
    "loong64",
    "mips",
    "mipsle",
    "mips64",
    "mips64le",
    "mips64p32",
    "mips64p32le",
    "ppc",
    "ppc64",
    "ppc64le",
    "riscv",
    "riscv64",
    "s390",
    "s390x",
    "sparc",
    "sparc64",
    "wasm",
];

const UNIX_OS: &[&str] = &[
    "aix",
    "android",
    "darwin",
    "dragonfly",
    "freebsd",
    "hurd",
    "illumos",
    "ios",
    "linux",
    "netbsd",
    "openbsd",
    "solaris",
];

fn goos() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        os => os,
    }
}

fn goarch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        "x86" => "386",
        "powerpc64" => "ppc64",
        "loongarch64" => "loong64",
        "wasm32" => "wasm",
        arch => arch,
    }
}

/// Whether a build tag holds for the default build context of this machine
/// (cgo enabled, the gc compiler, every go1.N release).
fn tag_holds(tag: &str) -> bool {
    let os = goos();
    tag == os
        || tag == goarch()
        || (tag == "linux" && os == "android")
        || (tag == "solaris" && os == "illumos")
        || (tag == "darwin" && os == "ios")
        || (tag == "unix" && UNIX_OS.contains(&os))
        || tag == "cgo"
        || tag == "gc"
        || tag.strip_prefix("go1.").is_some_and(|v| {
            !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit())
        })
}

/// Whether a file name's `_GOOS`, `_GOARCH` or `_GOOS_GOARCH` suffix (before
/// `.go` and an optional `_test`) matches this machine.
pub(super) fn file_name_matches(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name);
    let Some(i) = stem.find('_') else {
        return true;
    };
    let mut parts: Vec<&str> = stem[i..].split('_').collect();
    if parts.last() == Some(&"test") {
        parts.pop();
    }
    let n = parts.len();
    if n >= 2
        && KNOWN_OS.contains(&parts[n - 2])
        && KNOWN_ARCH.contains(&parts[n - 1])
    {
        return tag_holds(parts[n - 2]) && tag_holds(parts[n - 1]);
    }
    if n >= 1
        && (KNOWN_OS.contains(&parts[n - 1])
            || KNOWN_ARCH.contains(&parts[n - 1]))
    {
        return tag_holds(parts[n - 1]);
    }
    true
}

/// What the comments before the package clause say about a file.
pub(super) struct Header {
    pub generated: bool,
    pub builds: bool,
}

/// Read the comments before the package clause: the generated-code marker and
/// the build constraint. A `//go:build` line wins over `// +build` lines.
pub(super) fn header(source: &str) -> Header {
    let mut generated = false;
    let mut go_build: Option<bool> = None;
    let mut plus_build = true;
    let mut lines = source.lines();
    while let Some(line) = lines.next() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(comment) = line.strip_prefix("//") {
            generated |= is_generated_marker(comment);
            if let Some(expr) = line.strip_prefix("//go:build") {
                if go_build.is_none() && expr.starts_with([' ', '\t']) {
                    go_build = Some(Expr::new(expr).eval());
                }
            } else if let Some(expr) =
                comment.trim_start().strip_prefix("+build")
            {
                plus_build &= plus_build_holds(expr);
            }
        } else if let Some(rest) = line.strip_prefix("/*") {
            let mut block = rest.to_string();
            let mut end = rest.contains("*/");
            while !end {
                let Some(next) = lines.next() else { break };
                block.push('\n');
                block.push_str(next);
                end = next.contains("*/");
            }
            generated |= is_generated_marker(&block);
        } else {
            break;
        }
    }
    Header { generated, builds: go_build.unwrap_or(plus_build) }
}

fn is_generated_marker(comment: &str) -> bool {
    comment.contains("Code generated") && comment.contains("DO NOT EDIT")
}

/// `// +build a,!b c`: space-separated alternatives of comma-separated terms.
fn plus_build_holds(expr: &str) -> bool {
    expr.split_whitespace().any(|alt| {
        alt.split(',').all(|term| match term.strip_prefix('!') {
            Some(tag) => !tag_holds(tag),
            None => tag_holds(term),
        })
    })
}

/// A `//go:build` expression: `||`, `&&`, `!`, parentheses and tags.
struct Expr<'a> {
    rest: &'a str,
}

impl<'a> Expr<'a> {
    fn new(expr: &'a str) -> Self {
        Self { rest: expr }
    }

    /// The expression's value; a malformed one does not hold.
    fn eval(mut self) -> bool {
        let value = self.or();
        value.unwrap_or(false) && self.rest.trim().is_empty()
    }

    fn eat(&mut self, token: &str) -> bool {
        self.rest = self.rest.trim_start();
        match self.rest.strip_prefix(token) {
            Some(rest) => {
                self.rest = rest;
                true
            }
            None => false,
        }
    }

    fn or(&mut self) -> Option<bool> {
        let mut value = self.and()?;
        while self.eat("||") {
            value |= self.and()?;
        }
        Some(value)
    }

    fn and(&mut self) -> Option<bool> {
        let mut value = self.not()?;
        while self.eat("&&") {
            value &= self.not()?;
        }
        Some(value)
    }

    fn not(&mut self) -> Option<bool> {
        if self.eat("!") {
            return self.not().map(|v| !v);
        }
        if self.eat("(") {
            let value = self.or()?;
            return self.eat(")").then_some(value);
        }
        self.rest = self.rest.trim_start();
        let len = self
            .rest
            .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.'))
            .unwrap_or(self.rest.len());
        if len == 0 {
            return None;
        }
        let tag = &self.rest[..len];
        self.rest = &self.rest[len..];
        Some(tag_holds(tag))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_name_suffixes() {
        assert!(file_name_matches("linux.go"));
        assert!(file_name_matches("x_test.go"));
        let other_os = if goos() == "windows" { "linux" } else { "windows" };
        assert!(!file_name_matches(&format!("x_{other_os}.go")));
        assert!(file_name_matches(&format!("x_{}.go", goos())));
        assert!(file_name_matches(&format!("x_{}_{}.go", goos(), goarch())));
        assert!(!file_name_matches(&format!("x_{other_os}_test.go")));
    }

    #[test]
    fn build_expressions() {
        assert!(Expr::new(" go1.18").eval());
        assert!(!Expr::new(" ignore").eval());
        assert!(Expr::new(" !ignore && (cgo || gc)").eval());
        assert!(!Expr::new(" ignore || !cgo").eval());
        assert!(!Expr::new(" (cgo").eval());
    }

    #[test]
    fn headers() {
        let h = header("// Code generated by x. DO NOT EDIT.\n\npackage a\n");
        assert!(h.generated && h.builds);
        let h = header("//go:build ignore\n\npackage main\n");
        assert!(!h.builds);
        let h = header("// +build ignore\n\npackage main\n");
        assert!(!h.builds);
        let h = header("package a\n// Code generated DO NOT EDIT\n");
        assert!(!h.generated);
    }
}
