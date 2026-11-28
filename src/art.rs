use color_eyre::Result;
use image::DynamicImage;

fn full_size(url: &str) -> String {
    match url.rsplit_once('=') {
        Some((base, tail)) if tail.starts_with('w') && tail.contains("-h") => {
            format!("{base}=w544-h544")
        }
        _ => url.to_owned(),
    }
}

pub async fn fetch(client: &reqwest::Client, url: &str) -> Result<DynamicImage> {
    let bytes = client
        .get(full_size(url))
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    Ok(tokio::task::spawn_blocking(move || image::load_from_memory(&bytes)).await??)
}

#[cfg(test)]
mod tests {
    use super::full_size;

    #[test]
    fn rewrites_googleusercontent_size() {
        assert_eq!(
            full_size("https://yt3.googleusercontent.com/abc=w120-h120-l90-rj"),
            "https://yt3.googleusercontent.com/abc=w544-h544"
        );
        assert_eq!(
            full_size("https://i.ytimg.com/x.jpg"),
            "https://i.ytimg.com/x.jpg"
        );
    }
}
