//! Development-only entry point for exercising the transport in a separate process.
#[cfg(unix)]
fn main() -> anyhow::Result<()> {
    use forge_runtime::{unix, Host};
    use std::{path::PathBuf, sync::Arc};
    let socket = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or_else(|| anyhow::anyhow!("usage: host SOCKET"))?,
    );
    unix::serve(unix::bind(&socket)?, Arc::new(Host::default()))
}
#[cfg(not(unix))]
fn main() {
    eprintln!("The prototype socket transport currently supports Unix only.");
}
