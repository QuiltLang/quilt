//! What the C and C++ languages share. Their grammars agree on the node kinds
//! that matter here (tree-sitter-cpp is built on tree-sitter-c), and both
//! hosts build generated code as strings the same way, differing only in how a
//! string is spelled.

pub mod lang;
pub mod strhost;
