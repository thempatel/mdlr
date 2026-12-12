//! Normalized source tokens, for copy-paste detection.

/// One token of a source file, normalized so that copies with renamed
/// variables or changed constants still match: every identifier is `$ID`,
/// every number or string literal is `$LIT`, and keywords and punctuation
/// are their own text. Comments are not tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub value: &'static str,
    /// 1-based line.
    pub line: u32,
}

pub const NORMALIZED_ID: &str = "$ID";
pub const NORMALIZED_LIT: &str = "$LIT";
