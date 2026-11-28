//! ytmusic-tui — a lightweight, beautiful `YouTube` Music terminal client.

mod api;
mod app;
mod art;
mod auth;
mod browsers;
mod model;
mod player;
mod state;
mod ui;
mod visualizer;

#[tokio::main]
async fn main() -> color_eyre::Result<()> {
    color_eyre::install()?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    if auth::cli(&args).await? {
        return Ok(());
    }
    app::run().await
}
