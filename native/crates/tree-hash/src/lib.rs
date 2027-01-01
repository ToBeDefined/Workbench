mod cache;
mod handler;
mod hasher;
mod loose_object;
mod tree;
mod walk;
#[cfg(all(unix, target_pointer_width = "64"))]
mod zlib_ffi;

#[cfg(test)]
mod tests;

pub use handler::handle;
pub use hasher::ObjectFormat;
pub use walk::{
    TreeHashOutput, compute_tree_oid, compute_tree_oid_uncached, reference_git_write_tree,
};
