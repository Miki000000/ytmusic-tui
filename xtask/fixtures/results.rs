//@ rules: drop-call-result, swallowed-error
//@ file: src/player.rs
use std::fs::remove_file;

struct Handle;

impl Handle {
    fn send(&self, payload: u8) {}
    fn save(&self, path: u8) -> Result<(), Failure> { Ok(()) }
    fn touch(&self, path: u8) {}
    fn cancel_all(&self) -> color_eyre::Result<()> { Ok(()) }
}

fn local_ok(a: u8) -> u8 { a }
fn local_fail(a: u8) -> io::Result<()> { Ok(()) }

async fn dropped_calls(tx: Sender, handle: Handle) {
    drop(tx.send(1)); //~ drop-call-result
    drop(handle.send(1)); //~ drop-call-result
    drop(events.send(event)); //~ drop-call-result
    drop(tx.send(1).await); //~ drop-call-result
    drop(handle.save(1)); //~ drop-call-result
    drop(handle.touch(1));
    drop(handle.cancel_all()); //~ drop-call-result
    drop(local_fail(1)); //~ drop-call-result
    drop(local_ok(1));
    drop(std::fs::remove_file(path)); //~ drop-call-result
    drop(remove_file(path)); //~ drop-call-result
    drop(tokio::fs::remove_file(path).await); //~ drop-call-result
    drop(std::thread::Builder::new().name("x".into()).spawn(work)); //~ drop-call-result
    std::mem::drop(tx.flush()); //~ drop-call-result
    drop(map.remove(key));
    drop(set.insert(item));
    drop(stack.pop());
    drop(std::thread::spawn(work));
    drop(mutex.lock().unwrap());
    drop(listener);
}

async fn dropped_bindings(tx: Sender) {
    let result = tx.send(1);
    drop(result); //~ drop-call-result
    let kept = tx.send(1);
    log(&kept);
    drop(kept);
    let guard = mutex.lock().unwrap();
    drop(guard);
    drop(unbound);
}

async fn underscore_bindings(tx: Sender, handle: Handle) {
    let _sent = tx.send(1); //~ drop-call-result
    let _saved = handle.save(1); //~ drop-call-result
    let _awaited = tx.send(1).await; //~ drop-call-result
    let _renamed = handle.send(1); //~ drop-call-result
    let _builder = std::thread::Builder::new().spawn(work); //~ drop-call-result
    let _checked = tx.send(1)?;
    let _awaited_checked = tx.send(1).await?;
    let _unwrapped = tx.send(1).unwrap();
    let _guard = span.enter();
    let _touched = handle.touch(1);
    let _file = std::fs::remove_file(path);
}

fn swallowing(items: Vec<u8>) {
    match fetch() { Ok(v) => use_it(v), Err(_) => {} } //~ swallowed-error
    match fetch() { Ok(v) => use_it(v), Err(_) => () } //~ swallowed-error
    match fetch() { Ok(v) => v, Err(_) => Default::default() } //~ swallowed-error
    match fetch() { Ok(v) => v, Err(_) => { continue; } } //~ swallowed-error
    match fetch() { Ok(v) => v, Err(_ignored) => continue } //~ swallowed-error
    match fetch() { Ok(v) => v, Err(_) => { warn!("failed"); } }
    match fetch() { Ok(v) => v, Err(error) => { tracing::warn!(%error); continue } }
    match fetch() { Ok(v) => v, Err(error) => return Err(error) }
    match fetch() { Ok(v) => v, Err(_) => return Err(Failure) }
    for item in items {
        let Ok(value) = fetch(item) else { continue }; //~ swallowed-error
        let Ok(value) = fetch(item) else { break }; //~ swallowed-error
        let Ok(value) = fetch(item) else { return }; //~ swallowed-error
        let Ok(value) = fetch(item) else {}; //~ swallowed-error
        let Ok(value) = fetch(item) else { warn!("failed"); continue };
        let Some(value) = lookup(item) else { continue };
        if let Err(_) = fetch(item) {} //~ swallowed-error
        if let Err(_) = fetch(item) { continue } //~ swallowed-error
        if let Err(_) = fetch(item) { return } //~ swallowed-error
        if let Err(error) = fetch(item) { warn!(%error) }
        if let Ok(value) = fetch(item) { use_it(value) }
        let value = fetch(item).ok()?;
    }
}

//@ file: src/clean.rs
async fn quiet(tx: Sender) -> color_eyre::Result<()> {
    tx.send(1)?;
    if tx.flush().is_err() {
        return Ok(());
    }
    match fetch() {
        Ok(value) => use_it(value),
        Err(error) => return Err(error.into()),
    }
    Ok(())
}
