//! Dockerfile subset: lexing, word processing and instruction parsing. Scope is in docs/plan.md.

mod args;
mod copy;
pub mod heredoc;
pub mod instr;
pub mod lexer;
pub mod parse;
mod run;
pub mod words;

pub use instr::{Base, CmdForm, CopySpec, Dockerfile, Heredoc, Instr, SecretMount, Step};
pub use parse::parse;
