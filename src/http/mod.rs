//! The middleware that times a request, and the `Server-Timing` header it sends.

pub(crate) mod header;
pub(crate) mod middleware;
