use color_eyre::Result;
use image::DynamicImage;

pub const COVER_SIDE: u32 = 544;
pub const THUMB_SIDE: u32 = 320;

fn sized(url: &str, side: u32) -> String {
    match url.rsplit_once('=') {
        Some((base, tail)) if tail.starts_with('w') && tail.contains("-h") => {
            format!("{base}=w{side}-h{side}")
        }
        _ => url.to_owned(),
    }
}

pub async fn fetch(client: &reqwest::Client, url: &str, side: u32) -> Result<DynamicImage> {
    let bytes = client
        .get(sized(url, side))
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    Ok(tokio::task::spawn_blocking(move || {
        image::load_from_memory(&bytes).map(|decoded| {
            if decoded.width() > side || decoded.height() > side {
                decoded.thumbnail(side, side)
            } else {
                decoded
            }
        })
    })
    .await??)
}

#[cfg(test)]
mod tests {
    use super::{COVER_SIDE, sized};

    #[test]
    fn rewrites_googleusercontent_size() {
        assert_eq!(
            sized(
                "https://yt3.googleusercontent.com/abc=w120-h120-l90-rj",
                COVER_SIDE
            ),
            "https://yt3.googleusercontent.com/abc=w544-h544"
        );
        assert_eq!(
            sized("https://i.ytimg.com/x.jpg", COVER_SIDE),
            "https://i.ytimg.com/x.jpg"
        );
    }
}
