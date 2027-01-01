mod accumulator;
mod io;
mod patterns;

#[cfg(test)]
mod tests;

pub use accumulator::{
    ALGORITHM_VERSION, DigestLimits, ErrorContextWindow, LogDiagnostic, LogDigestAccumulator,
    LogDigestResult, LogFailure, RootCauseGroup, compute_signature_hash, digest_reader,
    digest_text,
};
pub use io::{digest_file_streaming, handle, handle_with_timing, read_to_string_capped};
pub use patterns::normalize_log_line_for_signature;
