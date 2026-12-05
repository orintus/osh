pub mod ast;
pub mod lexer;
pub mod lower;
mod posix;

pub use lexer::ParseError;
pub use posix::parse_posix;

#[must_use]
pub fn is_incomplete(error: &ParseError) -> bool {
    matches!(
        error,
        ParseError::UnterminatedQuote { .. } | ParseError::UnterminatedHeredoc { .. }
    )
}
