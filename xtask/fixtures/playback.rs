//@ rules: playback-cookies
//@ file: src/player.rs
fn play() {
    cmd.arg("--cookies-from-browser"); //~ playback-cookies
    let cookies = load(); //~ playback-cookies
    crate::auth::load(); //~ playback-cookies
    cmd.arg(format!("--cookies={path}")); //~ playback-cookies
    cmd.arg("--no-cookies");
    // cookies never reach mpv, since playback is anonymous
}

//@ file: src/app/prefetch.rs
use crate::auth; //~ playback-cookies

fn resolve() {
    auth::load(); //~ playback-cookies
}

//@ file: src/auth.rs
fn extract() {
    cmd.arg("--cookies");
}
