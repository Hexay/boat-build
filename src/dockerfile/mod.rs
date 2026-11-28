//! Dockerfile subset: lexing, word processing and instruction parsing. Scope is in docs/plan.md.

pub mod instr;
pub mod lexer;
pub mod parse;
pub mod words;

pub use instr::{Base, CmdForm, Dockerfile, Instr, SecretMount, Step};
pub use parse::parse;
