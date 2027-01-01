mod handler;
mod parser;
mod rules;
mod walker;
mod wrappers;

#[cfg(test)]
mod tests;

pub use handler::{handle, handle_with_timing};
pub use rules::{is_git_reset_hard, is_rm_recursive_force, normalize_program_name};
pub use walker::{
    ALGORITHM_VERSION, MAX_DEPTH, MAX_NODES, ShellAnalysis, ShellInvocation, analyze,
};
