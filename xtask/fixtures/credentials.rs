//@ rules: credential-file-mode, credential-dir-mode
//@ file: src/auth.rs
use std::fs::{File, OpenOptions};

const PRIVATE: u32 = 0o600;
const LOOSE: u32 = 0o644;
const PRIVATE_DIR: u32 = 0o700;

fn files() {
    std::fs::write(path, text); //~ credential-file-mode
    File::create(path); //~ credential-file-mode
    OpenOptions::new().write(true).create(true).open(path); //~ credential-file-mode
    OpenOptions::new().create(true).mode(LOOSE).open(path); //~ credential-file-mode
    let mut split = OpenOptions::new(); //~ credential-file-mode
    split.create(true);
    OpenOptions::new() //~ credential-file-mode
        .create(true)
        .open(path);
    OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path);
    OpenOptions::new().create(true).mode(PRIVATE).open(path);
    OpenOptions::new().read(true).open(path);
    std::fs::read_to_string(path);
}

fn dirs() {
    std::fs::create_dir_all(path); //~ credential-dir-mode
    std::fs::DirBuilder::new().recursive(true).create(path); //~ credential-dir-mode
    std::fs::DirBuilder::new().mode(0o755).create(path); //~ credential-dir-mode
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(path);
    std::fs::DirBuilder::new().mode(PRIVATE_DIR).create(path);
}

async fn tokio_dirs() {
    tokio::fs::create_dir(path).await; //~ credential-dir-mode
}

//@ file: src/cache.rs
fn other_modules_are_out_of_scope() {
    std::fs::write(path, text);
    std::fs::create_dir_all(path);
}
