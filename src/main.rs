//! Terminal client for `YouTube` Music; audio plays on its own thread so the UI never blocks on it.

mod api;
mod app;
mod applog;
mod art;
mod auth;
mod browsers;
mod model;
mod player;
mod state;
mod ui;
mod visualizer;
mod ytdlp;

#[tokio::main]
async fn main() -> color_eyre::Result<()> {
    color_eyre::install()?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    if auth::cli(&args).await? {
        return Ok(());
    }
    let ytdlp = ytdlp::ensure().await?;
    app::run(ytdlp).await
}
