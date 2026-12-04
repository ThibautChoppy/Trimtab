use clap::Parser;
use tracing_subscriber::EnvFilter;
use trimtab::cli::{run, Cli};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("trimtab=info")),
        )
        .init();

    let cli = Cli::parse();
    run(cli).await?;
    Ok(())
}
