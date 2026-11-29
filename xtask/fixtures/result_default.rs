//@ rules: result-to-default
//@ file: src/store.rs
use std::fs;
use std::fs::File;
use std::io::{self, Read};

struct Handle;

impl Handle {
    fn save(&self, path: u8) -> Result<(), Failure> { Ok(()) }
    fn find(&self, key: u8) -> Option<u8> { None }
}

fn local_fail(a: u8) -> io::Result<()> { Ok(()) }
fn local_value(a: u8) -> u8 { a }
fn local_option(a: u8) -> Option<u8> { None }

fn std_calls(path: &Path) {
    let text = fs::read_to_string(path).ok(); //~ result-to-default
    let bytes = std::fs::read(path).unwrap_or_default(); //~ result-to-default
    let meta = fs::metadata(path).unwrap_or(fallback); //~ result-to-default
    let dir = fs::read_dir(path).unwrap_or_else(|_| empty()); //~ result-to-default
    let file = File::open(path).ok(); //~ result-to-default
    let made = File::create(path).ok(); //~ result-to-default
}

fn passthrough(path: &Path) {
    let name = fs::read_to_string(path).map(|text| text.trim().to_owned()).unwrap_or_default(); //~ result-to-default
    let mapped = fs::read(path).map_err(|e| e.kind()).ok(); //~ result-to-default
    let chained = fs::read_to_string(path).and_then(|text| parse(text)).ok(); //~ result-to-default
}

async fn awaited(tx: Sender, handle: Handle) {
    let sent = tx.send(1).await.ok(); //~ result-to-default
    let flushed = tx.flush().await.unwrap_or_default(); //~ result-to-default
    let saved = handle.save(1).ok(); //~ result-to-default
    let local = local_fail(1).ok(); //~ result-to-default
    let multi = handle
        .save(1)
        .ok(); //~ result-to-default
    let tokio_file = tokio::fs::read(path).await.ok(); //~ result-to-default
}

fn builders() {
    let thread = std::thread::Builder::new().name("x".into()).spawn(work).ok(); //~ result-to-default
    let client = reqwest::Client::builder().timeout(limit).build().unwrap_or_default(); //~ result-to-default
    let other = reqwest::ClientBuilder::new().build().unwrap_or_default(); //~ result-to-default
}

fn not_results(handle: Handle, text: &str, items: Vec<u8>) {
    let number = text.parse::<u8>().ok();
    let small = u8::try_from(300_u32).ok();
    let into = items.len().try_into().unwrap_or_default();
    let found = handle.find(1).unwrap_or_default();
    let option = local_option(1).unwrap_or(0);
    let value = local_value(1);
    let first = items.first().copied().unwrap_or_default();
    let lookup = map.get(&key).cloned().unwrap_or_default();
    let block = async { 1 }.await;
    let result = fs::read(path);
    let kept = result.ok();
    let propagated = fs::read(path).ok()?;
    let matched = fs::read(path).unwrap();
    let checked = fs::read(path)?;
    let upper = std::env::var("HOME").ok();
}

fn propagates(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    Some(text)
}

#[cfg(test)]
mod tests {
    fn reads() {
        let text = std::fs::read_to_string("x").ok();
        let data = std::fs::read("x").unwrap_or_default();
    }
}

#[test]
fn reads_in_a_test() {
    let text = std::fs::read_to_string("x").ok();
}

//@ file: src/clean.rs
fn quiet(path: &Path) -> std::io::Result<String> {
    let text = std::fs::read_to_string(path)?;
    match std::fs::read(path) {
        Ok(bytes) => use_it(bytes),
        Err(error) => return Err(error),
    }
    Ok(text)
}
